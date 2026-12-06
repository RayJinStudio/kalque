//! Anti-aliased SDF primitives, multi-stop gradients, and PNG / JPEG image file decoding.

use crate::color::{BlendMode, PremulRgba, Srgb8};
use crate::tile::TileSurface;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

/// Render an anti-aliased rounded rectangle with optional border stroke.
pub fn render_rounded_rect(
    w: u32,
    h: u32,
    radius: f32,
    fill: Option<PremulRgba>,
    stroke: Option<PremulRgba>,
    stroke_width: f32,
) -> TileSurface {
    let pad = stroke_width.ceil().max(1.0) as u32 + 1;
    let total_w = w + pad * 2;
    let total_h = h + pad * 2;
    let mut surf = TileSurface::new(total_w, total_h);

    let hw = w as f32 * 0.5;
    let hh = h as f32 * 0.5;
    let cx = total_w as f32 * 0.5;
    let cy = total_h as f32 * 0.5;
    let r = radius.clamp(0.0, hw.min(hh));
    let half_sw = stroke_width.max(0.0) * 0.5;

    for y in 0..total_h as i32 {
        let py = (y as f32 + 0.5 - cy).abs();
        for x in 0..total_w as i32 {
            let px = (x as f32 + 0.5 - cx).abs();
            let qx = px - (hw - r);
            let qy = py - (hh - r);
            let out_dist = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r;

            let mut out_px = PremulRgba::TRANSPARENT;
            if let Some(fc) = fill {
                let fill_cov = (0.5 - out_dist).clamp(0.0, 1.0);
                if fill_cov > 0.0 {
                    out_px = fc.scale_alpha(fill_cov);
                }
            }
            if let (Some(sc), true) = (stroke, half_sw > 0.0) {
                let s_dist = out_dist.abs() - half_sw;
                let s_cov = (0.5 - s_dist).clamp(0.0, 1.0);
                if s_cov > 0.0 {
                    out_px = BlendMode::Normal.composite(sc.scale_alpha(s_cov), out_px);
                }
            }
            if out_px.0[3] > 1e-6 {
                surf.set(x, y, out_px);
            }
        }
    }
    surf
}

/// Render an anti-aliased ellipse (`rx`, `ry`).
pub fn render_ellipse(rx: f32, ry: f32, fill: PremulRgba) -> TileSurface {
    let rx = rx.max(1.0);
    let ry = ry.max(1.0);
    let w = (rx * 2.0).ceil() as u32 + 2;
    let h = (ry * 2.0).ceil() as u32 + 2;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let mut surf = TileSurface::new(w, h);
    for y in 0..h as i32 {
        let dy = (y as f32 + 0.5 - cy) / ry;
        for x in 0..w as i32 {
            let dx = (x as f32 + 0.5 - cx) / rx;
            let norm_d = (dx * dx + dy * dy).sqrt();
            let px_scale = rx.min(ry);
            let sdf = (norm_d - 1.0) * px_scale;
            let cov = (0.5 - sdf).clamp(0.0, 1.0);
            if cov > 0.0 {
                surf.set(x, y, fill.scale_alpha(cov));
            }
        }
    }
    surf
}

/// Render a linear or radial multi-stop gradient into `(w, h)`.
pub fn render_gradient(
    w: u32,
    h: u32,
    radial: bool,
    from: (f32, f32),
    to: (f32, f32),
    stops: &[(f32, PremulRgba)],
) -> TileSurface {
    let mut surf = TileSurface::new(w, h);
    if stops.is_empty() {
        return surf;
    }
    let mut sorted = stops.to_vec();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len_sq = (dx * dx + dy * dy).max(1e-5);
    let rad_len = len_sq.sqrt();

    for y in 0..h as i32 {
        let py = y as f32 + 0.5;
        for x in 0..w as i32 {
            let px = x as f32 + 0.5;
            let t = if radial {
                ((px - from.0).hypot(py - from.1) / rad_len).clamp(0.0, 1.0)
            } else {
                (((px - from.0) * dx + (py - from.1) * dy) / len_sq).clamp(0.0, 1.0)
            };
            let color = sample_stops(&sorted, t);
            if color.0[3] > 1e-6 {
                surf.set(x, y, color);
            }
        }
    }
    surf
}

fn sample_stops(stops: &[(f32, PremulRgba)], t: f32) -> PremulRgba {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for pair in stops.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            return c0.lerp(c1, (t - t0) / span);
        }
    }
    last.1
}

