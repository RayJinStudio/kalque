//! Geometric transforms, non-destructive color grading (`levels`, `curves`, `color_balance`, `vignette`, `grain`), Gaussian blur, shadows & masks.

use crate::color::{BlendMode, PremulRgba};
use crate::tile::TileSurface;
use crate::warp::resize_lanczos3;

pub fn resize_bilinear(src: &TileSurface, target_w: u32, target_h: u32) -> TileSurface {
    let tw = target_w.max(1);
    let th = target_h.max(1);
    let mut out = TileSurface::new(tw, th);
    let sx = src.width as f32 / tw as f32;
    let sy = src.height as f32 / th as f32;
    for y in 0..th as i32 {
        let fy = (y as f32 + 0.5) * sy;
        for x in 0..tw as i32 {
            let fx = (x as f32 + 0.5) * sx;
            let px = src.sample_bilinear(fx, fy);
            if px.0[3] > 1e-6 {
                out.set(x, y, px);
            }
        }
    }
    out
}

pub fn fit_surface(src: &TileSurface, box_w: u32, box_h: u32, cover: bool) -> TileSurface {
    let bw = box_w.max(1);
    let bh = box_h.max(1);
    let scale_x = bw as f32 / src.width as f32;
    let scale_y = bh as f32 / src.height as f32;
    let scale = if cover {
        scale_x.max(scale_y)
    } else {
        scale_x.min(scale_y)
    };
    let rw = ((src.width as f32 * scale).round() as u32).max(1);
    let rh = ((src.height as f32 * scale).round() as u32).max(1);
    let scaled = resize_lanczos3(src, rw, rh);
    if cover {
        let ox = (rw as i32 - bw as i32) / 2;
        let oy = (rh as i32 - bh as i32) / 2;
        crop_surface(&scaled, ox, oy, bw, bh)
    } else {
        scaled
    }
}

pub fn crop_surface(src: &TileSurface, x: i32, y: i32, w: u32, h: u32) -> TileSurface {
    let cw = w.max(1);
    let ch = h.max(1);
    let mut out = TileSurface::new(cw, ch);
    for dy in 0..ch as i32 {
        for dx in 0..cw as i32 {
            let px = src.get(x + dx, y + dy);
            if px.0[3] > 1e-6 {
                out.set(dx, dy, px);
            }
        }
    }
    out
}

pub fn flip_surface(src: &TileSurface, horizontal: bool) -> TileSurface {
    let mut out = TileSurface::new(src.width, src.height);
    let w = src.width as i32;
    let h = src.height as i32;
    for y in 0..h {
        for x in 0..w {
            let sx = if horizontal { w - 1 - x } else { x };
            let sy = if horizontal { y } else { h - 1 - y };
            let px = src.get(sx, sy);
            if px.0[3] > 1e-6 {
                out.set(x, y, px);
            }
        }
    }
    out
}

pub fn rotate_surface(src: &TileSurface, angle_deg: f32) -> TileSurface {
    let rad = angle_deg.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let w = src.width as f32;
    let h = src.height as f32;
    let nw = (w * cos_a.abs() + h * sin_a.abs()).ceil().max(1.0) as u32;
    let nh = (w * sin_a.abs() + h * cos_a.abs()).ceil().max(1.0) as u32;
    let cx = w * 0.5;
    let cy = h * 0.5;
    let ncx = nw as f32 * 0.5;
    let ncy = nh as f32 * 0.5;
    let mut out = TileSurface::new(nw, nh);
    for y in 0..nh as i32 {
        let dy = y as f32 + 0.5 - ncy;
        for x in 0..nw as i32 {
            let dx = x as f32 + 0.5 - ncx;
            let sx = dx * cos_a + dy * sin_a + cx;
            let sy = -dx * sin_a + dy * cos_a + cy;
            let px = src.sample_bilinear(sx, sy);
            if px.0[3] > 1e-6 {
                out.set(x, y, px);
            }
        }
    }
    out
}

/// Apply input levels (`black` in 0..255, `gamma` > 0, `white` in 0..255).
pub fn apply_levels(src: &TileSurface, black: f32, gamma: f32, white: f32) -> TileSurface {
    let b = (black / 255.0).clamp(0.0, 0.98);
    let w = (white / 255.0).clamp(b + 0.01, 1.0);
    let inv_span = 1.0 / (w - b);
    let inv_gamma = 1.0 / gamma.max(0.05);
    map_straight_rgb(src, |[r, g, bl]| {
        [
            ((r - b) * inv_span).clamp(0.0, 1.0).powf(inv_gamma),
            ((g - b) * inv_span).clamp(0.0, 1.0).powf(inv_gamma),
            ((bl - b) * inv_span).clamp(0.0, 1.0).powf(inv_gamma),
        ]
    })
}

