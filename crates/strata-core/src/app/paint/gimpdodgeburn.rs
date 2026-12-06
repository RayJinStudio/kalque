//! 1:1 port of GIMP `app/paint/gimpdodgeburn.c`, `gimpconvolve.c`, and `gimperaser.c`:
//! Shadows/Midtones/Highlights perceptual sRGB Dodge & Burn, local Blur/Sharpen convolve brush, and soft Eraser.

use super::gimppaintcore_stroke::{brush_mask, resample_arc_length, PaintTelemetry};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::PremulRgba;

#[inline]
fn odd_powf(x: f32, y: f32) -> f32 {
    if x >= 0.0 {
        x.powf(y)
    } else {
        -((-x).powf(y))
    }
}

/// GIMP-parity Dodge / Burn (`app/paint/gimpdodgeburn.c` + `gimp_gegl_dodgeburn` in `gimp-gegl-loops.cc`):
/// - Operates in **perceptual `R'G'B'A float`**
/// - Uses `GIMP_PAINT_CONSTANT` stroke-level accumulated mask over `orig_image` so overlapping dabs never over-expose
/// - Exact transfer formulas for `Highlights`, `Midtones` (`odd_powf`), and `Shadows`.
pub fn paint_dodge_burn(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    range: &str,
    exposure: f32,
    is_dodge: bool,
    telemetry: &mut PaintTelemetry,
) {
    let step = (2.0 * radius * 0.10).max(1.0);
    let signed_exp = if is_dodge {
        exposure.clamp(0.0, 1.0)
    } else {
        -exposure.clamp(0.0, 1.0)
    };
    let ir = radius.ceil() as i32 + 1;
    let w_img = surf.width as usize;
    let h_img = surf.height as usize;
    let orig_surf = surf.clone();
    let mut stroke_mask = vec![0.0_f32; w_img * h_img];
    let range_low = range.trim().to_ascii_lowercase();

    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            for dy in -ir..=ir {
                let py = sy.round() as i32 + dy;
                if py < 0 || py >= h_img as i32 {
                    continue;
                }
                for dx in -ir..=ir {
                    let px = sx.round() as i32 + dx;
                    if px < 0 || px >= w_img as i32 {
                        continue;
                    }
                    let dab_w = brush_mask(dx as f32, dy as f32, radius, 0.25, 1.0, 1.0, 0.0);
                    if dab_w <= 1e-4 {
                        continue;
                    }
                    let idx = (py as usize) * w_img + (px as usize);
                    // `GIMP_PAINT_CONSTANT` accumulates dab mask in `canvas_buf` up to 1.0
                    let m = (stroke_mask[idx] + dab_w).min(1.0);
                    stroke_mask[idx] = m;

                    let orig = orig_surf.get(px, py);
                    if orig.0[3] <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, a] = orig.to_perceptual_srgba();
                    let map_ch = |s: f32| -> f32 {
                        match range_low.as_str() {
                            "highlights" => s * (1.0 + signed_exp * (1.0 / 3.0)),
                            "shadows" => {
                                let factor = signed_exp.abs() * (1.0 / 3.0);
                                if signed_exp >= 0.0 {
                                    factor + s - factor * s
                                } else if s < factor {
                                    0.0
                                } else {
                                    (s - factor) / (1.0 - factor).max(1e-6)
                                }
                            }
                            _ => {
                                // midtones
                                let factor = if signed_exp < 0.0 {
                                    1.0 - signed_exp * (1.0 / 3.0)
                                } else {
                                    1.0 / (1.0 + signed_exp)
                                };
                                odd_powf(s, factor)
                            }
                        }
                    };
                    let dodged = PremulRgba::from_perceptual_srgba(
                        map_ch(r).clamp(0.0, 1.0),
                        map_ch(g).clamp(0.0, 1.0),
                        map_ch(b).clamp(0.0, 1.0),
                        a,
                    );
                    surf.set(px, py, orig.lerp(dodged, m));
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// GIMP-parity Convolve (`Blur` / `Sharpen` brush, `app/paint/gimpconvolve.c` lines 43–46 & 242–274)
/// and Eraser (`app/paint/gimperaser.c`):
/// - Uses GIMP's exact 3x3 matrix (`MIN_BLUR=64..MAX_BLUR=0.25`, `MIN_SHARPEN=-512..MAX_SHARPEN=-64`),
///   alpha-weighted RGB convolution, and `GIMP_PAINT_INCREMENTAL` per-dab canvas updates.
pub fn paint_convolve_or_erase(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    hardness: f32,
    amount: f32,
    mode: &str,
    telemetry: &mut PaintTelemetry,
) {
    let step = (2.0 * radius * 0.10).max(1.0);
    let ir = radius.ceil() as i32 + 1;
    let is_erase = mode == "erase";
    let is_sharpen = mode == "sharpen";
    let percent = amount.clamp(0.0, 1.0);
    let center_weight = if is_sharpen {
        -512.0 + percent * (-64.0 - (-512.0))
    } else {
        64.0 + percent * (0.25 - 64.0)
    };

    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            let x0 = (sx.round() as i32 - ir).max(0);
            let x1 = (sx.round() as i32 + ir).min(surf.width as i32 - 1);
            let y0 = (sy.round() as i32 - ir).max(0);
            let y1 = (sy.round() as i32 + ir).min(surf.height as i32 - 1);
            if x0 > x1 || y0 > y1 {
                continue;
            }

            if is_erase {
                for py in y0..=y1 {
                    let dy = (py - sy.round() as i32) as f32;
                    for px in x0..=x1 {
                        let dx = (px - sx.round() as i32) as f32;
                        let w = brush_mask(dx, dy, radius, hardness, 1.0, 1.0, 0.0);
                        if w > 1e-4 {
                            let cur = surf.get(px, py);
                            if cur.0[3] > 1e-6 {
                                surf.set(px, py, cur.scale_alpha((1.0 - w * percent).clamp(0.0, 1.0)));
                            }
                        }
                    }
                }
            } else {
                // Copy current dab ROI (`GIMP_PAINT_INCREMENTAL`), convolve with GIMP's 3x3 matrix, then replace!
                let bw = (x1 - x0 + 3) as usize;
                let bh = (y1 - y0 + 3) as usize;
                let mut roi = vec![[0.0_f32; 4]; bw * bh];
                for ry in 0..bh {
                    for rx in 0..bw {
                        roi[ry * bw + rx] = surf
                            .get_clamped(x0 - 1 + rx as i32, y0 - 1 + ry as i32)
                            .to_straight_linear();
                    }
                }

                let divisor_a = 8.0 + center_weight;
                for py in y0..=y1 {
                    let dy = (py - sy.round() as i32) as f32;
                    let ry = (py - y0 + 1) as usize;
                    for px in x0..=x1 {
                        let dx = (px - sx.round() as i32) as f32;
                        let w = brush_mask(dx, dy, radius, hardness, 1.0, 1.0, 0.0);
                        if w <= 1e-4 {
                            continue;
                        }
                        let rx = (px - x0 + 1) as usize;
                        let mut sum_rgb = [0.0_f32; 3];
                        let mut sum_a = 0.0_f32;
                        let mut rgb_div = 0.0_f32;
                        for ky in 0..3 {
                            for kx in 0..3 {
                                let k_w = if kx == 1 && ky == 1 { center_weight } else { 1.0 };
                                let p = roi[(ry + ky - 1) * bw + (rx + kx - 1)];
                                let aw = k_w * p[3];
                                sum_rgb[0] += aw * p[0];
                                sum_rgb[1] += aw * p[1];
                                sum_rgb[2] += aw * p[2];
                                rgb_div += aw;
                                sum_a += k_w * p[3];
                            }
                        }
                        let out_a = (sum_a / divisor_a).clamp(0.0, 1.0);
                        let conv_px = if rgb_div.abs() > 1e-6 && out_a > 1e-6 {
                            PremulRgba::from_straight_linear(
                                (sum_rgb[0] / rgb_div).clamp(0.0, 1.0),
                                (sum_rgb[1] / rgb_div).clamp(0.0, 1.0),
                                (sum_rgb[2] / rgb_div).clamp(0.0, 1.0),
                                out_a,
                            )
                        } else {
                            PremulRgba::TRANSPARENT
                        };
                        let cur = surf.get(px, py);
                        surf.set(px, py, cur.lerp(conv_px, w));
                    }
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

