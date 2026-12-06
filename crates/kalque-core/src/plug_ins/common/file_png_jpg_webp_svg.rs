//! Mirrors GIMP `plug-ins/common/` (`file-png.c`, `file-jpeg`, `file-webp`, `file-svg.c`):
//! Lossless PNG, configurable JPEG, lossless WebP, SVG layout blueprint, and unified extension export router.

use crate::app::core::gimpbrush::encode_gbr_v2_bytes;
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpimage::CanvasScene;
use crate::app::core::gimplayer::LayerKind;
use crate::plug_ins::file_psd::psd_export::encode_psd_version_bytes;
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
        let [bx, by, bw, bh] = l.canvas_bbox_with_doc(st.width, st.height);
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

/// Export scene in memory by format extension (`png`, `jpg`/`jpeg`, `webp`, `psd`, `psb`, `svg`, `gbr`).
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
                crate::app::core::gimpimage_audit::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_png_bytes(&surf)?, Some("image/png")))
        }
        "jpg" | "jpeg" => {
            let surf = if annotate {
                crate::app::core::gimpimage_audit::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_jpeg_bytes(&surf, jpeg_quality)?, Some("image/jpeg")))
        }
        "webp" => {
            let surf = if annotate {
                crate::app::core::gimpimage_audit::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_webp_bytes(&surf)?, Some("image/webp")))
        }
        "psd" => Ok((encode_psd_version_bytes(scene, 1)?, None)),
        "psb" => Ok((encode_psd_version_bytes(scene, 2)?, None)),
        "svg" => Ok((encode_svg_blueprint(scene).into_bytes(), None)),
        "gbr" => Ok((encode_gbr_v2_bytes(&scene.flatten(), "KalqueBrush", 15), None)),
        _ => Err(format!(
            "Unsupported export extension '.{low}'. Supported: .png, .jpg/.jpeg, .webp, .psd, .psb, .svg, .gbr"
        )),
    }
}

/// Export scene to disk by extension (`.png`, `.jpg`/`.jpeg`, `.webp`, `.psd`, `.psb`, `.svg`, `.gbr`).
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