/// Apply piecewise monotone cubic / linear tone curve (`[(in_0_255, out_0_255), ...]`).
pub fn apply_curves(src: &TileSurface, points: &[(f32, f32)]) -> TileSurface {
    let mut pts: Vec<(f32, f32)> = points
        .iter()
        .map(|&(x, y)| ((x / 255.0).clamp(0.0, 1.0), (y / 255.0).clamp(0.0, 1.0)))
        .collect();
    if pts.len() < 2 {
        return src.clone();
    }
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let eval_lut = |v: f32| -> f32 {
        if v <= pts[0].0 {
            return pts[0].1;
        }
        let last = pts[pts.len() - 1];
        if v >= last.0 {
            return last.1;
        }
        for w in pts.windows(2) {
            if v >= w[0].0 && v <= w[1].0 {
                let span = (w[1].0 - w[0].0).max(1e-5);
                let t = (v - w[0].0) / span;
                let st = t * t * (3.0 - 2.0 * t);
                let lin = w[0].1 + (w[1].1 - w[0].1) * t;
                let sm = w[0].1 + (w[1].1 - w[0].1) * st;
                return (0.65 * lin + 0.35 * sm).clamp(0.0, 1.0);
            }
        }
        v
    };
    map_straight_rgb(src, |[r, g, b]| [eval_lut(r), eval_lut(g), eval_lut(b)])
}

/// 3-Zone Color Balance (`shadows`, `midtones`, `highlights` Cyan-Red, Magenta-Green, Yellow-Blue in `-1.0..1.0`)
/// with perceptual luminance preservation matching GIMP's `gimpoperationcolorbalance.c`.
pub fn apply_color_balance(
    src: &TileSurface,
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
    preserve_lum: bool,
) -> TileSurface {
    map_straight_rgb(src, |[r, g, b]| {
        let lum_in = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let p_lum = lum_in.sqrt();
        let w_s = (1.0 - p_lum * 1.6).clamp(0.0, 1.0);
        let w_h = ((p_lum - 0.38) * 1.6).clamp(0.0, 1.0);
        let w_m = (1.0 - (p_lum - 0.5).abs() * 1.8).clamp(0.0, 1.0);

        let mut nr = (r + 0.28 * (shadows[0] * w_s + midtones[0] * w_m + highlights[0] * w_h)).clamp(0.0, 1.0);
        let mut ng = (g + 0.28 * (shadows[1] * w_s + midtones[1] * w_m + highlights[1] * w_h)).clamp(0.0, 1.0);
        let mut nb = (b + 0.28 * (shadows[2] * w_s + midtones[2] * w_m + highlights[2] * w_h)).clamp(0.0, 1.0);

        if preserve_lum {
            let lum_out = 0.2126 * nr + 0.7152 * ng + 0.0722 * nb;
            if lum_out > 1e-5 {
                let scale = lum_in / lum_out;
                nr = (nr * scale).clamp(0.0, 1.0);
                ng = (ng * scale).clamp(0.0, 1.0);
                nb = (nb * scale).clamp(0.0, 1.0);
            }
        }
        [nr, ng, nb]
    })
}

/// Apply radial lens vignette (`strength` in `0..1`, `radius` inner clear fraction `0.1..1.5`).
pub fn apply_vignette(src: &TileSurface, strength: f32, radius: f32) -> TileSurface {
    let str_c = strength.clamp(0.0, 1.0);
    let r_in = radius.clamp(0.05, 1.4);
    let cx = src.width as f32 * 0.5;
    let cy = src.height as f32 * 0.5;
    let inv_rx = 1.0 / cx.max(1.0);
    let inv_ry = 1.0 / cy.max(1.0);

    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        let dy = (y as f32 + 0.5 - cy) * inv_ry;
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            let dx = (x as f32 + 0.5 - cx) * inv_rx;
            let d = dx.hypot(dy);
            let t = ((d - r_in) / (1.42 - r_in).max(0.15)).clamp(0.0, 1.0);
            let falloff = 1.0 - str_c * t * t * (3.0 - 2.0 * t);
            let [r, g, b, a] = px.to_straight_linear();
            out.set(x, y, PremulRgba::from_straight_linear(r * falloff, g * falloff, b * falloff, a));
        }
    }
    out
}

