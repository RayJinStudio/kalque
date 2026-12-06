//! 1:1 port of GIMP `app/core/gimpchannel-select.c` & `gimppickable-contiguous-region.cc`:
//! Contiguous Magic Wand (`select_contiguous_region`), Select by Color, YCbCr Chroma Key, and morphological Grow/Shrink/Border.

use super::gimpbuffer::TileSurface;
use super::gimpdrawable_filters::{apply_mask, gaussian_blur};
use crate::app::operations::layer_modes::{PremulRgba, Srgb8};
use std::collections::VecDeque;


/// Exact `pixel_difference` from GIMP `app/core/gimppickable-contiguous-region.cc` lines 777–925:
/// - Operates on `R'G'B'A float` (`GIMP_SELECT_CRITERION_COMPOSITE`)
/// - Never selects transparent pixels (`col2[3] == 0`) when the reference pixel is opaque (`select_transparent = false`),
///   or compares alpha difference when the reference pixel itself is transparent
/// - Uses Chebyshev `L_inf` max component difference `max(|r1'-r2'|, |g1'-g2'|, |b1'-b2'|)`
/// - Applies GIMP's exact anti-aliasing ramp `aa = 1.5 - (max / threshold)`:
///   `aa <= 0 => 0.0`, `aa < 0.5 => aa * 2.0`, `aa >= 0.5 => 1.0`.
#[inline]
fn gimp_pixel_difference(col1: [f32; 4], col2: [f32; 4], threshold: f32, antialias: bool) -> f32 {
    let select_transparent = col1[3] <= 1e-6;
    if !select_transparent && col2[3] <= 1e-6 {
        return 0.0;
    }
    let max_diff = if select_transparent {
        (col1[3] - col2[3]).abs()
    } else {
        (col1[0] - col2[0])
            .abs()
            .max((col1[1] - col2[1]).abs())
            .max((col1[2] - col2[2]).abs())
    };

    if antialias && threshold > 0.0 {
        let aa = 1.5 - (max_diff / threshold);
        if aa <= 0.0 {
            0.0
        } else if aa < 0.5 {
            aa * 2.0
        } else {
            1.0
        }
    } else if max_diff > threshold {
        0.0
    } else {
        1.0
    }
}

/// Contiguous flood-fill Magic Wand mask (`Alpha = 1.0` inside selected region), matching GIMP's Fuzzy Select.
pub fn magic_wand_mask(
    src: &TileSurface,
    seed: (i32, i32),
    tolerance: f32,
    feather: f32,
) -> TileSurface {
    let w = src.width as i32;
    let h = src.height as i32;
    let sx = seed.0.clamp(0, w - 1);
    let sy = seed.1.clamp(0, h - 1);
    let tol = tolerance.clamp(0.0, 1.0);
    let ref_px = src.get(sx, sy).to_perceptual_srgba();

    let mut visited = vec![false; (w as usize) * (h as usize)];
    let mut mask = TileSurface::new(src.width, src.height);
    let white = Srgb8::WHITE.to_premul_linear();
    let mut q = VecDeque::new();

    visited[(sy as usize) * (w as usize) + (sx as usize)] = true;
    q.push_back((sx, sy));

    while let Some((cx, cy)) = q.pop_front() {
        let cov = gimp_pixel_difference(ref_px, src.get(cx, cy).to_perceptual_srgba(), tol, true);
        if cov > 0.0 {
            mask.set(cx, cy, white.scale_alpha(cov));
            for (nx, ny) in [(cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)] {
                if nx >= 0 && ny >= 0 && nx < w && ny < h {
                    let vi = (ny as usize) * (w as usize) + (nx as usize);
                    if !visited[vi] {
                        visited[vi] = true;
                        q.push_back((nx, ny));
                    }
                }
            }
        }
    }

    if feather > 0.4 {
        gaussian_blur(&mask, feather)
    } else {
        mask
    }
}

/// Knock out contiguous background starting from `seed` (`wand_cut`).
pub fn wand_cutout(src: &TileSurface, seed: (i32, i32), tolerance: f32, feather: f32) -> TileSurface {
    let bg_mask = magic_wand_mask(src, seed, tolerance, feather);
    apply_mask(src, &bg_mask, true, 0.0)
}

/// Global non-contiguous Select by Color mask (`select_color`), matching GIMP's `gimp_pickable_contiguous_region_by_color`.
pub fn select_by_color_mask(
    src: &TileSurface,
    target: PremulRgba,
    tolerance: f32,
    feather: f32,
) -> TileSurface {
    let tol = tolerance.clamp(0.0, 1.0);
    let target_p = target.to_perceptual_srgba();
    let white = Srgb8::WHITE.to_premul_linear();
    let mut mask = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let cov = gimp_pixel_difference(target_p, src.get(x, y).to_perceptual_srgba(), tol, true);
            if cov > 0.0 {
                mask.set(x, y, white.scale_alpha(cov));
            }
        }
    }
    if feather > 0.4 {
        gaussian_blur(&mask, feather)
    } else {
        mask
    }
}

