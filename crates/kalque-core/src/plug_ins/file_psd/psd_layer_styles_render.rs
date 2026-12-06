//! Non-destructive Photoshop Layer Style Compositor (`composite_styled_layer_onto` & `render_styled_standalone`):
//! Evaluates exact Photoshop stacking order (`DropShadow` -> `OuterGlow` -> `Base * fill_opacity` -> Overlays
//! (`Pattern` -> `Gradient` -> `Color`) -> `Satin` -> `InnerGlow` -> `InnerShadow` -> `Bevel & Emboss` -> `Stroke`).

use super::psd_layer_res_lrfx::{
    ps_light_offset, BevelKind, BevelStyle, GradientOverlayStyle, LayerStyles, StrokePosition,
    StyleFill, StyleGradKind,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimppattern::sample_pattern_at;
use crate::app::operations::gimpoperationdistance::{
    blur_scalar_buffer, compute_signed_distances, edt_2d_sqrt, EDT_INF,
};
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};

pub fn render_gradient_fill_surface(width: u32, height: u32, g: &GradientOverlayStyle) -> TileSurface {
    let w = width.max(1) as i32;
    let h = height.max(1) as i32;
    let mut surf = TileSurface::new(width.max(1), height.max(1));
    let bounds = [0.0_f32, 0.0, w as f32, h as f32];
    for y in 0..h {
        for x in 0..w {
            let px = sample_gradient_at(
                x as f32 + 0.5,
                y as f32 + 0.5,
                bounds,
                &g.stops,
                g.kind,
                g.angle_deg,
                g.scale_pct,
                g.reverse,
                g.offset_pct,
            );
            surf.set(x, y, px);
        }
    }
    surf
}


fn eval_color_stops(stops: &[(f32, PremulRgba)], t: f32) -> PremulRgba {
    if stops.is_empty() {
        return PremulRgba::TRANSPARENT;
    }
    let tc = t.clamp(0.0, 1.0);
    if tc <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if tc >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if tc >= t0 && tc <= t1 {
            let span = (t1 - t0).max(1e-6);
            let u = (tc - t0) / span;
            let [r0, g0, b0, a0] = c0.to_perceptual_srgba();
            let [r1, g1, b1, a1] = c1.to_perceptual_srgba();
            return PremulRgba::from_perceptual_srgba(
                r0 + (r1 - r0) * u,
                g0 + (g1 - g0) * u,
                b0 + (b1 - b0) * u,
                a0 + (a1 - a0) * u,
            );
        }
    }
    last.1
}

#[allow(clippy::too_many_arguments)]
fn sample_gradient_at(
    px: f32,
    py: f32,
    bounds: [f32; 4], // [bx, by, bw, bh]
    stops: &[(f32, PremulRgba)],
    kind: StyleGradKind,
    angle_deg: f32,
    scale_pct: f32,
    reverse: bool,
    offset_pct: (f32, f32),
) -> PremulRgba {
    let bw = bounds[2].max(1.0);
    let bh = bounds[3].max(1.0);
    let cx = bounds[0] + bw * (0.5 + offset_pct.0 / 100.0);
    let cy = bounds[1] + bh * (0.5 + offset_pct.1 / 100.0);
    let scale = (scale_pct / 100.0).max(0.05);

    // Photoshop Gradient Angle: `90°` = bottom-to-top (`0.0` at bottom, `1.0` at top), `0°` = left-to-right
    let rad = angle_deg.to_radians();
    let dir_x = rad.cos();
    let dir_y = -rad.sin();
    let dx = px - cx;
    let dy = py - cy;

    let mut t = match kind {
        StyleGradKind::Linear => {
            let half_span = 0.5 * (bw * dir_x.abs() + bh * dir_y.abs()).max(1.0) * scale;
            ((dx * dir_x + dy * dir_y) / (2.0 * half_span)) + 0.5
        }
        StyleGradKind::Reflected => {
            let half_span = 0.5 * (bw * dir_x.abs() + bh * dir_y.abs()).max(1.0) * scale;
            ((dx * dir_x + dy * dir_y).abs() / half_span).clamp(0.0, 1.0)
        }
        StyleGradKind::Radial => {
            let r_max = 0.5 * (bw.hypot(bh) * std::f32::consts::FRAC_1_SQRT_2).max(1.0) * scale;
            (dx.hypot(dy) / r_max).clamp(0.0, 1.0)
        }
        StyleGradKind::Angle => {
            let a = (-dy).atan2(dx) - rad;
            a.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
        }
        StyleGradKind::Diamond => {
            let rx = dx * dir_x + dy * dir_y;
            let ry = -dx * dir_y + dy * dir_x;
            let half_span = 0.5 * bw.min(bh).max(1.0) * scale;
            ((rx.abs() + ry.abs()) / half_span).clamp(0.0, 1.0)
        }
    };
    t = t.clamp(0.0, 1.0);
    if reverse {
        t = 1.0 - t;
    }
    eval_color_stops(stops, t)
}

