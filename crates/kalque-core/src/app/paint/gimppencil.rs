//! 1:1 port of GIMP `app/paint/gimppencil.c` & pixel-art stroke rasterizer:
//! Hard-edged non-antialiased 1-bit dab mask (`mask >= 0.5`) + 1px Bresenham `pixel_perfect` L-corner cleanup.

use super::gimppaintcore_stroke::{
    brush_mask, compute_sample_kinematics, expand_symmetry, resample_arc_length, taper_factor,
    BrushSpec, PaintTelemetry, Rng64, SymmetryMode,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdynamics::PaintDynamicsSpec;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};

/// Paint crisp hard-edged pixel-art pencil strokes (`pencil` pipe operator).
/// - For `brush.radius <= 0.75` (1 px pixel-art pencil): traces exact integer Bresenham segments
///   and optionally removes 90-degree L-staircase double pixels (`pixel_perfect = true`).
/// - For `brush.radius > 0.75`: stamps 1-bit binary-thresholded (`brush_mask >= 0.5`, zero AA halo)
///   dabs snapped to integer pixel centers, with full symmetry & `PaintDynamicsSpec` support.
#[allow(clippy::too_many_arguments)]
pub fn paint_pencil(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    color: PremulRgba,
    mode: BlendMode,
    pixel_perfect: bool,
    taper: (f32, f32),
    sym: SymmetryMode,
    dynamics: Option<&PaintDynamicsSpec>,
    telemetry: &mut PaintTelemetry,
) {
    let w = surf.width as i32;
    let h = surf.height as i32;
    if w <= 0 || h <= 0 {
        return;
    }
    let wrap_tiling = matches!(sym, SymmetryMode::Tiling);
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);

    if brush.radius <= 0.75 && dynamics.is_none() {
        for ch in &all_chains {
            telemetry.spine_preview.push(ch.clone());
            let mut px_pts = rasterize_1px_chain(ch);
            if pixel_perfect && px_pts.len() >= 3 {
                px_pts = strip_l_corners(&px_pts);
            }
            for &(px, py) in &px_pts {
                plot_hard_pixel(surf, px, py, color, mode, wrap_tiling);
            }
            telemetry.dabs_applied += px_pts.len();
        }
        return;
    }

    let mut rng = Rng64::new(brush.seed);
    let step = if brush.radius <= 1.1 {
        0.75
    } else {
        (2.0 * brush.radius * brush.spacing.max(0.02)).max(0.75)
    };

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        let kin = compute_sample_kinematics(&samples, ch);

        for (idx, &(sx, sy, u)) in samples.iter().enumerate() {
            let tf = taper_factor(u, taper);
            let (dist_px, vel, tangent_rad) = kin[idx];
            let dyn_eval = dynamics.map_or_else(Default::default, |d| {
                d.evaluate(
                    u,
                    dist_px,
                    vel,
                    tangent_rad,
                    brush.hardness,
                    [rng.next_f32(), rng.next_f32(), rng.next_f32(), rng.next_f32()],
                )
            });

            let r = (brush.radius * tf * dyn_eval.size_mult * (1.0 + brush.jitter * 0.25 * rng.signed())).max(0.4);
            let dab_col = dyn_eval
                .color_override
                .unwrap_or(color)
                .scale_alpha(dyn_eval.opacity_mult);
            if dab_col.0[3] <= 1e-4 {
                continue;
            }

            let nx = -tangent_rad.sin();
            let ny = tangent_rad.cos();
            let sc_off = dyn_eval.scatter_normal_mult * brush.radius;
            let cx = (sx + nx * sc_off + brush.jitter * brush.radius * rng.signed()).floor() + 0.5;
            let cy = (sy + ny * sc_off + brush.jitter * brush.radius * rng.signed()).floor() + 0.5;

            if r <= 0.75 {
                plot_hard_pixel(surf, cx.floor() as i32, cy.floor() as i32, dab_col, mode, wrap_tiling);
                telemetry.dabs_applied += 1;
                continue;
            }

            let ang = brush.angle_deg.to_radians() + dyn_eval.angle_offset_rad;
            let (cos_a, sin_a) = (ang.cos(), ang.sin());
            let hard = dyn_eval.hardness_override.unwrap_or(1.0);
            let ir = r.ceil() as i32 + 1;
            let x0 = cx.floor() as i32 - ir;
            let x1 = cx.ceil() as i32 + ir;
            let y0 = cy.floor() as i32 - ir;
            let y1 = cy.ceil() as i32 + ir;

            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
                for px in x0..=x1 {
                    let dx = px as f32 + 0.5 - cx;
                    // GIMP GimpPencil quantizes the brush mask to strict 0 or 1 (`>= 0.5`) so edges have zero AA blur!
                    let w_mask = brush_mask(dx, dy, r, hard, brush.aspect, cos_a, sin_a);
                    if w_mask >= 0.5 {
                        plot_hard_pixel(surf, px, py, dab_col, mode, wrap_tiling);
                    }
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

#[inline]
fn plot_hard_pixel(
    surf: &mut TileSurface,
    mut px: i32,
    mut py: i32,
    color: PremulRgba,
    mode: BlendMode,
    wrap: bool,
) {
    let w = surf.width as i32;
    let h = surf.height as i32;
    if wrap {
        px = px.rem_euclid(w);
        py = py.rem_euclid(h);
    } else if px < 0 || py < 0 || px >= w || py >= h {
        return;
    }
    if matches!(mode, BlendMode::Normal) && color.0[3] >= 0.999 {
        surf.set(px, py, color);
    } else {
        surf.blend_pixel(px, py, color, mode);
    }
}

fn rasterize_1px_chain(ch: &[(f32, f32)]) -> Vec<(i32, i32)> {
    if ch.is_empty() {
        return Vec::new();
    }
    let mut pts = Vec::new();
    let mut prev = (ch[0].0.floor() as i32, ch[0].1.floor() as i32);
    pts.push(prev);
    for &(fx, fy) in &ch[1..] {
        let cur = (fx.floor() as i32, fy.floor() as i32);
        if cur != prev {
            bresenham_append(prev.0, prev.1, cur.0, cur.1, &mut pts);
            prev = cur;
        }
    }
    pts
}

fn bresenham_append(mut x0: i32, mut y0: i32, x1: i32, y1: i32, out: &mut Vec<(i32, i32)>) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        if out.last().copied() != Some((x0, y0)) {
            out.push((x0, y0));
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

/// Pixel-art L-corner cleaner (Aseprite / GIMP pixel-perfect freehand rule):
/// Removes middle 4-connected corner pixels `(p[c])` when `p[c-1]` and `p[c+1]` form a 1px diagonal step.
fn strip_l_corners(pts: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut out = Vec::with_capacity(pts.len());
    let mut c = 0_usize;
    while c < pts.len() {
        if c > 0 && c + 1 < pts.len() {
            let prev = *out.last().unwrap_or(&pts[c - 1]);
            let cur = pts[c];
            let next = pts[c + 1];
            let d_prev = (cur.0 - prev.0).abs() + (cur.1 - prev.1).abs();
            let d_next = (next.0 - cur.0).abs() + (next.1 - cur.1).abs();
            let diag_span = (next.0 - prev.0).abs() == 1 && (next.1 - prev.1).abs() == 1;
            if d_prev == 1 && d_next == 1 && diag_span {
                c += 1;
                continue;
            }
        }
        out.push(pts[c]);
        c += 1;
    }
    out
}
