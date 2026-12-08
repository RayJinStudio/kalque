//! 1:1 port of GIMP `app/paint/gimpbrushcore.c` & `gimppaintbrush.c`:
//! Parametric Gaussian/hardness brush stamping (`paint_stroke` / `paint_stroke_with_dynamics`)
//! and custom RGBA/GBR texture brush (`paint_texture_stroke` / `paint_texture_stroke_with_dynamics`).

use super::gimppaintcore_stroke::{
    brush_mask, compute_sample_kinematics, expand_symmetry, resample_arc_length, taper_factor,
    BrushSpec, PaintTelemetry, Rng64, SymmetryMode,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdynamics::PaintDynamicsSpec;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};

/// Paint brush stroke along curves using GIMP's diameter-based spacing (`2 * r * spacing`) and generated brush LUT.
#[allow(clippy::too_many_arguments)]
pub fn paint_stroke(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    color: PremulRgba,
    mode: BlendMode,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    paint_stroke_with_dynamics(surf, chains, brush, color, mode, taper, sym, None, telemetry);
}

/// Paint brush stroke with optional `PaintDynamicsSpec` (`dynamics(...)`) and tiling/mandala/mirror symmetry.
#[allow(clippy::too_many_arguments)]
pub fn paint_stroke_with_dynamics(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    color: PremulRgba,
    mode: BlendMode,
    taper: (f32, f32),
    sym: SymmetryMode,
    dynamics: Option<&PaintDynamicsSpec>,
    telemetry: &mut PaintTelemetry,
) {
    let w_i = surf.width as i32;
    let h_i = surf.height as i32;
    if w_i <= 0 || h_i <= 0 {
        return;
    }
    let wrap_tiling = matches!(sym, SymmetryMode::Tiling);
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let mut rng = Rng64::new(brush.seed);
    let base_ang = brush.angle_deg.to_radians();
    let step = (2.0 * brush.radius * brush.spacing.max(0.01)).max(0.75);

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

            let r = (brush.radius
                * tf
                * dyn_eval.size_mult
                * (1.0 + brush.jitter * 0.25 * rng.signed()))
            .max(0.5);
            let hard = dyn_eval.hardness_override.unwrap_or(brush.hardness);
            let ang = base_ang + dyn_eval.angle_offset_rad;
            let (cos_a, sin_a) = (ang.cos(), ang.sin());
            let dab_color = dyn_eval.color_override.unwrap_or(color);
            let op_scale = tf * dyn_eval.opacity_mult;
            if op_scale <= 1e-4 {
                continue;
            }

            let nx = -tangent_rad.sin();
            let ny = tangent_rad.cos();
            let sc_off = dyn_eval.scatter_normal_mult * brush.radius;
            let cx = sx + nx * sc_off + brush.jitter * brush.radius * rng.signed();
            let cy = sy + ny * sc_off + brush.jitter * brush.radius * rng.signed();
            let ir = r.ceil() as i32 + 1;

            let (x0, x1, y0, y1) = if wrap_tiling {
                (
                    cx.floor() as i32 - ir,
                    cx.ceil() as i32 + ir,
                    cy.floor() as i32 - ir,
                    cy.ceil() as i32 + ir,
                )
            } else {
                (
                    (cx.floor() as i32 - ir).max(0),
                    (cx.ceil() as i32 + ir).min(w_i - 1),
                    (cy.floor() as i32 - ir).max(0),
                    (cy.ceil() as i32 + ir).min(h_i - 1),
                )
            };

            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
                let dst_y = if wrap_tiling { py.rem_euclid(h_i) } else { py };
                for px in x0..=x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let w = brush_mask(dx, dy, r, hard, brush.aspect, cos_a, sin_a);
                    if w > 1e-4 {
                        let dst_x = if wrap_tiling { px.rem_euclid(w_i) } else { px };
                        surf.blend_pixel(dst_x, dst_y, dab_color.scale_alpha(w * op_scale), mode);
                    }
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// Custom image / SVG / GIMP `.gbr` texture brush stamp specification (`brush_tex`).
#[derive(Debug, Clone)]
pub struct TextureBrushSpec {
    pub tip: std::sync::Arc<TileSurface>,
    pub radius: f32,
    pub spacing: f32,
    pub angle_deg: f32,
    pub follow_tangent: bool,
    pub alpha_mask: bool,
    pub jitter: f32,
    pub seed: u64,
}

/// Paint custom texture/stamp brush dabs along `chains` with optional tangent-angle tracking & alpha-tip tinting.
#[allow(clippy::too_many_arguments)]
pub fn paint_texture_stroke(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    tex: &TextureBrushSpec,
    tint_color: PremulRgba,
    mode: BlendMode,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    paint_texture_stroke_with_dynamics(
        surf, chains, tex, tint_color, mode, taper, sym, None, telemetry,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_texture_stroke_with_dynamics(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    tex: &TextureBrushSpec,
    tint_color: PremulRgba,
    mode: BlendMode,
    taper: (f32, f32),
    sym: SymmetryMode,
    dynamics: Option<&PaintDynamicsSpec>,
    telemetry: &mut PaintTelemetry,
) {
    let w_i = surf.width as i32;
    let h_i = surf.height as i32;
    if w_i <= 0 || h_i <= 0 {
        return;
    }
    let wrap_tiling = matches!(sym, SymmetryMode::Tiling);
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let mut rng = Rng64::new(tex.seed);
    let step = (tex.radius * 2.0 * tex.spacing.max(0.04)).max(1.0);
    let tip_w = tex.tip.width.max(1) as f32;
    let tip_h = tex.tip.height.max(1) as f32;
    let max_dim = tip_w.max(tip_h);
    let tip_cx = tip_w * 0.5;
    let tip_cy = tip_h * 0.5;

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
                    0.5,
                    [rng.next_f32(), rng.next_f32(), rng.next_f32(), rng.next_f32()],
                )
            });

            let target_diam = (tex.radius
                * 2.0
                * tf
                * dyn_eval.size_mult
                * (1.0 + tex.jitter * 0.2 * rng.signed()))
            .max(2.0);
            let scale = target_diam / max_dim;
            let op_scale = tf * dyn_eval.opacity_mult;
            if op_scale <= 1e-4 {
                continue;
            }
            let dab_tint = dyn_eval.color_override.unwrap_or(tint_color);

            let follow_ang = if tex.follow_tangent { tangent_rad } else { 0.0 };
            let rot = follow_ang
                + tex.angle_deg.to_radians()
                + dyn_eval.angle_offset_rad
                + tex.jitter * 0.6 * rng.signed();
            let cos_r = rot.cos();
            let sin_r = rot.sin();

            let nx = -tangent_rad.sin();
            let ny = tangent_rad.cos();
            let sc_off = dyn_eval.scatter_normal_mult * tex.radius;
            let cx = sx + nx * sc_off + tex.jitter * tex.radius * rng.signed();
            let cy = sy + ny * sc_off + tex.jitter * tex.radius * rng.signed();
            let bound_r = (target_diam * 0.72).ceil() as i32 + 1;

            let (x0, x1, y0, y1) = if wrap_tiling {
                (
                    cx.floor() as i32 - bound_r,
                    cx.ceil() as i32 + bound_r,
                    cy.floor() as i32 - bound_r,
                    cy.ceil() as i32 + bound_r,
                )
            } else {
                (
                    (cx.floor() as i32 - bound_r).max(0),
                    (cx.ceil() as i32 + bound_r).min(w_i - 1),
                    (cy.floor() as i32 - bound_r).max(0),
                    (cy.ceil() as i32 + bound_r).min(h_i - 1),
                )
            };

            let inv_scale = 1.0 / scale.max(1e-4);
            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
                let dst_y = if wrap_tiling { py.rem_euclid(h_i) } else { py };
                for px in x0..=x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let tx = (dx * cos_r + dy * sin_r) * inv_scale + tip_cx;
                    let ty = (-dx * sin_r + dy * cos_r) * inv_scale + tip_cy;
                    if tx < 0.0 || ty < 0.0 || tx > tip_w || ty > tip_h {
                        continue;
                    }
                    let sampled = tex.tip.sample_bilinear(tx, ty);
                    if sampled.0[3] <= 1e-4 {
                        continue;
                    }
                    let dab_px = if tex.alpha_mask || dyn_eval.color_override.is_some() {
                        dab_tint.scale_alpha(sampled.0[3] * op_scale)
                    } else {
                        sampled.scale_alpha(op_scale)
                    };
                    let dst_x = if wrap_tiling { px.rem_euclid(w_i) } else { px };
                    surf.blend_pixel(dst_x, dst_y, dab_px, mode);
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}