/// Studio Chroma-Key Matting (`chroma_key`) with soft alpha ramp and color-spill suppression (`despill`).
pub fn apply_chroma_key(
    src: &TileSurface,
    key_color: PremulRgba,
    tolerance: f32,
    softness: f32,
    despill: f32,
) -> TileSurface {
    let key = key_color.to_perceptual_srgba();
    let key_cb = srgb_to_cbcr([key[0], key[1], key[2]]);
    let tol = tolerance.clamp(0.01, 0.9);
    let soft = softness.clamp(0.005, 0.5);
    let spill_amt = despill.clamp(0.0, 1.0);
    let green_dominant = key[1] > key[0] && key[1] > key[2];
    let blue_dominant = key[2] > key[0] && key[2] > key[1];

    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            let [r, mut g, mut b, a] = px.to_perceptual_srgba();
            let cb = srgb_to_cbcr([r, g, b]);
            let dist = (cb[0] - key_cb[0]).hypot(cb[1] - key_cb[1]);

            let fg_alpha = if dist <= tol {
                0.0
            } else if dist < tol + soft {
                (dist - tol) / soft
            } else {
                1.0
            };

            if fg_alpha <= 1e-5 {
                continue;
            }

            if spill_amt > 0.0 {
                if green_dominant {
                    let limit = r.max(b);
                    if g > limit {
                        g -= (g - limit) * spill_amt;
                    }
                } else if blue_dominant {
                    let limit = r.max(g);
                    if b > limit {
                        b -= (b - limit) * spill_amt;
                    }
                }
            }

            out.set(x, y, PremulRgba::from_perceptual_srgba(r, g, b, a * fg_alpha));
        }
    }
    out
}

#[inline]
fn srgb_to_cbcr([r, g, b]: [f32; 3]) -> [f32; 2] {
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let cb = (b - y) * 0.564;
    let cr = (r - y) * 0.713;
    [cb, cr]
}

/// Morphological dilation (`radius > 0` = `grow`, `gimpoperationgrow.c`) or erosion (`radius < 0` = `shrink`, `gimpoperationshrink.c`) on layer alpha.
pub fn morph_alpha(src: &TileSurface, radius_px: f32) -> TileSurface {
    let r = radius_px.abs().ceil() as i32;
    if r == 0 {
        return src.clone();
    }
    let dilate = radius_px > 0.0;
    let r_sq = radius_px * radius_px;
    let mut out = TileSurface::new(src.width, src.height);
    let w = src.width as i32;
    let h = src.height as i32;

    for y in 0..h {
        for x in 0..w {
            let center = src.get(x, y);
            if !dilate && center.0[3] <= 1e-6 {
                continue;
            }
            let mut extremum_a = if dilate { 0.0_f32 } else { 1.0_f32 };
            let mut best_rgb = center;
            // Note: GIMP `shrink` defaults `edge_lock = FALSE` (clamping image borders so canvas edges don't erode inward!)
            for ky in -r..=r {
                let ny = y + ky;
                if ny < 0 || ny >= h {
                    continue;
                }
                for kx in -r..=r {
                    if (kx * kx + ky * ky) as f32 > r_sq + 0.35 {
                        continue;
                    }
                    let nx = x + kx;
                    if nx < 0 || nx >= w {
                        continue;
                    }
                    let sample = src.get(nx, ny);
                    if dilate {
                        if sample.0[3] > extremum_a {
                            extremum_a = sample.0[3];
                            best_rgb = sample;
                        }
                    } else {
                        extremum_a = extremum_a.min(sample.0[3]);
                    }
                }
            }
            if extremum_a > 1e-5 {
                if dilate && center.0[3] <= 1e-4 {
                    let [sr, sg, sb, _] = best_rgb.to_straight_linear();
                    out.set(x, y, PremulRgba::from_straight_linear(sr, sg, sb, extremum_a));
                } else {
                    let [sr, sg, sb, _] = center.to_straight_linear();
                    out.set(x, y, PremulRgba::from_straight_linear(sr, sg, sb, extremum_a));
                }
            }
        }
    }
    out
}

/// Extract hollow alpha border mask of thickness `width_px` (`border`).
pub fn border_alpha(src: &TileSurface, width_px: f32, color: Option<PremulRgba>) -> TileSurface {
    let half = (width_px.max(1.0) * 0.5).max(0.5);
    let grown = morph_alpha(src, half);
    let shrunk = morph_alpha(src, -half);
    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let ga = grown.get(x, y).0[3];
            let sa = shrunk.get(x, y).0[3];
            let ba = (ga - sa).clamp(0.0, 1.0);
            if ba > 1e-4 {
                if let Some(c) = color {
                    out.set(x, y, c.scale_alpha(ba));
                } else {
                    let [r, g, b, _] = grown.get(x, y).to_straight_linear();
                    out.set(x, y, PremulRgba::from_straight_linear(r, g, b, ba));
                }
            }
        }
    }
    out
}
