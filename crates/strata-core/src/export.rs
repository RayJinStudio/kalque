//! Multi-format exporters: PNG, JPEG, Lossless WebP (`.webp`), PackBits RLE Adobe `.psd` (`8BPS`), GIMP `.gbr`, and `.svg`.

use crate::scene::{union_children_bbox, CanvasScene, Layer, LayerKind};
use crate::shapes::encode_gbr_v2_bytes;
use crate::tile::TileSurface;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ExportBlob {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Encode a `TileSurface` to 8-bit RGBA PNG bytes in memory.
pub fn encode_png_bytes(surf: &TileSurface) -> Result<Vec<u8>, String> {
    let w = surf.width;
    let h = surf.height;
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let srgb = surf.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            rgba.extend_from_slice(&srgb.0);
        }
    }
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG write header error: {e}"))?;
        writer
            .write_image_data(&rgba)
            .map_err(|e| format!("PNG write data error: {e}"))?;
    }
    Ok(buf)
}

/// Encode a `TileSurface` to 8-bit RGB JPEG (`.jpg`/`.jpeg`) bytes in memory with configurable `quality` (`1..=100`).
pub fn encode_jpeg_bytes(surf: &TileSurface, quality: u8) -> Result<Vec<u8>, String> {
    let w = surf.width;
    let h = surf.height;
    if w > u32::from(u16::MAX) || h > u32::from(u16::MAX) {
        return Err(format!("JPEG dimensions {w}x{h} exceed 65535 maximum"));
    }
    let q = quality.clamp(1, 100);
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let srgb = surf.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            rgb.push(srgb.0[0]);
            rgb.push(srgb.0[1]);
            rgb.push(srgb.0[2]);
        }
    }
    let mut buf = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut buf, q);
    encoder
        .encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("JPEG encode error: {e}"))?;
    Ok(buf)
}

/// Encode a `TileSurface` to lossless RGBA8 WebP (`.webp`) bytes in pure Rust (`image-webp`).
pub fn encode_webp_bytes(surf: &TileSurface) -> Result<Vec<u8>, String> {
    let w = surf.width;
    let h = surf.height;
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let srgb = surf.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            rgba.extend_from_slice(&srgb.0);
        }
    }
    let mut buf = Vec::new();
    let encoder = image_webp::WebPEncoder::new(&mut buf);
    encoder
        .encode(&rgba, w, h, image_webp::ColorType::Rgba8)
        .map_err(|e| format!("WebP encode error: {e}"))?;
    Ok(buf)
}

/// Apple / Adobe Photoshop PackBits RLE scanline encoder (`compression = 1`).
pub fn packbits_encode_row(row: &[u8]) -> Vec<u8> {
    let n = row.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n + (n / 128) + 2);
    let mut i = 0;
    while i < n {
        // Check for a run of >= 3 identical bytes (or 2 at end)
        let b = row[i];
        let mut run = 1;
        while i + run < n && row[i + run] == b && run < 128 {
            run += 1;
        }
        if run >= 3 || (run == 2 && i + 2 == n) {
            // Header = -(run - 1) as i8 => 257 - run as u8
            out.push((257 - run) as u8);
            out.push(b);
            i += run;
        } else {
            // Collect literal run up to 128 bytes, stopping before any 3-byte repeat run
            let lit_start = i;
            let mut lit_len = 0;
            while i < n && lit_len < 128 {
                if i + 2 < n && row[i] == row[i + 1] && row[i] == row[i + 2] {
                    break;
                }
                i += 1;
                lit_len += 1;
            }
            out.push((lit_len - 1) as u8);
            out.extend_from_slice(&row[lit_start..lit_start + lit_len]);
        }
    }
    out
}

/// PackBits RLE scanline decoder (used for PSD verification tests).
pub fn packbits_decode_row(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0;
    while i < encoded.len() {
        let hdr = encoded[i] as i8;
        i += 1;
        if hdr >= 0 {
            let count = (hdr as usize) + 1;
            if i + count > encoded.len() {
                return Err("Truncated PackBits literal run".to_string());
            }
            out.extend_from_slice(&encoded[i..i + count]);
            i += count;
        } else if hdr != -128 {
            let count = (1 - isize::from(hdr)) as usize;
            if i >= encoded.len() {
                return Err("Truncated PackBits repeat byte".to_string());
            }
            let val = encoded[i];
            i += 1;
            out.resize(out.len() + count, val);
        }
    }
    Ok(out)
}

