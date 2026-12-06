//! 1:1 port of GIMP `app/paint/gimpbrushcore.c` & `gimppaintbrush.c`:
//! Parametric Gaussian/hardness brush stamping (`paint_stroke`) and custom RGBA/GBR texture brush (`paint_texture_stroke`).

use super::gimppaintcore_stroke::{
    brush_mask, expand_symmetry, resample_arc_length, taper_factor, BrushSpec, PaintTelemetry,
    Rng64, SymmetryMode,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};

/// Paint brush stroke along curves using GIMP's diameter-based spacing (`2 * r * spacing`) and generated brush LUT.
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
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let mut rng = Rng64::new(brush.seed);
    let ang = brush.angle_deg.to_radians();
    let (cos_a, sin_a) = (ang.cos(), ang.sin());
    let step = (2.0 * brush.radius * brush.spacing.max(0.01)).max(0.75);

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        for (sx, sy, u) in samples {
            let tf = taper_factor(u, taper);
            let r = (brush.radius * tf * (1.0 + brush.jitter * 0.25 * rng.signed())).max(0.5);
            let cx = sx + brush.jitter * brush.radius * rng.signed();
            let cy = sy + brush.jitter * brush.radius * rng.signed();
            let ir = r.ceil() as i32 + 1;
            let x0 = (cx.floor() as i32 - ir).max(0);
            let x1 = (cx.ceil() as i32 + ir).min(surf.width as i32 - 1);
            let y0 = (cy.floor() as i32 - ir).max(0);
            let y1 = (cy.ceil() as i32 + ir).min(surf.height as i32 - 1);
            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
                for px in x0..=x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let w = brush_mask(dx, dy, r, brush.hardness, brush.aspect, cos_a, sin_a);
                    if w > 1e-4 {
                        surf.blend_pixel(px, py, color.scale_alpha(w * tf), mode);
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
        for (idx, &(sx, sy, u)) in samples.iter().enumerate() {
            let tf = taper_factor(u, taper);
            let target_diam = (tex.radius * 2.0 * tf * (1.0 + tex.jitter * 0.2 * rng.signed())).max(2.0);
            let scale = target_diam / max_dim;

            let tangent_rad = if tex.follow_tangent && samples.len() >= 2 {
                let p_prev = if idx > 0 { samples[idx - 1] } else { samples[0] };
                let p_next = if idx + 1 < samples.len() { samples[idx + 1] } else { samples[idx] };
                (p_next.1 - p_prev.1).atan2(p_next.0 - p_prev.0)
            } else {
                0.0
            };
            let rot = tangent_rad + tex.angle_deg.to_radians() + tex.jitter * 0.6 * rng.signed();
            let cos_r = rot.cos();
            let sin_r = rot.sin();

            let cx = sx + tex.jitter * tex.radius * rng.signed();
            let cy = sy + tex.jitter * tex.radius * rng.signed();
            let bound_r = (target_diam * 0.72).ceil() as i32 + 1;
            let x0 = (cx.floor() as i32 - bound_r).max(0);
            let x1 = (cx.ceil() as i32 + bound_r).min(surf.width as i32 - 1);
            let y0 = (cy.floor() as i32 - bound_r).max(0);
            let y1 = (cy.ceil() as i32 + bound_r).min(surf.height as i32 - 1);

            let inv_scale = 1.0 / scale.max(1e-4);
            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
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
                    let dab_px = if tex.alpha_mask {
                        tint_color.scale_alpha(sampled.0[3] * tf)
                    } else {
                        sampled.scale_alpha(tf)
                    };
                    surf.blend_pixel(px, py, dab_px, mode);
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}