fn sample_style_fill(
    fill: &StyleFill,
    px: f32,
    py: f32,
    doc_ox: i32,
    doc_oy: i32,
    bounds: [f32; 4],
    glow_t: f32,
) -> PremulRgba {
    match fill {
        StyleFill::Solid(c) => *c,
        StyleFill::Gradient {
            stops,
            kind,
            angle_deg,
            scale_pct,
            reverse,
            offset_pct,
        } => {
            if glow_t >= 0.0 {
                // For Glows, gradient maps along `glow_t` (`0.0` at edge/outer -> `1.0` at core)
                let t = if *reverse { 1.0 - glow_t } else { glow_t };
                eval_color_stops(stops, t)
            } else {
                sample_gradient_at(px, py, bounds, stops, *kind, *angle_deg, *scale_pct, *reverse, *offset_pct)
            }
        }
        StyleFill::Pattern(spec) => {
            let doc_x = (doc_ox as f32) + px - 0.5;
            let doc_y = (doc_oy as f32) + py - 0.5;
            let (ax, ay) = if spec.align_with_layer {
                ((doc_ox as f32) + bounds[0] + spec.phase.0, (doc_oy as f32) + bounds[1] + spec.phase.1)
            } else {
                (spec.phase.0, spec.phase.1)
            };
            sample_pattern_at(spec, doc_x, doc_y, ax, ay)
        }
    }
}

