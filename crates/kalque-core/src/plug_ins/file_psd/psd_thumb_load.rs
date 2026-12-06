//! 1:1 port of GIMP `plug-ins/file-psd/psd-thumb-load.c` (`load_resource_1033` & `load_resource_1036`):
//! Embedded JFIF thumbnail loader with BGR-swap handling for Photoshop 4.0 resource `1033`.

use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{PremulRgba, Srgb8};
use std::path::Path;

/// Parse Image Resource `1033` (BGR-swapped JPEG thumbnail!) or `1036` (RGB JPEG thumbnail),
/// matching GIMP `load_resource_1033` (`psd-image-res-load.c` lines 1013–1207).
pub fn parse_res_thumbnail(slice: &[u8], is_bgr_1033: bool) -> Option<TileSurface> {
    if slice.len() <= 28 {
        return None;
    }
    let format = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let width = i32::from_be_bytes([slice[4], slice[5], slice[6], slice[7]]);
    let height = i32::from_be_bytes([slice[8], slice[9], slice[10], slice[11]]);
    if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
        return None;
    }

    if format == 1 {
        // `kJpegRGB = 1`: JPEG bitstream starts at byte 28
        let jpeg_data = &slice[28..];
        let mut surf = crate::app::core::gimpimagefile::decode_jpeg_bytes(jpeg_data, Path::new("psd_thumbnail.jpg")).ok()?;
        if is_bgr_1033 {
            // GIMP `psd-image-res-load.c` line 1147: Resource `1033` stores BGR channel order inside JPEG!
            for y in 0..surf.height as i32 {
                for x in 0..surf.width as i32 {
                    let [r, g, b, a] = surf.get(x, y).to_straight_linear();
                    surf.set(x, y, PremulRgba::from_straight_linear(b, g, r, a));
                }
            }
        }
        Some(surf)
    } else if format == 0 {
        // `kRawRGB = 0`: uncompressed 24-bit RGB rows (`widthbytes` stride)
        let widthbytes = i32::from_be_bytes([slice[12], slice[13], slice[14], slice[15]]).max(width * 3) as usize;
        let raw = &slice[28..];
        let w = width as usize;
        let h = height as usize;
        if raw.len() < widthbytes * h {
            return None;
        }
        let mut surf = TileSurface::new(width as u32, height as u32);
        for y in 0..h {
            let row = &raw[y * widthbytes..];
            for x in 0..w {
                let o = x * 3;
                if o + 2 < row.len() {
                    let (r, g, b) = if is_bgr_1033 {
                        (row[o + 2], row[o + 1], row[o])
                    } else {
                        (row[o], row[o + 1], row[o + 2])
                    };
                    surf.set(x as i32, y as i32, Srgb8([r, g, b, 255]).to_premul_linear());
                }
            }
        }
        Some(surf)
    } else {
        None
    }
}