fn encode_psd_rle_channel(plane: &[u8], width: usize, height: usize) -> Vec<u8> {
    if width == 0 || height == 0 {
        return 0_u16.to_be_bytes().to_vec(); // compression = 0 (empty)
    }
    let mut rows: Vec<Vec<u8>> = Vec::with_capacity(height);
    let mut total_payload = 0_usize;
    for y in 0..height {
        let slice = &plane[y * width..(y + 1) * width];
        let rle = packbits_encode_row(slice);
        total_payload += rle.len();
        rows.push(rle);
    }
    let mut blob = Vec::with_capacity(2 + height * 2 + total_payload);
    blob.extend_from_slice(&1_u16.to_be_bytes()); // compression = 1 (PackBits RLE!)
    for r in &rows {
        blob.extend_from_slice(&(r.len() as u16).to_be_bytes());
    }
    for r in &rows {
        blob.extend_from_slice(r);
    }
    blob
}

fn flatten_psd_layers(layers: &[Layer], ox: i32, oy: i32, out: &mut Vec<Layer>) {
    for l in layers {
        if l.is_helper {
            continue;
        }
        match &l.kind {
            LayerKind::Group { children, .. } if l.surface.allocated_tile_count() == 0 => {
                if let Some([gx, gy, gw, gh]) = union_children_bbox(children) {
                    let mut group_surf = TileSurface::new(gw.max(1) as u32, gh.max(1) as u32);
                    crate::scene::composite_layer_list(&mut group_surf, children, -gx, -gy);
                    let mut baked = l.clone();
                    baked.surface = group_surf;
                    baked.x = l.x + ox + gx;
                    baked.y = l.y + oy + gy;
                    out.push(baked);
                }
            }
            _ => {
                let mut cloned = l.clone();
                cloned.x += ox;
                cloned.y += oy;
                out.push(cloned);
            }
        }
    }
}

