//! Multi-format exporters: sRGB PNG, JPEG (`.jpg`/`.jpeg`), Adobe Photoshop Layered `.psd` (`8BPS`), and Vector `.svg`.

use crate::scene::{union_children_bbox, CanvasScene, Layer, LayerKind};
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

/// Encode a multi-layer Adobe Photoshop `.psd` file (`8BPS` v1) preserving layer names, clipping flags (`clip_to`), blend modes, opacity, and RGBA channels.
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
        let ch_byte_len = (2 + lw * lh) as u32;

        layer_info.extend_from_slice(&y0.to_be_bytes());
        layer_info.extend_from_slice(&x0.to_be_bytes());
        layer_info.extend_from_slice(&y1.to_be_bytes());
        layer_info.extend_from_slice(&x1.to_be_bytes());

        layer_info.extend_from_slice(&4_u16.to_be_bytes());
        for ch_id in [0_i16, 1, 2, -1] {
            layer_info.extend_from_slice(&ch_id.to_be_bytes());
            layer_info.extend_from_slice(&ch_byte_len.to_be_bytes());
        }

        layer_info.extend_from_slice(b"8BIM");
        layer_info.extend_from_slice(layer.blend_mode.psd_key());
        let op_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        layer_info.push(op_u8);
        // PSD clipping byte: 0 = base, 1 = non-base (clipping mask!)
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

        let mut r_ch = Vec::with_capacity(2 + lw * lh);
        let mut g_ch = Vec::with_capacity(2 + lw * lh);
        let mut b_ch = Vec::with_capacity(2 + lw * lh);
        let mut a_ch = Vec::with_capacity(2 + lw * lh);
        r_ch.extend_from_slice(&0_u16.to_be_bytes());
        g_ch.extend_from_slice(&0_u16.to_be_bytes());
        b_ch.extend_from_slice(&0_u16.to_be_bytes());
        a_ch.extend_from_slice(&0_u16.to_be_bytes());
        for gy in y0..y1 {
            for gx in x0..x1 {
                let srgb = layer
                    .surface
                    .get(gx - layer.x, gy - layer.y)
                    .to_srgb8_dithered(gx as usize, gy as usize);
                r_ch.push(srgb.0[0]);
                g_ch.push(srgb.0[1]);
                b_ch.push(srgb.0[2]);
                a_ch.push(srgb.0[3]);
            }
        }
        channel_blobs.push([r_ch, g_ch, b_ch, a_ch]);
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

    let flat = scene.flatten();
    out.extend_from_slice(&0_u16.to_be_bytes());
    let npix = (cw as usize) * (ch as usize);
    let mut r_all = Vec::with_capacity(npix);
    let mut g_all = Vec::with_capacity(npix);
    let mut b_all = Vec::with_capacity(npix);
    let mut a_all = Vec::with_capacity(npix);
    for y in 0..ch as usize {
        for x in 0..cw as usize {
            let c = flat.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            r_all.push(c.0[0]);
            g_all.push(c.0[1]);
            b_all.push(c.0[2]);
            a_all.push(c.0[3]);
        }
    }
    out.extend_from_slice(&r_all);
    out.extend_from_slice(&g_all);
    out.extend_from_slice(&b_all);
    out.extend_from_slice(&a_all);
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

/// Export scene to disk by extension (`.png`, `.jpg`/`.jpeg`, `.psd`, `.svg`).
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
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            let bytes = encode_png_bytes(&surf)?;
            let len = bytes.len();
            std::fs::write(path, &bytes)
                .map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
            Ok((
                len,
                Some(ExportBlob {
                    mime: "image/png",
                    bytes,
                }),
            ))
        }
        "jpg" | "jpeg" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            let bytes = encode_jpeg_bytes(&surf, jpeg_quality)?;
            let len = bytes.len();
            std::fs::write(path, &bytes)
                .map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
            Ok((
                len,
                Some(ExportBlob {
                    mime: "image/jpeg",
                    bytes,
                }),
            ))
        }
        "psd" => {
            let bytes = encode_psd_bytes(scene);
            let len = bytes.len();
            std::fs::write(path, &bytes)
                .map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
            Ok((len, None))
        }
        "svg" => {
            let svg = encode_svg_blueprint(scene);
            let bytes = svg.into_bytes();
            let len = bytes.len();
            std::fs::write(path, &bytes)
                .map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
            Ok((len, None))
        }
        _ => Err(format!(
            "Unsupported export extension '.{ext}' for '{}'. Supported: .png, .jpg/.jpeg, .psd, .svg",
            path.display()
        )),
    }
}
