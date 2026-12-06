//! 1:1 port of GIMP `app/core/gimpbrush-load.c` & `gimpbrush-save.c` (`.gbr` v2 grayscale & RGBA brush codec).

use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::Srgb8;
use std::path::Path;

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
