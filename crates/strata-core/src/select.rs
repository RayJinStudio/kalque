//! Selection, Matting & Morphological Mask Engine (`magic_wand`, `select_color`, `chroma_key`, `grow`, `shrink`, `border`).

use crate::color::{PremulRgba, Srgb8};
use crate::filters::gaussian_blur;
use crate::tile::TileSurface;
use std::collections::VecDeque;

#[inline]
fn perceptual_color_dist(a: PremulRgba, b: PremulRgba) -> f32 {
    let ca = a.to_straight_linear();
    let cb = b.to_straight_linear();
    // Weighted perceptual RGB + alpha distance normalized to `[0, 1]`
    let dr = ca[0].sqrt() - cb[0].sqrt();
    let dg = ca[1].sqrt() - cb[1].sqrt();
    let db = ca[2].sqrt() - cb[2].sqrt();
    let da = ca[3] - cb[3];
    ((0.30 * dr * dr + 0.59 * dg * dg + 0.11 * db * db) * 0.85 + 0.15 * da * da).sqrt()
}

/// Contiguous flood-fill Magic Wand mask (`Alpha = 1.0` inside selected region).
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
    let tol = tolerance.clamp(0.005, 1.0);
    let ref_px = src.get(sx, sy);

    let mut visited = vec![false; (w as usize) * (h as usize)];
    let mut mask = TileSurface::new(src.width, src.height);
    let white = Srgb8::WHITE.to_premul_linear();
    let mut q = VecDeque::new();

    visited[(sy as usize) * (w as usize) + (sx as usize)] = true;
    q.push_back((sx, sy));

    while let Some((cx, cy)) = q.pop_front() {
        let d = perceptual_color_dist(src.get(cx, cy), ref_px);
        if d <= tol {
            // Smooth anti-aliased ramp near tolerance edge
            let edge_w = if d > tol * 0.8 {
                ((tol - d) / (tol * 0.2).max(1e-4)).clamp(0.15, 1.0)
            } else {
                1.0
            };
            mask.set(cx, cy, white.scale_alpha(edge_w));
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
    crate::filters::apply_mask(src, &bg_mask, true, 0.0)
}

/// Global non-contiguous color selection mask (`select_color`).
pub fn select_by_color_mask(
    src: &TileSurface,
    target: PremulRgba,
    tolerance: f32,
    feather: f32,
) -> TileSurface {
    let tol = tolerance.clamp(0.005, 1.0);
    let soft = (tol * 0.25).max(0.01);
    let white = Srgb8::WHITE.to_premul_linear();
    let mut mask = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-5 {
                continue;
            }
            let d = perceptual_color_dist(px, target);
            if d < tol + soft {
                let cov = (1.0 - (d - tol) / soft).clamp(0.0, 1.0);
                if cov > 1e-4 {
                    mask.set(x, y, white.scale_alpha(cov));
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

/// Studio Chroma-Key Matting (`chroma_key`) with soft alpha ramp and color-spill suppression (`despill`).
pub fn apply_chroma_key(
    src: &TileSurface,
    key_color: PremulRgba,
    tolerance: f32,
    softness: f32,
    despill: f32,
) -> TileSurface {
    let key = key_color.to_straight_linear();
    let key_cb = rgb_to_cbcr([key[0], key[1], key[2]]);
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
            let [mut r, mut g, mut b, a] = px.to_straight_linear();
            let cb = rgb_to_cbcr([r, g, b]);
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

            // Suppress green/blue screen color spill on semi-transparent hair & lit rims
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

            out.set(x, y, PremulRgba::from_straight_linear(r, g, b, a * fg_alpha));
        }
    }
    out
}

#[inline]
fn rgb_to_cbcr(rgb: [f32; 3]) -> [f32; 2] {
    // Convert linear to perceptual gamma (~sqrt) for uniform chroma plane distance
    let r = rgb[0].clamp(0.0, 1.0).sqrt();
    let g = rgb[1].clamp(0.0, 1.0).sqrt();
    let b = rgb[2].clamp(0.0, 1.0).sqrt();
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let cb = (b - y) * 0.564;
    let cr = (r - y) * 0.713;
    [cb, cr]
}

/// Morphological dilation (`radius > 0` = `grow`) or erosion (`radius < 0` = `shrink`) on layer alpha.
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
            for ky in -r..=r {
                let ny = y + ky;
                if !dilate && (ny < 0 || ny >= h) {
                    extremum_a = 0.0;
                    break;
                }
                if ny < 0 || ny >= h {
                    continue;
                }
                for kx in -r..=r {
                    if (kx * kx + ky * ky) as f32 > r_sq + 0.35 {
                        continue;
                    }
                    let nx = x + kx;
                    let sample = if nx < 0 || nx >= w {
                        PremulRgba::TRANSPARENT
                    } else {
                        src.get(nx, ny)
                    };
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
    let tint = color.unwrap_or_else(|| Srgb8::WHITE.to_premul_linear());
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let rim_a = (grown.get(x, y).0[3] - shrunk.get(x, y).0[3]).clamp(0.0, 1.0);
            if rim_a > 1e-4 {
                out.set(x, y, tint.scale_alpha(rim_a));
            }
        }
    }
    out
}