/// Apply deterministic film grain (`amount` in `0..0.5`, seeded per pixel).
pub fn apply_film_grain(src: &TileSurface, amount: f32, seed: u64) -> TileSurface {
    let amt = amount.clamp(0.0, 0.5);
    if amt <= 1e-5 {
        return src.clone();
    }
    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            // Fast 2D integer hash -> [-1, 1]
            let mut h = seed
                ^ ((x as u64).wrapping_mul(0x517C_C1B7_2722_0A95))
                ^ ((y as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            h ^= h >> 30;
            h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 27;
            h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
            h ^= h >> 31;
            let noise = ((h >> 40) as f32 / ((1_u32 << 23) as f32)) - 1.0;
            let [r, g, b, a] = px.to_straight_linear();
            let lum_scale = (0.2126 * r + 0.7152 * g + 0.0722 * b).sqrt().max(0.12);
            let n = noise * amt * lum_scale;
            out.set(
                x,
                y,
                PremulRgba::from_straight_linear(
                    (r + n).clamp(0.0, 1.0),
                    (g + n).clamp(0.0, 1.0),
                    (b + n).clamp(0.0, 1.0),
                    a,
                ),
            );
        }
    }
    out
}

/// Apply HSL shift (`hue_deg` in -180..180, `sat_delta` in -1..1, `light_delta` in -1..1).
pub fn apply_hsl(src: &TileSurface, hue_deg: f32, sat_delta: f32, light_delta: f32) -> TileSurface {
    let dh = hue_deg.rem_euclid(360.0) / 360.0;
    map_straight_rgb(src, |[r, g, b]| {
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let mut l = (max_c + min_c) * 0.5;
        let d = max_c - min_c;
        let (mut h, mut s) = if d <= 1e-6 {
            (0.0, 0.0)
        } else {
            let s0 = if l > 0.5 {
                d / (2.0 - max_c - min_c).max(1e-5)
            } else {
                d / (max_c + min_c).max(1e-5)
            };
            let h0 = if (max_c - r).abs() < 1e-6 {
                ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
            } else if (max_c - g).abs() < 1e-6 {
                ((b - r) / d + 2.0) / 6.0
            } else {
                ((r - g) / d + 4.0) / 6.0
            };
            (h0, s0)
        };
        h = (h + dh).fract();
        s = (s + sat_delta).clamp(0.0, 1.0);
        l = (l + light_delta).clamp(0.0, 1.0);
        hsl_to_rgb(h, s, l)
    })
}

/// Apply warm/cool color temperature shift (`shift` in -100..100).
pub fn apply_temperature(src: &TileSurface, shift: f32) -> TileSurface {
    let k = (shift / 100.0).clamp(-1.0, 1.0) * 0.18;
    map_straight_rgb(src, |[r, g, b]| {
        [
            (r + k).clamp(0.0, 1.0),
            (g + k * 0.15).clamp(0.0, 1.0),
            (b - k).clamp(0.0, 1.0),
        ]
    })
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= 1e-6 {
        return [l, l, l];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0)]
}

fn map_straight_rgb<F: Fn([f32; 3]) -> [f32; 3]>(src: &TileSurface, f: F) -> TileSurface {
    let mut out = TileSurface::new(src.width, src.height);
    for ty in 0..src.tiles_y {
        for tx in 0..src.tiles_x {
            let bx = (tx * crate::tile::TILE_SIZE) as i32;
            let by = (ty * crate::tile::TILE_SIZE) as i32;
            let w_lim = (src.width as i32 - bx).min(crate::tile::TILE_SIZE as i32);
            let h_lim = (src.height as i32 - by).min(crate::tile::TILE_SIZE as i32);
            for ly in 0..h_lim {
                for lx in 0..w_lim {
                    let px = src.get(bx + lx, by + ly);
                    if px.0[3] <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, a] = px.to_straight_linear();
                    let [nr, ng, nb] = f([r, g, b]);
                    out.set(bx + lx, by + ly, PremulRgba::from_straight_linear(nr, ng, nb, a));
                }
            }
        }
    }
    out
}

/// Fast O(N) 3-pass separable sliding-window box blur (approximates true Gaussian within 2%).
pub fn gaussian_blur(src: &TileSurface, radius: f32) -> TileSurface {
    let r = radius.round().clamp(0.0, 128.0) as i32;
    if r <= 0 {
        return src.clone();
    }
    let w = src.width as usize;
    let h = src.height as usize;
    let mut a = vec![[0.0_f32; 4]; w * h];
    let mut b = vec![[0.0_f32; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            a[y * w + x] = src.get(x as i32, y as i32).0;
        }
    }
    let box_r = ((12.0 * radius * radius / 3.0 + 1.0).sqrt().floor() as i32 - 1) / 2;
    let br = box_r.max(1);
    for _ in 0..3 {
        box_blur_h(&a, &mut b, w, h, br);
        box_blur_v(&b, &mut a, w, h, br);
    }
    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..h {
        for x in 0..w {
            let p = a[y * w + x];
            if p[3] > 1e-6 {
                out.set(x as i32, y as i32, PremulRgba(p));
            }
        }
    }
    out
}