/// Composite a `Layer` (with `fill_opacity` + `LayerStyles`) onto `dst` at `(base_x, base_y)` in Photoshop's exact stacking order!
#[allow(clippy::too_many_arguments)]
pub fn composite_styled_layer_onto(
    dst: &mut TileSurface,
    base_surf: &TileSurface,
    clipped_interior_override: Option<&TileSurface>,
    base_x: i32,
    base_y: i32,
    fill_opacity: f32,
    layer_opacity: f32,
    layer_blend: BlendMode,
    styles: &LayerStyles,
    global_light_angle: f32,
    global_light_altitude: f32,
) {
    let master_op = layer_opacity.clamp(0.0, 1.0);
    if master_op <= 1e-6 {
        return;
    }

    let Some([cbx, cby, cbw, cbh]) = base_surf.content_bbox(0.002) else {
        return;
    };

    let [pad_l, pad_t, pad_r, pad_b] = styles.outer_bounds_margin(global_light_angle);
    let wx0 = cbx - pad_l - 2;
    let wy0 = cby - pad_t - 2;
    let ww = (cbw + pad_l + pad_r + 4).max(1) as usize;
    let wh = (cbh + pad_t + pad_b + 4).max(1) as usize;
    let sil_bounds = [
        (cbx - wx0) as f32,
        (cby - wy0) as f32,
        cbw.max(1) as f32,
        cbh.max(1) as f32,
    ];

    // 1. Extract base silhouette alpha `base_alpha` inside working window `(wx0, wy0, ww, wh)`
    let mut base_alpha = vec![0.0_f32; ww * wh];
    for wy in 0..wh {
        let sy = wy0 + wy as i32;
        for wx in 0..ww {
            let sx = wx0 + wx as i32;
            base_alpha[wy * ww + wx] = base_surf.get(sx, sy).0[3].clamp(0.0, 1.0);
        }
    }

    let need_edt = styles.enabled
        && (styles.drop_shadows.iter().any(|s| s.enabled && s.spread > 0.005)
            || styles.inner_shadows.iter().any(|s| s.enabled && s.spread > 0.005)
            || styles.outer_glow.as_ref().is_some_and(|g| g.enabled)
            || styles.inner_glow.as_ref().is_some_and(|g| g.enabled)
            || styles.bevel_emboss.as_ref().is_some_and(|b| b.enabled)
            || styles.strokes.iter().any(|s| s.enabled && s.size > 0.0));

    let (d_out, d_in) = if need_edt {
        compute_signed_distances(&base_alpha, ww, wh)
    } else {
        (Vec::new(), Vec::new())
    };

    // Helper closure to blend a working-window pixel `(wx, wy)` directly onto `dst`
    let dst_ox = base_x + wx0;
    let dst_oy = base_y + wy0;

    // ------------------------------------------------------------------------
    // Stage A: Underlay Effects (Drop Shadows -> Outer Glow -> Outer Bevel)
    // ------------------------------------------------------------------------
    if styles.enabled {
        // A1. Drop Shadows (back-to-front: reverse of Photoshop CC list so index `0` is top-most!)
        for ds in styles.drop_shadows.iter().rev() {
            if !ds.enabled || ds.opacity <= 1e-4 {
                continue;
            }
            let ang = if ds.use_global_light { global_light_angle } else { ds.angle_deg };
            let (dx, dy) = ps_light_offset(ang, ds.distance);
            let spread_px = ds.spread * ds.size;
            let blur_px = ds.size * (1.0 - ds.spread * 0.85);

            let expanded: Vec<f32> = if spread_px > 0.1 && !d_out.is_empty() {
                (0..ww * wh)
                    .map(|i| {
                        if base_alpha[i] >= 0.999 {
                            1.0
                        } else {
                            (1.0 - (d_out[i] - spread_px)).clamp(0.0, 1.0).max(base_alpha[i])
                        }
                    })
                    .collect()
            } else {
                base_alpha.clone()
            };
            let blurred = blur_scalar_buffer(&expanded, ww, wh, blur_px);

            let isx = dx.round() as isize;
            let isy = dy.round() as isize;
            let eff_op = (ds.opacity * master_op).clamp(0.0, 1.0);
            let [cr, cg, cb, ca] = ds.color.to_straight_linear();

            for wy in 0..wh {
                let gy = dst_oy + wy as i32;
                if gy < 0 || gy >= dst.height as i32 {
                    continue;
                }
                let src_y = wy as isize - isy;
                if src_y < 0 || src_y >= wh as isize {
                    continue;
                }
                for wx in 0..ww {
                    let gx = dst_ox + wx as i32;
                    if gx < 0 || gx >= dst.width as i32 {
                        continue;
                    }
                    let src_x = wx as isize - isx;
                    if src_x < 0 || src_x >= ww as isize {
                        continue;
                    }
                    let mut sa = blurred[(src_y as usize) * ww + (src_x as usize)];
                    if ds.layer_knock_out {
                        sa *= 1.0 - base_alpha[wy * ww + wx];
                    }
                    let final_a = (sa * eff_op * ca).clamp(0.0, 1.0);
                    if final_a > 1e-5 {
                        let px = PremulRgba::from_straight_linear(cr, cg, cb, final_a);
                        dst.blend_pixel(gx, gy, px, ds.blend_mode);
                    }
                }
            }
        }

        // A2. Outer Glow
        if let Some(ref og) = styles.outer_glow {
            if og.enabled && og.opacity > 1e-4 && !d_out.is_empty() {
                let spread_px = og.spread * og.size;
                let blur_px = og.size * (1.0 - og.spread * 0.75);
                let expanded: Vec<f32> = (0..ww * wh)
                    .map(|i| (1.0 - (d_out[i] - spread_px)).clamp(0.0, 1.0).max(base_alpha[i]))
                    .collect();
                let blurred = blur_scalar_buffer(&expanded, ww, wh, blur_px.max(0.8));
                let inv_range = 1.0 / og.range.max(0.05);
                let eff_op = (og.opacity * master_op).clamp(0.0, 1.0);

                for wy in 0..wh {
                    let gy = dst_oy + wy as i32;
                    if gy < 0 || gy >= dst.height as i32 {
                        continue;
                    }
                    for wx in 0..ww {
                        let gx = dst_ox + wx as i32;
                        if gx < 0 || gx >= dst.width as i32 {
                            continue;
                        }
                        let idx = wy * ww + wx;
                        let knock = 1.0 - base_alpha[idx];
                        if knock <= 1e-5 {
                            continue;
                        }
                        let ramp = (blurred[idx] * inv_range).clamp(0.0, 1.0);
                        if ramp <= 1e-5 {
                            continue;
                        }
                        let col = sample_style_fill(&og.fill, wx as f32 + 0.5, wy as f32 + 0.5, dst_ox, dst_oy, sil_bounds, ramp);
                        let [cr, cg, cb, ca] = col.to_straight_linear();
                        let final_a = (ramp * knock * eff_op * ca).clamp(0.0, 1.0);
                        if final_a > 1e-5 {
                            dst.blend_pixel(
                                gx,
                                gy,
                                PremulRgba::from_straight_linear(cr, cg, cb, final_a),
                                og.blend_mode,
                            );
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Precompute Bevel & Emboss lighting map if enabled
    // ------------------------------------------------------------------------
    let bevel_maps = if styles.enabled {
        styles.bevel_emboss.as_ref().filter(|b| b.enabled && !d_in.is_empty()).map(|bv| {
            compute_bevel_shading(bv, &base_alpha, &d_out, &d_in, ww, wh, global_light_angle, global_light_altitude)
        })
    } else {
        None
    };

    // A3. Outer portion of Bevel (`OuterBevel`, `Emboss`, `PillowEmboss`)
    if let (Some(ref bv), Some((ref hi_map, ref sh_map))) = (&styles.bevel_emboss, &bevel_maps) {
        if matches!(bv.kind, BevelKind::OuterBevel | BevelKind::Emboss | BevelKind::PillowEmboss) {
            let [hr, hg, hb, ha] = bv.highlight_color.to_straight_linear();
            let [sr, sg, sb, sa] = bv.shadow_color.to_straight_linear();
            for wy in 0..wh {
                let gy = dst_oy + wy as i32;
                if gy < 0 || gy >= dst.height as i32 {
                    continue;
                }
                for wx in 0..ww {
                    let gx = dst_ox + wx as i32;
                    if gx < 0 || gx >= dst.width as i32 {
                        continue;
                    }
                    let idx = wy * ww + wx;
                    let knock = 1.0 - base_alpha[idx];
                    if knock <= 1e-5 {
                        continue;
                    }
                    let h_amt = hi_map[idx] * knock * bv.highlight_opacity * master_op * ha;
                    if h_amt > 1e-5 {
                        dst.blend_pixel(gx, gy, PremulRgba::from_straight_linear(hr, hg, hb, h_amt), bv.highlight_mode);
                    }
                    let s_amt = sh_map[idx] * knock * bv.shadow_opacity * master_op * sa;
                    if s_amt > 1e-5 {
                        dst.blend_pixel(gx, gy, PremulRgba::from_straight_linear(sr, sg, sb, s_amt), bv.shadow_mode);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Stage B: Base Layer Fill (`fill_opacity`) + Interior Effects (clipped to `base_alpha`)
    // ------------------------------------------------------------------------
    let fill_op = fill_opacity.clamp(0.0, 1.0);
    let src_fill_surf = clipped_interior_override.unwrap_or(base_surf);
    let mut interior = vec![PremulRgba::TRANSPARENT; ww * wh];
    for wy in 0..wh {
        let sy = wy0 + wy as i32;
        for wx in 0..ww {
            let sx = wx0 + wx as i32;
            interior[wy * ww + wx] = src_fill_surf.get(sx, sy).scale_alpha(fill_op);
        }
    }

    if styles.enabled {
        // B0. Pattern Overlays (back-to-front: beneath Gradient & Color Overlays per Photoshop stacking order!)
        for po in styles.pattern_overlays.iter().rev() {
            if !po.enabled || po.opacity <= 1e-4 || po.spec.bitmap.is_none() {
                continue;
            }
            let op = po.opacity.clamp(0.0, 1.0);
            let (ax, ay) = if po.spec.align_with_layer {
                (
                    (dst_ox as f32) + sil_bounds[0] + po.spec.phase.0,
                    (dst_oy as f32) + sil_bounds[1] + po.spec.phase.1,
                )
            } else {
                (po.spec.phase.0, po.spec.phase.1)
            };
            for wy in 0..wh {
                let doc_y = (dst_oy + wy as i32) as f32;
                for wx in 0..ww {
                    let idx = wy * ww + wx;
                    let ba = base_alpha[idx];
                    if ba <= 1e-5 {
                        continue;
                    }
                    let doc_x = (dst_ox + wx as i32) as f32;
                    let pcol = sample_pattern_at(&po.spec, doc_x, doc_y, ax, ay).scale_alpha(op * ba);
                    interior[idx] = blend_clipped_to_alpha(interior[idx], pcol, po.blend_mode, ba);
                }
            }
        }

        // B1. Gradient Overlays (back-to-front)
        for go in styles.gradient_overlays.iter().rev() {
            if !go.enabled || go.opacity <= 1e-4 {
                continue;
            }
            let op = go.opacity.clamp(0.0, 1.0);
            for wy in 0..wh {
                for wx in 0..ww {
                    let idx = wy * ww + wx;
                    let ba = base_alpha[idx];
                    if ba <= 1e-5 {
                        continue;
                    }
                    let gcol = sample_gradient_at(
                        wx as f32 + 0.5,
                        wy as f32 + 0.5,
                        sil_bounds,
                        &go.stops,
                        go.kind,
                        go.angle_deg,
                        go.scale_pct,
                        go.reverse,
                        go.offset_pct,
                    )
                    .scale_alpha(op * ba);
                    interior[idx] = blend_clipped_to_alpha(interior[idx], gcol, go.blend_mode, ba);
                }
            }
        }

        // B2. Color Overlays (back-to-front)
        for co in styles.color_overlays.iter().rev() {
            if !co.enabled || co.opacity <= 1e-4 {
                continue;
            }
            let op = co.opacity.clamp(0.0, 1.0);
            for idx in 0..ww * wh {
                let ba = base_alpha[idx];
                if ba <= 1e-5 {
                    continue;
                }
                let ccol = co.color.scale_alpha(op * ba);
                interior[idx] = blend_clipped_to_alpha(interior[idx], ccol, co.blend_mode, ba);
            }
        }

        // B3. Satin (`ChFX`: dual opposite-offset difference + blur)
        if let Some(ref sa) = styles.satin {
            if sa.enabled && sa.opacity > 1e-4 {
                let blurred_sil = blur_scalar_buffer(&base_alpha, ww, wh, sa.size.max(0.5));
                let (dx, dy) = ps_light_offset(sa.angle_deg, sa.distance);
                let ox = dx.round() as isize;
                let oy = dy.round() as isize;
                let op = sa.opacity.clamp(0.0, 1.0);
                for wy in 0..wh {
                    for wx in 0..ww {
                        let idx = wy * ww + wx;
                        let ba = base_alpha[idx];
                        if ba <= 1e-5 {
                            continue;
                        }
                        let a1 = sample_clamped(&blurred_sil, ww, wh, wx as isize + ox, wy as isize + oy);
                        let a2 = sample_clamped(&blurred_sil, ww, wh, wx as isize - ox, wy as isize - oy);
                        let mut diff = (a1 - a2).abs();
                        if sa.invert {
                            diff = 1.0 - diff;
                        }
                        let scol = sa.color.scale_alpha(diff * op * ba);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], scol, sa.blend_mode, ba);
                    }
                }
            }
        }

        // B4. Inner Glow (`SrcE` edge vs `SrcC` center)
        if let Some(ref ig) = styles.inner_glow {
            if ig.enabled && ig.opacity > 1e-4 && !d_in.is_empty() {
                let choke_px = ig.spread * ig.size;
                let blur_px = ig.size * (1.0 - ig.spread * 0.75);
                let edge_seed: Vec<f32> = (0..ww * wh)
                    .map(|i| {
                        if base_alpha[i] <= 0.001 {
                            1.0
                        } else {
                            (1.0 - (d_in[i] - choke_px)).clamp(0.0, 1.0)
                        }
                    })
                    .collect();
                let blurred = blur_scalar_buffer(&edge_seed, ww, wh, blur_px.max(0.6));
                let inv_range = 1.0 / ig.range.max(0.05);
                let op = ig.opacity.clamp(0.0, 1.0);

                for wy in 0..wh {
                    for wx in 0..ww {
                        let idx = wy * ww + wx;
                        let ba = base_alpha[idx];
                        if ba <= 1e-5 {
                            continue;
                        }
                        let mut ramp = (blurred[idx] * inv_range).clamp(0.0, 1.0);
                        if ig.source_center {
                            ramp = 1.0 - ramp;
                        }
                        if ramp <= 1e-5 {
                            continue;
                        }
                        let col = sample_style_fill(&ig.fill, wx as f32 + 0.5, wy as f32 + 0.5, dst_ox, dst_oy, sil_bounds, ramp)
                            .scale_alpha(ramp * op * ba);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], col, ig.blend_mode, ba);
                    }
                }
            }
        }

        // B5. Inner Shadows (back-to-front)
        for is in styles.inner_shadows.iter().rev() {
            if !is.enabled || is.opacity <= 1e-4 {
                continue;
            }
            let ang = if is.use_global_light { global_light_angle } else { is.angle_deg };
            let (dx, dy) = ps_light_offset(ang, is.distance);
            let isx = dx.round() as isize;
            let isy = dy.round() as isize;
            let choke_px = is.spread * is.size;
            let blur_px = is.size * (1.0 - is.spread * 0.85);

            // Shifted exterior mask `(1.0 - base_alpha)` moved by `(dx, dy)`
            let mut inv_shifted = vec![1.0_f32; ww * wh];
            for wy in 0..wh {
                let sy = wy as isize - isy;
                for wx in 0..ww {
                    let sx = wx as isize - isx;
                    if sx >= 0 && sx < ww as isize && sy >= 0 && sy < wh as isize {
                        inv_shifted[wy * ww + wx] = 1.0 - base_alpha[(sy as usize) * ww + (sx as usize)];
                    }
                }
            }
            if choke_px > 0.2 {
                let mut seed = vec![EDT_INF; ww * wh];
                for i in 0..ww * wh {
                    if inv_shifted[i] >= 0.5 {
                        let sub = (1.0 - inv_shifted[i]).max(0.0);
                        seed[i] = sub * sub;
                    }
                }
                let d_choke = edt_2d_sqrt(&seed, ww, wh);
                for i in 0..ww * wh {
                    inv_shifted[i] = (1.0_f32 - (d_choke[i] - choke_px)).clamp(0.0, 1.0).max(inv_shifted[i]);
                }
            }
            let blurred = blur_scalar_buffer(&inv_shifted, ww, wh, blur_px);
            let op = is.opacity.clamp(0.0, 1.0);

            for idx in 0..ww * wh {
                let ba = base_alpha[idx];
                if ba <= 1e-5 {
                    continue;
                }
                let sa = (blurred[idx] * op * ba).clamp(0.0, 1.0);
                if sa > 1e-5 {
                    let scol = is.color.scale_alpha(sa);
                    interior[idx] = blend_clipped_to_alpha(interior[idx], scol, is.blend_mode, ba);
                }
            }
        }

        // B6. Inner Bevel / Emboss / Pillow Emboss interior shading
        if let (Some(ref bv), Some((ref hi_map, ref sh_map))) = (&styles.bevel_emboss, &bevel_maps) {
            if matches!(bv.kind, BevelKind::InnerBevel | BevelKind::Emboss | BevelKind::PillowEmboss) {
                for idx in 0..ww * wh {
                    let ba = base_alpha[idx];
                    if ba <= 1e-5 {
                        continue;
                    }
                    let h_amt = (hi_map[idx] * bv.highlight_opacity * ba).clamp(0.0, 1.0);
                    if h_amt > 1e-5 {
                        let hcol = bv.highlight_color.scale_alpha(h_amt);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], hcol, bv.highlight_mode, ba);
                    }
                    let s_amt = (sh_map[idx] * bv.shadow_opacity * ba).clamp(0.0, 1.0);
                    if s_amt > 1e-5 {
                        let scol = bv.shadow_color.scale_alpha(s_amt);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], scol, bv.shadow_mode, ba);
                    }
                }
            }
        }
    }

    // Composite styled interior onto `dst` with `layer_blend` & `master_op`
    for wy in 0..wh {
        let gy = dst_oy + wy as i32;
        if gy < 0 || gy >= dst.height as i32 {
            continue;
        }
        for wx in 0..ww {
            let gx = dst_ox + wx as i32;
            if gx < 0 || gx >= dst.width as i32 {
                continue;
            }
            let px = interior[wy * ww + wx].scale_alpha(master_op);
            if px.0[3] > 1e-6 {
                dst.blend_pixel(gx, gy, px, layer_blend);
            }
        }
    }

    // ------------------------------------------------------------------------
    // Stage C: Strokes (`FrFX` / `frameFXMulti`: Outside, Inside, Center)
    // ------------------------------------------------------------------------
    if styles.enabled && !d_out.is_empty() {
        for st in styles.strokes.iter().rev() {
            if !st.enabled || st.opacity <= 1e-4 || st.size <= 0.0 {
                continue;
            }
            let eff_op = (st.opacity * master_op).clamp(0.0, 1.0);
            for wy in 0..wh {
                let gy = dst_oy + wy as i32;
                if gy < 0 || gy >= dst.height as i32 {
                    continue;
                }
                for wx in 0..ww {
                    let gx = dst_ox + wx as i32;
                    if gx < 0 || gx >= dst.width as i32 {
                        continue;
                    }
                    let idx = wy * ww + wx;
                    let ba = base_alpha[idx];
                    let cov = match st.position {
                        StrokePosition::Outside => {
                            let outer = (st.size + 0.5 - d_out[idx]).clamp(0.0, 1.0);
                            outer * (1.0 - ba)
                        }
                        StrokePosition::Inside => {
                            let inner = (st.size + 0.5 - d_in[idx]).clamp(0.0, 1.0);
                            inner * ba
                        }
                        StrokePosition::Center => {
                            let half = st.size * 0.5;
                            let sd = if ba >= 0.5 { d_in[idx] } else { d_out[idx] };
                            (half + 0.5 - sd).clamp(0.0, 1.0)
                        }
                    };
                    if cov <= 1e-5 {
                        continue;
                    }
                    let col = sample_style_fill(&st.fill, wx as f32 + 0.5, wy as f32 + 0.5, dst_ox, dst_oy, sil_bounds, -1.0);
                    let [cr, cg, cb, ca] = col.to_straight_linear();
                    let final_a = (cov * eff_op * ca).clamp(0.0, 1.0);
                    if final_a > 1e-5 {
                        dst.blend_pixel(
                            gx,
                            gy,
                            PremulRgba::from_straight_linear(cr, cg, cb, final_a),
                            st.blend_mode,
                        );
                    }
                }
            }
        }
    }
}

/// Bake a `Layer`'s `fill_opacity` + `LayerStyles` into a standalone `(TileSurface, dx, dy)` buffer.
pub fn render_styled_standalone(
    base_surf: &TileSurface,
    fill_opacity: f32,
    styles: &LayerStyles,
    global_light_angle: f32,
    global_light_altitude: f32,
) -> (TileSurface, i32, i32) {
    let [pad_l, pad_t, pad_r, pad_b] = styles.outer_bounds_margin(global_light_angle);
    let nw = (base_surf.width as i32 + pad_l + pad_r).max(1) as u32;
    let nh = (base_surf.height as i32 + pad_t + pad_b).max(1) as u32;
    let mut out = TileSurface::new(nw, nh);
    composite_styled_layer_onto(
        &mut out,
        base_surf,
        None,
        pad_l,
        pad_t,
        fill_opacity,
        1.0,
        BlendMode::Normal,
        styles,
        global_light_angle,
        global_light_altitude,
    );
    (out, -pad_l, -pad_t)
}

#[inline]
fn sample_clamped(buf: &[f32], w: usize, h: usize, x: isize, y: isize) -> f32 {
    if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
        0.0
    } else {
        buf[(y as usize) * w + (x as usize)]
    }
}

/// Blend `fx` onto `dst_px` inside a layer's interior (`base_alpha` ceiling).
/// Note that when `fill_opacity < 1.0`, `dst_px` may have lower alpha than `base_alpha`, so Porter-Duff Over/Blend
/// preserves `fx` opacity even on `fill_opacity = 0` glassmorphism layers!
#[inline]
fn blend_clipped_to_alpha(dst_px: PremulRgba, fx_px: PremulRgba, mode: BlendMode, base_alpha: f32) -> PremulRgba {
    if fx_px.0[3] <= 1e-6 {
        return dst_px;
    }
    let blended = if dst_px.0[3] <= 1e-5 {
        fx_px
    } else {
        mode.composite(fx_px, dst_px)
    };
    let [r, g, b, a] = blended.to_straight_linear();
    PremulRgba::from_straight_linear(r, g, b, a.min(base_alpha))
}

#[allow(clippy::too_many_arguments)]
fn compute_bevel_shading(
    bv: &BevelStyle,
    base_alpha: &[f32],
    d_out: &[f32],
    d_in: &[f32],
    w: usize,
    h: usize,
    global_light_angle: f32,
    global_light_altitude: f32,
) -> (Vec<f32>, Vec<f32>) {
    let sz = bv.size.max(1.0);
    let sign = if bv.direction_up { 1.0_f32 } else { -1.0_f32 };
    let depth_scale = (bv.depth_pct / 100.0).clamp(0.1, 10.0) * sz * 0.65 * sign;

    // Build smooth signed elevation map `elev` in `[-1, +1] * depth_scale`
    let mut elev = vec![0.0_f32; w * h];
    for i in 0..w * h {
        let h_norm = match bv.kind {
            BevelKind::InnerBevel => {
                if base_alpha[i] <= 0.01 {
                    0.0
                } else {
                    (d_in[i] / sz).clamp(0.0, 1.0)
                }
            }
            BevelKind::OuterBevel => {
                if base_alpha[i] >= 0.99 {
                    1.0
                } else {
                    1.0 - (d_out[i] / sz).clamp(0.0, 1.0)
                }
            }
            BevelKind::Emboss => {
                let half = (sz * 0.5).max(0.5);
                if base_alpha[i] >= 0.5 {
                    0.5 + 0.5 * (d_in[i] / half).clamp(0.0, 1.0)
                } else {
                    0.5 - 0.5 * (d_out[i] / half).clamp(0.0, 1.0)
                }
            }
            BevelKind::PillowEmboss => {
                let half = (sz * 0.5).max(0.5);
                if base_alpha[i] >= 0.5 {
                    let u = (d_in[i] / half).clamp(0.0, 1.0);
                    (u * std::f32::consts::PI).sin() * 0.5
                } else {
                    let u = (d_out[i] / half).clamp(0.0, 1.0);
                    -(u * std::f32::consts::PI).sin() * 0.5
                }
            }
        };
        elev[i] = h_norm * depth_scale;
    }

    // Smooth chisel ramp + `soften` radius
    let smooth_r = (bv.soften + (sz * 0.25).min(2.5)).max(0.6);
    let elev_smooth = blur_scalar_buffer(&elev, w, h, smooth_r);

    let ang = if bv.use_global_light { global_light_angle } else { bv.angle_deg };
    let alt = if bv.use_global_light && (bv.altitude_deg - 30.0).abs() < 1e-3 {
        global_light_altitude
    } else {
        bv.altitude_deg
    };
    let rad_a = ang.to_radians();
    let rad_alt = alt.clamp(5.0, 89.0).to_radians();
    // Unit 3D vector pointing toward light (`+X` right, `-Y` up in screen coordinates, `+Z` out of canvas)
    let lx = rad_a.cos() * rad_alt.cos();
    let ly = -rad_a.sin() * rad_alt.cos();
    let lz = rad_alt.sin();
    let ambient = lz;

    let mut hi_map = vec![0.0_f32; w * h];
    let mut sh_map = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            // Active bevel band check
            let in_band = match bv.kind {
                BevelKind::InnerBevel => base_alpha[idx] > 0.005 && d_in[idx] <= sz + bv.soften + 3.0,
                BevelKind::OuterBevel => d_out[idx] <= sz + bv.soften + 3.0,
                BevelKind::Emboss | BevelKind::PillowEmboss => {
                    d_in[idx] <= sz + bv.soften + 3.0 && d_out[idx] <= sz + bv.soften + 3.0
                }
            };
            if !in_band {
                continue;
            }
            let xm = sample_clamped(&elev_smooth, w, h, x as isize - 1, y as isize);
            let xp = sample_clamped(&elev_smooth, w, h, x as isize + 1, y as isize);
            let ym = sample_clamped(&elev_smooth, w, h, x as isize, y as isize - 1);
            let yp = sample_clamped(&elev_smooth, w, h, x as isize, y as isize + 1);
            let dz_dx = (xp - xm) * 0.5;
            let dz_dy = (yp - ym) * 0.5;
            let nx = -dz_dx;
            let ny = -dz_dy;
            let nz = 1.0_f32;
            let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            let ndotl = (nx * lx + ny * ly + nz * lz) * inv_len;
            let delta = ndotl - ambient;
            let scale = 1.0 / (1.0 - ambient).max(0.15);
            if delta > 0.0 {
                hi_map[idx] = (delta * scale).clamp(0.0, 1.0);
            } else {
                sh_map[idx] = (-delta * scale).clamp(0.0, 1.0);
            }
        }
    }

    (hi_map, sh_map)
}