/// Encode a PackBits RLE-compressed multi-layer Adobe Photoshop `.psd` file (`8BPS` v1).
pub fn encode_psd_bytes(scene: &CanvasScene) -> Vec<u8> {
    let st = &scene.current;
    let cw = st.width;
    let ch = st.height;
    let mut psd_layers = Vec::new();
    flatten_psd_layers(&st.layers, 0, 0, &mut psd_layers);

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1_u16.to_be_bytes());
    out.extend_from_slice(&[0_u8; 6]);
    out.extend_from_slice(&4_u16.to_be_bytes());
    out.extend_from_slice(&ch.to_be_bytes());
    out.extend_from_slice(&cw.to_be_bytes());
    out.extend_from_slice(&8_u16.to_be_bytes());
    out.extend_from_slice(&3_u16.to_be_bytes());

    out.extend_from_slice(&0_u32.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());

    let mut layer_info = Vec::new();
    let layer_count = psd_layers.len() as i16;
    layer_info.extend_from_slice(&(-layer_count).to_be_bytes());

    let mut channel_blobs: Vec<[Vec<u8>; 4]> = Vec::with_capacity(psd_layers.len());

    for layer in &psd_layers {
        let x0 = layer.x.clamp(0, cw as i32);
        let y0 = layer.y.clamp(0, ch as i32);
        let x1 = (layer.x + layer.surface.width as i32).clamp(x0, cw as i32);
        let y1 = (layer.y + layer.surface.height as i32).clamp(y0, ch as i32);
        let lw = (x1 - x0).max(0) as usize;
        let lh = (y1 - y0).max(0) as usize;

        let mut r_raw = Vec::with_capacity(lw * lh);
        let mut g_raw = Vec::with_capacity(lw * lh);
        let mut b_raw = Vec::with_capacity(lw * lh);
        let mut a_raw = Vec::with_capacity(lw * lh);
        for gy in y0..y1 {
            for gx in x0..x1 {
                let srgb = layer
                    .surface
                    .get(gx - layer.x, gy - layer.y)
                    .to_srgb8_dithered(gx as usize, gy as usize);
                r_raw.push(srgb.0[0]);
                g_raw.push(srgb.0[1]);
                b_raw.push(srgb.0[2]);
                a_raw.push(srgb.0[3]);
            }
        }

        let r_rle = encode_psd_rle_channel(&r_raw, lw, lh);
        let g_rle = encode_psd_rle_channel(&g_raw, lw, lh);
        let b_rle = encode_psd_rle_channel(&b_raw, lw, lh);
        let a_rle = encode_psd_rle_channel(&a_raw, lw, lh);

        layer_info.extend_from_slice(&y0.to_be_bytes());
        layer_info.extend_from_slice(&x0.to_be_bytes());
        layer_info.extend_from_slice(&y1.to_be_bytes());
        layer_info.extend_from_slice(&x1.to_be_bytes());

        layer_info.extend_from_slice(&4_u16.to_be_bytes());
        for (ch_id, blob) in [(0_i16, &r_rle), (1, &g_rle), (2, &b_rle), (-1, &a_rle)] {
            layer_info.extend_from_slice(&ch_id.to_be_bytes());
            layer_info.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        }

        layer_info.extend_from_slice(b"8BIM");
        layer_info.extend_from_slice(layer.blend_mode.psd_key());
        let op_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        layer_info.push(op_u8);
        let clip_byte: u8 = if layer.clip_to.is_some() { 1 } else { 0 };
        layer_info.push(clip_byte);
        let flags: u8 = if layer.visible { 0 } else { 0x02 };
        layer_info.push(flags);
        layer_info.push(0);

        let mut extra = Vec::new();
        extra.extend_from_slice(&0_u32.to_be_bytes());
        extra.extend_from_slice(&0_u32.to_be_bytes());
        let name_bytes: Vec<u8> = layer
            .name
            .bytes()
            .filter(|b| b.is_ascii())
            .take(255)
            .collect();
        let nlen = name_bytes.len();
        extra.push(nlen as u8);
        extra.extend_from_slice(&name_bytes);
        let pad = (4 - ((1 + nlen) % 4)) % 4;
        extra.resize(extra.len() + pad, 0);

        layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        layer_info.extend_from_slice(&extra);

        channel_blobs.push([r_rle, g_rle, b_rle, a_rle]);
    }

    for planes in &channel_blobs {
        for plane in planes {
            layer_info.extend_from_slice(plane);
        }
    }
    if layer_info.len() % 2 != 0 {
        layer_info.push(0);
    }

    let mut lmi_section = Vec::new();
    if !psd_layers.is_empty() {
        lmi_section.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
        lmi_section.extend_from_slice(&layer_info);
        lmi_section.extend_from_slice(&0_u32.to_be_bytes());
    }
    out.extend_from_slice(&(lmi_section.len() as u32).to_be_bytes());
    out.extend_from_slice(&lmi_section);

    // 5. Merged Image Data Section — PackBits RLE (`compression = 1`) across all 4 channels!
    let flat = scene.flatten();
    let w_usize = cw as usize;
    let h_usize = ch as usize;
    let npix = w_usize * h_usize;
    let mut r_all = Vec::with_capacity(npix);
    let mut g_all = Vec::with_capacity(npix);
    let mut b_all = Vec::with_capacity(npix);
    let mut a_all = Vec::with_capacity(npix);
    for y in 0..h_usize {
        for x in 0..w_usize {
            let c = flat.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            r_all.push(c.0[0]);
            g_all.push(c.0[1]);
            b_all.push(c.0[2]);
            a_all.push(c.0[3]);
        }
    }

    out.extend_from_slice(&1_u16.to_be_bytes()); // Compression = 1 (PackBits RLE)
    let mut all_rle_rows: Vec<Vec<u8>> = Vec::with_capacity(h_usize * 4);
    for plane in [&r_all, &g_all, &b_all, &a_all] {
        for y in 0..h_usize {
            all_rle_rows.push(packbits_encode_row(&plane[y * w_usize..(y + 1) * w_usize]));
        }
    }
    for row in &all_rle_rows {
        out.extend_from_slice(&(row.len() as u16).to_be_bytes());
    }
    for row in &all_rle_rows {
        out.extend_from_slice(row);
    }
    out
}

