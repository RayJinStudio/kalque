//! 1:1 port of GIMP `app/paint/gimpsmudge.c` & `gimp_gegl_smudge_with_paint_blend`:
//! Stateful pickup-buffer wet smudge brush (`accum = rate * accum + (1 - rate) * canvas`) in straight linear RGBA.

use super::gimppaintcore_stroke::{
    brush_mask, compute_sample_kinematics, expand_symmetry, resample_arc_length, taper_factor,
    BrushSpec, PaintTelemetry, Rng64, SymmetryMode,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdynamics::PaintDynamicsSpec;
use crate::app::operations::layer_modes::PremulRgba;

/// Exact `gimp_gegl_smudge_with_paint_blend` (`app/gegl/gimp-gegl-loops.cc`):
/// Alpha-weighted straight-linear blend with optional `no_erasing_src2`.
#[inline]
fn gimp_smudge_blend_straight(
    src1: [f32; 4],
    src1_rate: f32,
    src2: [f32; 4],
    src2_rate: f32,
    no_erasing_src2: bool,
) -> [f32; 4] {
    let orig_src2_a = src2[3];
    let a1 = src1_rate * src1[3];
    let a2 = src2_rate * orig_src2_a;
    let mut res_a = a1 + a2;
    if res_a <= 1e-7 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let inv_a = 1.0 / res_a;
    let r = (src1[0] * a1 + src2[0] * a2) * inv_a;
    let g = (src1[1] * a1 + src2[1] * a2) * inv_a;
    let b = (src1[2] * a1 + src2[2] * a2) * inv_a;
    if no_erasing_src2 {
        res_a = res_a.max(orig_src2_a);
    }
    [r, g, b, res_a.clamp(0.0, 1.0)]
}

/// GIMP-parity Wet/Dry Smudge (`app/paint/gimpsmudge.c` + `gimp_gegl_smudge_with_paint` + `gimp:replace`):
/// Operates in straight linear `RGBA float` with exact alpha-weighted blending and `no_erasing` support.
#[allow(clippy::too_many_arguments)]
pub fn paint_smudge(
    surf: &mut TileSurface,
    merged_ref: Option<&TileSurface>,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    rate: f32,
    flow: f32,
    brush_color: Option<PremulRgba>,
    no_erasing: bool,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    paint_smudge_with_dynamics(
        surf,
        merged_ref,
        chains,
        brush,
        rate,
        flow,
        brush_color,
        no_erasing,
        taper,
        sym,
        None,
        telemetry,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_smudge_with_dynamics(
    surf: &mut TileSurface,
    merged_ref: Option<&TileSurface>,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    rate: f32,
    flow: f32,
    brush_color: Option<PremulRgba>,
    no_erasing: bool,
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
    let rate_c = rate.clamp(0.0, 1.0);
    let flow_c = flow.clamp(0.0, 1.0);
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let base_ang = brush.angle_deg.to_radians();
    let ir = (brush.radius * 1.5).ceil().max(brush.radius.ceil()) as i32 + 1;
    let dim = (ir * 2 + 1) as usize;
    let step = (2.0 * brush.radius * brush.spacing.max(0.01)).max(0.75);
    let mut rng = Rng64::new(brush.seed);

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        if samples.is_empty() {
            continue;
        }
        let kin = compute_sample_kinematics(&samples, ch);

        let mut accum = vec![[0.0_f32; 4]; dim * dim];
        let (sx0, sy0, _) = samples[0];
        let src_pick = merged_ref.unwrap_or(surf);
        for ay in 0..dim {
            let fy = sy0 + (ay as i32 - ir) as f32;
            for ax in 0..dim {
                let fx = sx0 + (ax as i32 - ir) as f32;
                accum[ay * dim + ax] = src_pick.sample_bilinear(fx, fy).to_straight_linear();
            }
        }

        for (s_idx, &(sx, sy, u)) in samples.iter().enumerate().skip(1) {
            let tf = taper_factor(u, taper);
            let (dist_px, vel, tangent_rad) = kin[s_idx];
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

            let r = (brush.radius * tf * dyn_eval.size_mult).max(0.5);
            let hard = dyn_eval.hardness_override.unwrap_or(brush.hardness);
            let ang = base_ang + dyn_eval.angle_offset_rad;
            let (cos_a, sin_a) = (ang.cos(), ang.sin());
            let active_bc = dyn_eval.color_override.or(brush_color).map(PremulRgba::to_straight_linear);
            let brush_a = active_bc.map_or(0.0, |c| flow_c * c[3]);
            let op_scale = (tf * dyn_eval.opacity_mult).clamp(0.0, 1.0);

            for ay in 0..dim {
                let off_y = (ay as i32 - ir) as f32;
                let raw_py = (sy + off_y).round() as i32;
                let py = if wrap_tiling {
                    raw_py.rem_euclid(h_i)
                } else if raw_py < 0 || raw_py >= h_i {
                    continue;
                } else {
                    raw_py
                };

                for ax in 0..dim {
                    let off_x = (ax as i32 - ir) as f32;
                    let raw_px = (sx + off_x).round() as i32;
                    let px = if wrap_tiling {
                        raw_px.rem_euclid(w_i)
                    } else if raw_px < 0 || raw_px >= w_i {
                        continue;
                    } else {
                        raw_px
                    };

                    let idx = ay * dim + ax;
                    let under_premul = surf.get(px, py);
                    let canvas_px = if let Some(mref) = merged_ref {
                        mref.get(px, py).to_straight_linear()
                    } else {
                        under_premul.to_straight_linear()
                    };

                    let next_acc = gimp_smudge_blend_straight(
                        accum[idx],
                        rate_c,
                        canvas_px,
                        1.0 - rate_c,
                        no_erasing,
                    );
                    accum[idx] = next_acc;

                    let mask_w = brush_mask(off_x, off_y, r, hard, brush.aspect, cos_a, sin_a);
                    if mask_w <= 1e-4 {
                        continue;
                    }

                    let paint_straight = match (active_bc, brush_a > 1e-6) {
                        (Some(bc), true) => {
                            gimp_smudge_blend_straight(bc, flow_c, next_acc, 1.0 - flow_c, no_erasing)
                        }
                        _ => next_acc,
                    };
                    let paint_premul = PremulRgba::from_straight_linear(
                        paint_straight[0],
                        paint_straight[1],
                        paint_straight[2],
                        paint_straight[3],
                    );

                    let prev_alpha = under_premul.0[3];
                    let out = under_premul.lerp(paint_premul, (mask_w * op_scale).clamp(0.0, 1.0));
                    if prev_alpha > 0.95 && out.0[3] < 0.5 {
                        telemetry.tear_pixels += 1;
                    }
                    surf.set(px, py, out);
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}