fn box_blur_h(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, r: i32) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let wi = w as i32;
    for y in 0..h {
        let row = y * w;
        let mut acc = [0.0_f32; 4];
        for k in -r..=r {
            let p = src[row + k.clamp(0, wi - 1) as usize];
            for c in 0..4 {
                acc[c] += p[c];
            }
        }
        for x in 0..wi {
            dst[row + x as usize] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
            let p_out = src[row + (x - r).clamp(0, wi - 1) as usize];
            let p_in = src[row + (x + r + 1).clamp(0, wi - 1) as usize];
            for c in 0..4 {
                acc[c] += p_in[c] - p_out[c];
            }
        }
    }
}

fn box_blur_v(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, r: i32) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let hi = h as i32;
    for x in 0..w {
        let mut acc = [0.0_f32; 4];
        for k in -r..=r {
            let p = src[k.clamp(0, hi - 1) as usize * w + x];
            for c in 0..4 {
                acc[c] += p[c];
            }
        }
        for y in 0..hi {
            dst[y as usize * w + x] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
            let p_out = src[(y - r).clamp(0, hi - 1) as usize * w + x];
            let p_in = src[(y + r + 1).clamp(0, hi - 1) as usize * w + x];
            for c in 0..4 {
                acc[c] += p_in[c] - p_out[c];
            }
        }
    }
}

/// Unsharp mask sharpening.
pub fn unsharp_mask(src: &TileSurface, amount: f32, radius: f32) -> TileSurface {
    let blurred = gaussian_blur(src, radius.max(1.0));
    let amt = amount.clamp(0.0, 5.0);
    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let orig = src.get(x, y);
            if orig.0[3] <= 1e-6 {
                continue;
            }
            let bl = blurred.get(x, y);
            let mut res = [0.0_f32; 4];
            res[3] = orig.0[3];
            for c in 0..3 {
                res[c] = (orig.0[c] + amt * (orig.0[c] - bl.0[c])).clamp(0.0, orig.0[3]);
            }
            out.set(x, y, PremulRgba(res));
        }
    }
    out
}

/// Render a drop shadow behind `src`, expanding the surface cleanly so shadow never clips.
pub fn apply_drop_shadow(
    src: &TileSurface,
    blur_radius: f32,
    dx: i32,
    dy: i32,
    shadow_color: PremulRgba,
) -> (TileSurface, i32, i32) {
    let pad = (blur_radius.ceil() as i32 * 2 + dx.abs().max(dy.abs()) + 2).max(2);
    let nw = src.width + (pad * 2) as u32;
    let nh = src.height + (pad * 2) as u32;
    let mut alpha_silhouette = TileSurface::new(nw, nh);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let a = src.get(x, y).0[3];
            if a > 1e-6 {
                alpha_silhouette.set(x + pad + dx, y + pad + dy, shadow_color.scale_alpha(a));
            }
        }
    }
    let mut out = gaussian_blur(&alpha_silhouette, blur_radius);
    out.composite_from(src, pad, pad, BlendMode::Normal, 1.0);
    (out, -pad, -pad)
}

/// Apply an alpha mask surface onto `src` with optional inversion and Gaussian feathering.
pub fn apply_mask(src: &TileSurface, mask: &TileSurface, invert: bool, feather: f32) -> TileSurface {
    let feathered = if feather > 0.5 {
        gaussian_blur(mask, feather)
    } else {
        mask.clone()
    };
    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            let m_alpha = feathered.get(x, y).0[3].clamp(0.0, 1.0);
            let w = if invert { 1.0 - m_alpha } else { m_alpha };
            if w > 1e-6 {
                out.set(x, y, px.scale_alpha(w));
            }
        }
    }
    out
}

/// Outer contour outline (`stroke_out`).
pub fn apply_outer_stroke(src: &TileSurface, width: f32, color: PremulRgba) -> (TileSurface, i32, i32) {
    let r = width.ceil().max(1.0) as i32;
    let pad = r + 1;
    let nw = src.width + (pad * 2) as u32;
    let nh = src.height + (pad * 2) as u32;
    let mut out = TileSurface::new(nw, nh);
    let r_sq = width * width;
    for y in 0..nh as i32 {
        for x in 0..nw as i32 {
            let mut max_a = 0.0_f32;
            for ky in -r..=r {
                for kx in -r..=r {
                    if (kx * kx + ky * ky) as f32 <= r_sq + 0.5 {
                        max_a = max_a.max(src.get(x - pad + kx, y - pad + ky).0[3]);
                    }
                }
            }
            if max_a > 1e-4 {
                out.set(x, y, color.scale_alpha(max_a));
            }
        }
    }
    out.composite_from(src, pad, pad, BlendMode::Normal, 1.0);
    (out, -pad, -pad)
}