/// Export a clean vector SVG layout / technical spec blueprint of the scene.
pub fn encode_svg_blueprint(scene: &CanvasScene) -> String {
    let st = &scene.current;
    let bg = st.bg_color.to_srgb8_dithered(0, 0).0;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\">\n",
        st.width, st.height, st.width, st.height
    );
    svg.push_str(&format!(
        "  <rect width=\"{}\" height=\"{}\" fill=\"#{:02x}{:02x}{:02x}\"/>\n",
        st.width, st.height, bg[0], bg[1], bg[2]
    ));
    let safe = st.safe_margin;
    svg.push_str(&format!(
        "  <rect x=\"{safe}\" y=\"{safe}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#38bdf8\" stroke-opacity=\"0.35\" stroke-dasharray=\"6 4\"/>\n",
        (st.width as i32 - safe * 2).max(0),
        (st.height as i32 - safe * 2).max(0)
    ));
    for l in &st.layers {
        if !l.visible || l.is_helper {
            continue;
        }
        let [bx, by, bw, bh] = l.canvas_bbox();
        svg.push_str(&format!(
            "  <g id=\"{}\">\n    <rect x=\"{bx}\" y=\"{by}\" width=\"{bw}\" height=\"{bh}\" fill=\"none\" stroke=\"#fbbf24\" stroke-opacity=\"0.6\"/>\n",
            xml_escape(&l.name)
        ));
        if let LayerKind::Text { ref text, font_size, .. } = l.kind {
            let first_line = text.lines().next().unwrap_or("");
            svg.push_str(&format!(
                "    <text x=\"{}\" y=\"{}\" font-size=\"{font_size}\" fill=\"#f8fafc\">{}</text>\n",
                bx,
                by + font_size as i32,
                xml_escape(first_line)
            ));
        }
        svg.push_str("  </g>\n");
    }
    svg.push_str("</svg>\n");
    svg
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Export scene in memory by format extension (`png`, `jpg`/`jpeg`, `webp`, `psd`, `svg`, `gbr`).
pub fn encode_scene_by_ext(
    scene: &CanvasScene,
    ext: &str,
    annotate: bool,
    jpeg_quality: u8,
) -> Result<(Vec<u8>, Option<&'static str>), String> {
    let low = ext.trim_start_matches('.').to_ascii_lowercase();
    match low.as_str() {
        "png" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_png_bytes(&surf)?, Some("image/png")))
        }
        "jpg" | "jpeg" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_jpeg_bytes(&surf, jpeg_quality)?, Some("image/jpeg")))
        }
        "webp" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_webp_bytes(&surf)?, Some("image/webp")))
        }
        "psd" => Ok((encode_psd_bytes(scene), None)),
        "svg" => Ok((encode_svg_blueprint(scene).into_bytes(), None)),
        "gbr" => Ok((encode_gbr_v2_bytes(&scene.flatten(), "StrataBrush", 15), None)),
        _ => Err(format!(
            "Unsupported export extension '.{low}'. Supported: .png, .jpg/.jpeg, .webp, .psd, .svg, .gbr"
        )),
    }
}

/// Export scene to disk by extension (`.png`, `.jpg`/`.jpeg`, `.webp`, `.psd`, `.svg`, `.gbr`).
pub fn write_export_path(
    scene: &CanvasScene,
    path: &Path,
    annotate: bool,
    jpeg_quality: u8,
) -> Result<(usize, Option<ExportBlob>), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create parent dir '{}': {e}", parent.display()))?;
        }
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let (bytes, opt_mime) = encode_scene_by_ext(scene, ext, annotate, jpeg_quality)?;
    let len = bytes.len();
    std::fs::write(path, &bytes)
        .map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
    let blob = opt_mime.map(|mime| ExportBlob { mime, bytes });
    Ok((len, blob))
}
