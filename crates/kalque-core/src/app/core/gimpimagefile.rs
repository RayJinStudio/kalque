//! 1:1 port of GIMP `app/core/gimpimagefile.c` + in-memory WASM Virtual Asset Store (`vfs`):
//! Unified auto-detecting loader for PNG, JPEG, WebP, vector SVG (`resvg`), GIMP `.gbr`, and `.psd`/`.psb`.

use super::gimpbrush::decode_gbr_bytes;
use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::Srgb8;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;


thread_local! {
    static VIRTUAL_ASSETS: RefCell<BTreeMap<String, Vec<u8>>> = const { RefCell::new(BTreeMap::new()) };
    static VIRTUAL_DEFAULT_FONT: RefCell<Option<(Vec<u8>, u32)>> = const { RefCell::new(None) };
}

/// Register or overwrite an in-memory file buffer (used by WASM hosts / `npx` bridge / unit tests).
pub fn vfs_put_asset(key: &str, bytes: Vec<u8>) {
    VIRTUAL_ASSETS.with(|cell| {
        let mut map = cell.borrow_mut();
        if let Some(fname) = Path::new(key).file_name().and_then(|s| s.to_str()) {
            map.insert(fname.to_string(), bytes.clone());
        }
        map.insert(key.to_string(), bytes);
    });
}

pub fn vfs_clear_assets() {
    VIRTUAL_ASSETS.with(|cell| cell.borrow_mut().clear());
    crate::app::text::gimptextlayout::clear_font_vec_cache();
}

/// Register an in-memory default `.ttf`/`.ttc` font buffer (used by WASM hosts so CJK/Latin renders identically).
pub fn vfs_set_default_font(bytes: Vec<u8>, collection_index: u32) {
    VIRTUAL_DEFAULT_FONT.with(|cell| {
        *cell.borrow_mut() = Some((bytes, collection_index));
    });
    crate::app::text::gimptextlayout::clear_font_vec_cache();
}

pub fn vfs_get_default_font() -> Option<(Vec<u8>, u32)> {
    VIRTUAL_DEFAULT_FONT.with(|cell| cell.borrow().clone())
}

/// Read asset bytes from virtual memory table first, falling back to OS filesystem on native targets.
pub fn read_asset_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let raw_str = path.to_string_lossy();
    let from_vfs = VIRTUAL_ASSETS.with(|cell| {
        let map = cell.borrow();
        if let Some(b) = map.get(raw_str.as_ref()) {
            return Some(b.clone());
        }
        if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
            if let Some(b) = map.get(fname) {
                return Some(b.clone());
            }
        }
        None
    });
    if let Some(bytes) = from_vfs {
        return Ok(bytes);
    }
    std::fs::read(path).map_err(|e| format!("Failed to read '{}': {e}", path.display()))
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
        return crate::plug_ins::file_psd::psd::load_psd_merged_surface(bytes, hint_path, target_w, target_h);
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
        "psd" | "psb" => crate::plug_ins::file_psd::psd::load_psd_merged_surface(bytes, hint_path, target_w, target_h),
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

    // Convert tiny-skia's sRGB-premultiplied RGBA8 pixels cleanly to Kalque's linear-premultiplied RGBA!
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

