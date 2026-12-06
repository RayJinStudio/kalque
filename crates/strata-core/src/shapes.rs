//! Anti-aliased SDF primitives, gradients, and multi-format decoders (PNG, JPEG, WebP, SVG vector, GIMP `.gbr`).

use crate::color::{BlendMode, PremulRgba, Srgb8};
use crate::tile::TileSurface;
use crate::vfs::read_asset_bytes;
use std::io::Cursor;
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

/// Auto-detect and decode PNG, JPEG, WebP, SVG (with optional target `svg_size`), or GIMP `.gbr` brush file.
pub fn load_image_file_sized(
    path: &Path,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> Result<TileSurface, String> {
    let bytes = read_asset_bytes(path)?;
    load_image_bytes_sized(&bytes, path, target_w, target_h)
}

pub fn load_image_file(path: &Path) -> Result<TileSurface, String> {
    load_image_file_sized(path, None, None)
}

pub fn load_image_bytes_sized(
    bytes: &[u8],
    hint_path: &Path,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> Result<TileSurface, String> {
    if bytes.len() < 4 {
        return Err(format!("Image '{}' is empty or truncated", hint_path.display()));
    }

    // 1. Magic-byte detection
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return decode_png_bytes(bytes, hint_path);
    }
    if bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return decode_jpeg_bytes(bytes, hint_path);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return decode_webp_bytes(bytes, hint_path);
    }
    if bytes.starts_with(b"8BPS") {
        return crate::psd::load_psd_merged_surface(bytes, hint_path, target_w, target_h);
    }
    if bytes.len() >= 28 && &bytes[20..24] == b"GIMP" {
        return decode_gbr_bytes(bytes, hint_path);
    }

    let ext = hint_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Check XML / `<svg` content or `.svg` extension
    let trimmed_ascii = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    if ext == "svg" || trimmed_ascii.contains("<svg") {
        return decode_svg_bytes(bytes, hint_path, target_w, target_h);
    }

    match ext.as_str() {
        "png" => decode_png_bytes(bytes, hint_path),
        "jpg" | "jpeg" => decode_jpeg_bytes(bytes, hint_path),
        "webp" => decode_webp_bytes(bytes, hint_path),
        "psd" | "psb" => crate::psd::load_psd_merged_surface(bytes, hint_path, target_w, target_h),
        "gbr" => decode_gbr_bytes(bytes, hint_path),
        _ => Err(format!(
            "Unsupported image format '{}' (supported: .png, .jpg/.jpeg, .webp, .svg, .psd/.psb, .gbr)",
            hint_path.display()
        )),
    }
}

pub fn decode_png_bytes(raw: &[u8], path: &Path) -> Result<TileSurface, String> {
    let mut decoder = png::Decoder::new(Cursor::new(raw));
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

pub fn decode_jpeg_bytes(raw: &[u8], path: &Path) -> Result<TileSurface, String> {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(raw));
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
        other => return Err(format!("Unsupported JPEG pixel format {other:?}")),
    }
    Ok(surf)
}

/// Decode lossy VP8 or lossless VP8L WebP (with or without alpha) in pure Rust (`image-webp`).
pub fn decode_webp_bytes(raw: &[u8], path: &Path) -> Result<TileSurface, String> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(raw))
        .map_err(|e| format!("WebP header decode error '{}': {e}", path.display()))?;
    let (w, h) = decoder.dimensions();
    let has_alpha = decoder.has_alpha();
    let buf_size = decoder
        .output_buffer_size()
        .ok_or_else(|| "WebP dimensions overflow buffer size".to_string())?;
    let mut buf = vec![0_u8; buf_size];
    decoder
        .read_image(&mut buf)
        .map_err(|e| format!("WebP frame decode error '{}': {e}", path.display()))?;

    let mut surf = TileSurface::new(w, h);
    if has_alpha {
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let c = Srgb8([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]).to_premul_linear();
                if c.0[3] > 1e-6 {
                    surf.set(x as i32, y as i32, c);
                }
            }
        }
    } else {
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 3;
                let c = Srgb8([buf[i], buf[i + 1], buf[i + 2], 255]).to_premul_linear();
                surf.set(x as i32, y as i32, c);
            }
        }
    }
    Ok(surf)
}