/// Auto-detect and decode PNG or JPEG (`.png`, `.jpg`, `.jpeg`) into linear premultiplied RGBA.
pub fn load_image_file(path: &Path) -> Result<TileSurface, String> {
    let mut header = [0_u8; 8];
    {
        let mut f = File::open(path)
            .map_err(|e| format!("Failed to open '{}': {e}", path.display()))?;
        let n = f
            .read(&mut header)
            .map_err(|e| format!("Failed reading header '{}': {e}", path.display()))?;
        if n < 3 {
            return Err(format!("Image file '{}' is truncated", path.display()));
        }
    }

    // Magic-byte sniff first, then fallback to extension
    if header.starts_with(b"\x89PNG\r\n\x1a\n") {
        return load_png_file(path);
    }
    if header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF {
        return load_jpeg_file(path);
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => load_png_file(path),
        "jpg" | "jpeg" => load_jpeg_file(path),
        _ => Err(format!(
            "Unsupported image format '{}' (supported: .png, .jpg, .jpeg)",
            path.display()
        )),
    }
}

/// Decode a PNG image from disk into linear premultiplied RGBA.
pub fn load_png_file(path: &Path) -> Result<TileSurface, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open '{}': {e}", path.display()))?;
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG decode header error '{}': {e}", path.display()))?;
    let buf_size = reader.output_buffer_size();
    let mut buf = vec![0_u8; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG frame decode error '{}': {e}", path.display()))?;
    let bytes = &buf[..info.buffer_size()];
    let w = info.width;
    let h = info.height;
    let mut surf = TileSurface::new(w, h);

    match info.color_type {
        png::ColorType::Rgba => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let c = Srgb8([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]).to_premul_linear();
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
        png::ColorType::Rgb => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 3;
                    let c = Srgb8([bytes[i], bytes[i + 1], bytes[i + 2], 255]).to_premul_linear();
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 2;
                    let g = bytes[i];
                    let c = Srgb8([g, g, g, bytes[i + 1]]).to_premul_linear();
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
        png::ColorType::Grayscale => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let g = bytes[y * w as usize + x];
                    let c = Srgb8([g, g, g, 255]).to_premul_linear();
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
        png::ColorType::Indexed => {
            return Err("Indexed PNG was not expanded by transformations".to_string());
        }
    }
    Ok(surf)
}

/// Decode a JPEG (`.jpg` / `.jpeg`) image from disk (RGB24, Grayscale L8, or CMYK32) into linear premultiplied RGBA.
pub fn load_jpeg_file(path: &Path) -> Result<TileSurface, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open '{}': {e}", path.display()))?;
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(file));
    let pixels = decoder
        .decode()
        .map_err(|e| format!("JPEG decode error '{}': {e}", path.display()))?;
    let info = decoder
        .info()
        .ok_or_else(|| format!("Missing JPEG metadata for '{}'", path.display()))?;
    let w = u32::from(info.width);
    let h = u32::from(info.height);
    let mut surf = TileSurface::new(w, h);

    match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 3;
                    let c = Srgb8([pixels[i], pixels[i + 1], pixels[i + 2], 255]).to_premul_linear();
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
        jpeg_decoder::PixelFormat::L8 => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let g = pixels[y * w as usize + x];
                    let c = Srgb8([g, g, g, 255]).to_premul_linear();
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
        jpeg_decoder::PixelFormat::CMYK32 => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    // Adobe inverted CMYK convention in APP14 JPEGs
                    let c_ch = f32::from(pixels[i]) / 255.0;
                    let m_ch = f32::from(pixels[i + 1]) / 255.0;
                    let y_ch = f32::from(pixels[i + 2]) / 255.0;
                    let k_ch = f32::from(pixels[i + 3]) / 255.0;
                    let r = (c_ch * k_ch * 255.0).round().clamp(0.0, 255.0) as u8;
                    let g = (m_ch * k_ch * 255.0).round().clamp(0.0, 255.0) as u8;
                    let b = (y_ch * k_ch * 255.0).round().clamp(0.0, 255.0) as u8;
                    surf.set(x as i32, y as i32, Srgb8([r, g, b, 255]).to_premul_linear());
                }
            }
        }
        other => {
            return Err(format!("Unsupported JPEG pixel format {other:?}"));
        }
    }
    Ok(surf)
}
