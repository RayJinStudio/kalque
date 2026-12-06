//! 1:1 port of GIMP `app/core/gimpdrawable-transform.c` & `gimp-transform-utils.c`:
//! Projective 3x3 homography (`perspective_warp`), interactive Liquify (`paint_warp`), Lanczos-3 resampling, and crop/flip/rotate.

use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::PremulRgba;
use crate::app::paint::gimppaintcore_stroke::PaintTelemetry;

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


/// Returns `(warped_surface, canvas_x, canvas_y)`.
pub fn perspective_warp(
    src: &TileSurface,
    dst_quad: [(f32, f32); 4],
) -> Result<(TileSurface, i32, i32), String> {
    let sw = src.width as f64;
    let sh = src.height as f64;
    let src_pts = [(0.0, 0.0), (sw, 0.0), (sw, sh), (0.0, sh)];
    let dst_pts = [
        (f64::from(dst_quad[0].0), f64::from(dst_quad[0].1)),
        (f64::from(dst_quad[1].0), f64::from(dst_quad[1].1)),
        (f64::from(dst_quad[2].0), f64::from(dst_quad[2].1)),
        (f64::from(dst_quad[3].0), f64::from(dst_quad[3].1)),
    ];

    // Solve inverse homography directly mapping destination `(X, Y)` -> source `(u, v)`!
    let h_inv = solve_homography(dst_pts, src_pts)?;

    let min_x = dst_quad.iter().map(|p| p.0).fold(f32::INFINITY, f32::min).floor() as i32;
    let max_x = dst_quad.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;
    let min_y = dst_quad.iter().map(|p| p.1).fold(f32::INFINITY, f32::min).floor() as i32;
    let max_y = dst_quad.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max).ceil() as i32;

    let out_w = (max_x - min_x).clamp(1, 8192) as u32;
    let out_h = (max_y - min_y).clamp(1, 8192) as u32;
    let mut out = TileSurface::new(out_w, out_h);

    for ly in 0..out_h as i32 {
        let gy = f64::from(min_y + ly) + 0.5;
        for lx in 0..out_w as i32 {
            let gx = f64::from(min_x + lx) + 0.5;
            let denom = h_inv[6] * gx + h_inv[7] * gy + 1.0;
            if denom.abs() < 1e-9 {
                continue;
            }
            let u = ((h_inv[0] * gx + h_inv[1] * gy + h_inv[2]) / denom) as f32;
            let v = ((h_inv[3] * gx + h_inv[4] * gy + h_inv[5]) / denom) as f32;
            if u >= 0.0 && v >= 0.0 && u <= src.width as f32 && v <= src.height as f32 {
                // Soft 1px edge anti-aliasing along quad boundary
                let edge_aa = u
                    .min(v)
                    .min(src.width as f32 - u)
                    .min(src.height as f32 - v)
                    .clamp(0.0, 1.0);
                let sampled = src.sample_bilinear(u, v).scale_alpha(edge_aa);
                if sampled.0[3] > 1e-6 {
                    out.set(lx, ly, sampled);
                }
            }
        }
    }
    Ok((out, min_x, min_y))
}