/// Rasterize W3C SVG vector files (`resvg` + `usvg` + `tiny-skia`) at arbitrary crisp target resolution!
pub fn decode_svg_bytes(
    raw: &[u8],
    path: &Path,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> Result<TileSurface, String> {
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(raw, &opt)
        .map_err(|e| format!("SVG parse error '{}': {e}", path.display()))?;
    let svg_size = tree.size();
    let nat_w = svg_size.width().max(1.0);
    let nat_h = svg_size.height().max(1.0);

    let (out_w, out_h) = match (target_w, target_h) {
        (Some(w), Some(h)) => (w.max(1), h.max(1)),
        (Some(w), None) => {
            let w = w.max(1);
            let h = ((w as f32 * (nat_h / nat_w)).round() as u32).max(1);
            (w, h)
        }
        (None, Some(h)) => {
            let h = h.max(1);
            let w = ((h as f32 * (nat_w / nat_h)).round() as u32).max(1);
            (w, h)
        }
        (None, None) => (nat_w.ceil() as u32, nat_h.ceil() as u32),
    };

    let mut pixmap = resvg::tiny_skia::Pixmap::new(out_w, out_h)
        .ok_or_else(|| format!("Invalid SVG raster size {out_w}x{out_h}"))?;
    let sx = out_w as f32 / nat_w;
    let sy = out_h as f32 / nat_h;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );

    // Convert tiny-skia's sRGB-premultiplied RGBA8 pixels cleanly to Strata's linear-premultiplied RGBA!
    let data = pixmap.data();
    let mut surf = TileSurface::new(out_w, out_h);
    for y in 0..out_h as usize {
        for x in 0..out_w as usize {
            let i = (y * out_w as usize + x) * 4;
            let pa = data[i + 3];
            if pa == 0 {
                continue;
            }
            // Unpremultiply in sRGB8, then convert via exact sRGB->Linear premultiplied curve
            let af = f32::from(pa) / 255.0;
            let sr = ((f32::from(data[i]) / af).round().clamp(0.0, 255.0)) as u8;
            let sg = ((f32::from(data[i + 1]) / af).round().clamp(0.0, 255.0)) as u8;
            let sb = ((f32::from(data[i + 2]) / af).round().clamp(0.0, 255.0)) as u8;
            surf.set(
                x as i32,
                y as i32,
                Srgb8([sr, sg, sb, pa]).to_premul_linear(),
            );
        }
    }
    Ok(surf)
}

/// Decode GIMP `.gbr` v2 brush files (`1` byte/px grayscale alpha mask or `4` byte/px RGBA stamp).
pub fn decode_gbr_bytes(raw: &[u8], path: &Path) -> Result<TileSurface, String> {
    if raw.len() < 28 || &raw[20..24] != b"GIMP" {
        return Err(format!("Invalid GIMP .gbr header in '{}'", path.display()));
    }
    let header_size = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    let version = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
    let width = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]);
    let height = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]);
    let bpp = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);

    if version != 2 || width == 0 || height == 0 || header_size > raw.len() {
        return Err(format!(
            "Unsupported .gbr version={version} dims={width}x{height} in '{}'",
            path.display()
        ));
    }
    let data = &raw[header_size..];
    let needed = (width as usize) * (height as usize) * (bpp as usize);
    if data.len() < needed {
        return Err(format!("Truncated .gbr pixel payload in '{}'", path.display()));
    }

    let mut surf = TileSurface::new(width, height);
    match bpp {
        1 => {
            // Grayscale `.gbr`: byte value IS brush alpha coverage (white color with `val` alpha)
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let a = data[y * width as usize + x];
                    if a > 0 {
                        surf.set(x as i32, y as i32, Srgb8([255, 255, 255, a]).to_premul_linear());
                    }
                }
            }
        }
        4 => {
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let i = (y * width as usize + x) * 4;
                    let c = Srgb8([data[i], data[i + 1], data[i + 2], data[i + 3]]).to_premul_linear();
                    if c.0[3] > 1e-6 {
                        surf.set(x as i32, y as i32, c);
                    }
                }
            }
        }
        _ => return Err(format!("Unsupported .gbr bytes_per_pixel={bpp}")),
    }
    Ok(surf)
}

/// Encode a grayscale GIMP `.gbr` v2 brush binary from a `TileSurface` (using alpha * luminance).
pub fn encode_gbr_v2_bytes(surf: &TileSurface, name: &str, spacing_pct: u32) -> Vec<u8> {
    let mut name_c = name.as_bytes().to_vec();
    name_c.push(0);
    let header_size = (28 + name_c.len()) as u32;
    let mut out = Vec::with_capacity(header_size as usize + (surf.width * surf.height) as usize);
    out.extend_from_slice(&header_size.to_be_bytes());
    out.extend_from_slice(&2_u32.to_be_bytes()); // version 2
    out.extend_from_slice(&surf.width.to_be_bytes());
    out.extend_from_slice(&surf.height.to_be_bytes());
    out.extend_from_slice(&1_u32.to_be_bytes()); // 1 bpp grayscale mask
    out.extend_from_slice(b"GIMP");
    out.extend_from_slice(&spacing_pct.clamp(1, 1000).to_be_bytes());
    out.extend_from_slice(&name_c);
    for y in 0..surf.height as i32 {
        for x in 0..surf.width as i32 {
            let a = (surf.get(x, y).0[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            out.push(a);
        }
    }
    out
}