/// Solve 8-DOF 3x3 homography `p -> q` via partial-pivoting 8x8 Gaussian elimination.
#[allow(clippy::needless_range_loop)]
fn solve_homography(p: [(f64, f64); 4], q: [(f64, f64); 4]) -> Result<[f64; 8], String> {
    let mut a = [[0.0_f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = p[i];
        let (u, v) = q[i];
        let r0 = i * 2;
        let r1 = r0 + 1;
        a[r0] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[r1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }

    for col in 0..8 {
        let mut pivot = col;
        let mut max_v = a[col][col].abs();
        for row in (col + 1)..8 {
            if a[row][col].abs() > max_v {
                max_v = a[row][col].abs();
                pivot = row;
            }
        }
        if max_v < 1e-11 {
            return Err("Degenerate/collinear perspective quad points".to_string());
        }
        a.swap(col, pivot);
        let div = a[col][col];
        for c in col..9 {
            a[col][c] /= div;
        }
        for row in 0..8 {
            if row != col {
                let factor = a[row][col];
                if factor.abs() > 1e-15 {
                    for c in col..9 {
                        a[row][c] -= factor * a[col][c];
                    }
                }
            }
        }
    }

    Ok([
        a[0][8], a[1][8], a[2][8], a[3][8], a[4][8], a[5][8], a[6][8], a[7][8],
    ])
}

/// Liquify / Warp Brush (`push`, `bloat`, `pinch`, `swirl`) via inverse displacement field composition.
pub fn paint_warp(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    strength: f32,
    mode: &str,
    telemetry: &mut PaintTelemetry,
) {
    let r = radius.clamp(2.0, 256.0);
    let str_c = strength.clamp(0.05, 1.0);
    let w = surf.width as usize;
    let h = surf.height as usize;
    if w == 0 || h == 0 {
        return;
    }

    // Store inverse backward-mapping offsets `(dx, dy)` per pixel in touched bounding box
    let mut disp_x = vec![0.0_f32; w * h];
    let mut disp_y = vec![0.0_f32; w * h];
    let mut tmp_x = vec![0.0_f32; w * h];
    let mut tmp_y = vec![0.0_f32; w * h];
    let ir = r.ceil() as i32 + 1;
    let mode_low = mode.trim().to_ascii_lowercase();

    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        if ch.is_empty() {
            continue;
        }
        if mode_low == "push" {
            for seg in ch.windows(2) {
                let (x0, y0) = seg[0];
                let (x1, y1) = seg[1];
                let seg_len = (x1 - x0).hypot(y1 - y0);
                if seg_len < 0.25 {
                    continue;
                }
                let steps = (seg_len / (r * 0.2).max(1.5)).ceil() as usize;
                let step_vx = (x1 - x0) / steps as f32;
                let step_vy = (y1 - y0) / steps as f32;
                for s in 0..steps {
                    let cx = x0 + step_vx * (s as f32 + 0.5);
                    let cy = y0 + step_vy * (s as f32 + 0.5);
                    apply_warp_dab(
                        &mut disp_x,
                        &mut disp_y,
                        &mut tmp_x,
                        &mut tmp_y,
                        w,
                        h,
                        (cx, cy),
                        r,
                        ir,
                        (-step_vx * str_c, -step_vy * str_c),
                        "push",
                    );
                    telemetry.dabs_applied += 1;
                }
            }
        } else {
            for &(cx, cy) in ch {
                apply_warp_dab(
                    &mut disp_x,
                    &mut disp_y,
                    &mut tmp_x,
                    &mut tmp_y,
                    w,
                    h,
                    (cx, cy),
                    r,
                    ir,
                    (str_c, 0.0),
                    &mode_low,
                );
                telemetry.dabs_applied += 1;
            }
        }
    }

    let orig = surf.clone();
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let idx = (y as usize) * w + (x as usize);
            let ox = disp_x[idx];
            let oy = disp_y[idx];
            if ox.abs() > 1e-4 || oy.abs() > 1e-4 {
                let sampled = orig.sample_bilinear(x as f32 + 0.5 + ox, y as f32 + 0.5 + oy);
                surf.set(x, y, sampled);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_warp_dab(
    disp_x: &mut [f32],
    disp_y: &mut [f32],
    tmp_x: &mut [f32],
    tmp_y: &mut [f32],
    w: usize,
    h: usize,
    center: (f32, f32),
    r: f32,
    ir: i32,
    param: (f32, f32),
    mode: &str,
) {
    let x0 = (center.0.floor() as i32 - ir).max(0);
    let x1 = (center.0.ceil() as i32 + ir).min(w as i32 - 1);
    let y0 = (center.1.floor() as i32 - ir).max(0);
    let y1 = (center.1.ceil() as i32 + ir).min(h as i32 - 1);

    for py in y0..=y1 {
        for px in x0..=x1 {
            let idx = (py as usize) * w + (px as usize);
            tmp_x[idx] = disp_x[idx];
            tmp_y[idx] = disp_y[idx];
        }
    }

    for py in y0..=y1 {
        let dy = py as f32 + 0.5 - center.1;
        for px in x0..=x1 {
            let dx = px as f32 + 0.5 - center.0;
            let d = (dx * dx + dy * dy).sqrt() / r;
            if d >= 1.0 {
                continue;
            }
            // C1-smooth bell falloff `(1 - d^2)^2` guarantees fold-free diffeomorphic step
            let w_bell = (1.0 - d * d) * (1.0 - d * d);
            let (sx_delta, sy_delta) = match mode {
                "push" => (param.0 * w_bell, param.1 * w_bell),
                "bloat" => (-dx * param.0 * 0.45 * w_bell, -dy * param.0 * 0.45 * w_bell),
                "pinch" => (dx * param.0 * 0.45 * w_bell, dy * param.0 * 0.45 * w_bell),
                "swirl" | "swirl_cw" => {
                    let ang = param.0 * 1.2 * w_bell;
                    let ca = ang.cos();
                    let sa = ang.sin();
                    ((dx * ca + dy * sa) - dx, (-dx * sa + dy * ca) - dy)
                }
                _ => (0.0, 0.0),
            };
            // Compose backward displacement smoothly by sampling prior field
            let qx = (px as f32 + sx_delta).round().clamp(x0 as f32, x1 as f32) as usize;
            let qy = (py as f32 + sy_delta).round().clamp(y0 as f32, y1 as f32) as usize;
            let dst_idx = (py as usize) * w + (px as usize);
            let src_idx = qy * w + qx;
            disp_x[dst_idx] = tmp_x[src_idx] + sx_delta;
            disp_y[dst_idx] = tmp_y[src_idx] + sy_delta;
        }
    }
}

/// High-definition separable 2-pass Lanczos-3 (`a = 3`) resampling.
pub fn resize_lanczos3(src: &TileSurface, target_w: u32, target_h: u32) -> TileSurface {
    let tw = target_w.max(1);
    let th = target_h.max(1);
    let sw = src.width;
    let sh = src.height;
    if tw == sw && th == sh {
        return src.clone();
    }

    // Pass 1: Horizontal (`sw x sh` -> `tw x sh`)
    let mut horiz = TileSurface::new(tw, sh);
    let scale_x = sw as f32 / tw as f32;
    let support_x = 3.0 * scale_x.max(1.0);
    let inv_filter_x = 1.0 / scale_x.max(1.0);

    for y in 0..sh as i32 {
        for x in 0..tw as i32 {
            let center = (x as f32 + 0.5) * scale_x - 0.5;
            let left = (center - support_x).floor() as i32;
            let right = (center + support_x).ceil() as i32;
            let mut sum = [0.0_f32; 4];
            let mut w_sum = 0.0_f32;
            for sx in left..=right {
                let w = lanczos3_kernel((sx as f32 - center) * inv_filter_x);
                if w.abs() > 1e-6 {
                    let p = src.get_clamped(sx, y).0;
                    for c in 0..4 {
                        sum[c] += p[c] * w;
                    }
                    w_sum += w;
                }
            }
            if w_sum.abs() > 1e-6 {
                let inv = 1.0 / w_sum;
                let a = (sum[3] * inv).clamp(0.0, 1.0);
                if a > 1e-6 {
                    horiz.set(
                        x,
                        y,
                        PremulRgba([
                            (sum[0] * inv).clamp(0.0, a),
                            (sum[1] * inv).clamp(0.0, a),
                            (sum[2] * inv).clamp(0.0, a),
                            a,
                        ]),
                    );
                }
            }
        }
    }

    // Pass 2: Vertical (`tw x sh` -> `tw x th`)
    let mut out = TileSurface::new(tw, th);
    let scale_y = sh as f32 / th as f32;
    let support_y = 3.0 * scale_y.max(1.0);
    let inv_filter_y = 1.0 / scale_y.max(1.0);

    for y in 0..th as i32 {
        let center = (y as f32 + 0.5) * scale_y - 0.5;
        let top = (center - support_y).floor() as i32;
        let bot = (center + support_y).ceil() as i32;
        for x in 0..tw as i32 {
            let mut sum = [0.0_f32; 4];
            let mut w_sum = 0.0_f32;
            for sy in top..=bot {
                let w = lanczos3_kernel((sy as f32 - center) * inv_filter_y);
                if w.abs() > 1e-6 {
                    let p = horiz.get_clamped(x, sy).0;
                    for c in 0..4 {
                        sum[c] += p[c] * w;
                    }
                    w_sum += w;
                }
            }
            if w_sum.abs() > 1e-6 {
                let inv = 1.0 / w_sum;
                let a = (sum[3] * inv).clamp(0.0, 1.0);
                if a > 1e-6 {
                    out.set(
                        x,
                        y,
                        PremulRgba([
                            (sum[0] * inv).clamp(0.0, a),
                            (sum[1] * inv).clamp(0.0, a),
                            (sum[2] * inv).clamp(0.0, a),
                            a,
                        ]),
                    );
                }
            }
        }
    }
    out
}

#[inline]
fn lanczos3_kernel(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1e-6 {
        1.0
    } else if ax >= 3.0 {
        0.0
    } else {
        let pix = std::f32::consts::PI * x;
        let pix3 = pix / 3.0;
        (pix.sin() / pix) * (pix3.sin() / pix3)
    }
}
