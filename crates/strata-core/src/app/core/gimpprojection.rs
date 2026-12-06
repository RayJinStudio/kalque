//! 1:1 port of GIMP `app/core/gimpprojection.c` & `gimpgrouplayer.c`:
//! Full Pass-Through & Isolated layer-group projection, Photoshop clipping-mask (`clbl`) chains,
//! Shallow/Deep Knockout (`knko`), Vector/User masks, and live Adjustment Layer compositing.

use super::gimpbezierdesc::rasterize_vector_mask_window;
use super::gimpbuffer::TileSurface;
use super::gimplayer::{union_children_bbox, Layer, LayerKind};
use crate::app::operations::gimpoperationpointfilter::apply_adjustment_onto_surface;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use crate::plug_ins::file_psd::psd_layer_res_lrfx::LayerStyles;
use crate::plug_ins::file_psd::psd_layer_styles_render::{
    composite_styled_layer_onto, render_styled_standalone,
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct StyleEnv {
    pub(crate) doc_w: u32,
    pub(crate) doc_h: u32,
    pub(crate) global_angle: f32,
    pub(crate) global_altitude: f32,
    pub(crate) effects_visible: bool,
}

impl Default for StyleEnv {
    fn default() -> Self {
        Self {
            doc_w: 1200,
            doc_h: 630,
            global_angle: 120.0,
            global_altitude: 30.0,
            effects_visible: true,
        }
    }
}

/// Flatten a slice of sibling layers onto `dst`, honoring `clip_to` Clipping Masks, `Group` semantics,
/// non-destructive `Adjustment` layers (`levl`/`curv`/`hue2`/`blnc`), `vmsk` Vector Masks, and `LayerStyles`!
pub fn composite_layer_list(dst: &mut TileSurface, layers: &[Layer], offset_x: i32, offset_y: i32) {
    let env = StyleEnv {
        doc_w: dst.width,
        doc_h: dst.height,
        ..Default::default()
    };
    composite_layer_list_with_env(dst, layers, offset_x, offset_y, env);
}

/// Build an adjustment layer's combined alpha mask `(TileSurface, x_on_dst, y_on_dst)` when either a `-2` user mask
/// (`layer.surface` with `allocated_tile_count() > 0`) OR a `vmsk` `vector_mask` is active.
/// Returns `None` if the adjustment layer applies unmasked across the entire target buffer!
fn build_adjustment_mask(
    layer: &Layer,
    target_w: u32,
    target_h: u32,
    offset_x: i32,
    offset_y: i32,
    env: StyleEnv,
) -> Option<(TileSurface, i32, i32)> {
    let has_user_mask = layer.surface.allocated_tile_count() > 0 || (layer.surface.width > 1 && layer.surface.height > 1);
    let has_vec_mask = layer.vector_mask.as_ref().is_some_and(|v| !v.disabled);
    if !has_user_mask && !has_vec_mask {
        return None;
    }

    let tw = target_w.max(1) as usize;
    let th = target_h.max(1) as usize;
    let mut mask = TileSurface::new(target_w.max(1), target_h.max(1));

    let vec_cov = if let Some(ref vm) = layer.vector_mask {
        if !vm.disabled {
            // `dst` pixel `(x, y)` corresponds to document pixel `(x - offset_x, y - offset_y)`!
            Some(rasterize_vector_mask_window(
                vm,
                env.doc_w,
                env.doc_h,
                -offset_x,
                -offset_y,
                tw,
                th,
            ))
        } else {
            None
        }
    } else {
        None
    };

    for y in 0..th {
        for x in 0..tw {
            let mut a = 1.0_f32;
            if has_user_mask {
                let lx = x as i32 - (layer.x + offset_x);
                let ly = y as i32 - (layer.y + offset_y);
                a *= layer.surface.get(lx, ly).0[3].clamp(0.0, 1.0);
            }
            if let Some(ref vc) = vec_cov {
                a *= vc[y * tw + x].clamp(0.0, 1.0);
            }
            if a > 1e-6 {
                mask.set(x as i32, y as i32, PremulRgba([a, a, a, a]));
            }
        }
    }
    Some((mask, 0, 0))
}

pub(crate) fn composite_layer_list_with_env(
    dst: &mut TileSurface,
    layers: &[Layer],
    offset_x: i32,
    offset_y: i32,
    env: StyleEnv,
) {
    let mut i = 0;
    while i < layers.len() {
        let base = &layers[i];
        if !base.visible || base.is_helper {
            i += 1;
            continue;
        }

        // Non-adjacent `clip_to("card_bg")` lookup
        if let Some(ref target_name) = base.clip_to {
            if let Some(mask_base) = layers[..i].iter().rfind(|l| l.name == *target_name && l.visible) {
                composite_clipped_onto_existing_mask(dst, base, mask_base, offset_x, offset_y, env);
            }
            i += 1;
            continue;
        }

        // Unclipped Adjustment Layer: non-destructively grades `dst` (either canvas backdrop or isolated group buffer)!
        if let LayerKind::Adjustment { ref spec } = base.kind {
            let eff_op = (base.opacity * base.fill_opacity).clamp(0.0, 1.0);
            if eff_op > 1e-6 {
                let mask_opt = build_adjustment_mask(base, dst.width, dst.height, offset_x, offset_y, env);
                let mask_ref = mask_opt.as_ref().map(|(s, mx, my)| (s, *mx, *my));
                apply_adjustment_onto_surface(dst, spec, mask_ref, eff_op, base.blend_mode);
            }
            i += 1;
            continue;
        }

        // Collect contiguous subsequent layers that `clip_to` this `base` layer (by name or `@prev`)
        let mut clipped_followers: Vec<&Layer> = Vec::new();
        let mut j = i + 1;
        while j < layers.len() {
            let cand = &layers[j];
            let matches_base = cand.clip_to.as_deref() == Some("@prev")
                || (!base.name.is_empty() && cand.clip_to.as_deref() == Some(base.name.as_str()));
            if !cand.is_helper && matches_base {
                if cand.visible {
                    clipped_followers.push(cand);
                }
                j += 1;
            } else {
                break;
            }
        }

        if clipped_followers.is_empty() {
            composite_single_layer(dst, base, offset_x, offset_y, env);
            i += 1;
        } else {
            // Render `base` raw silhouette (including `base.vector_mask`), composite all `clipped_followers`
            // (including clipped Adjustment Layers!) onto `unit`, and wrap `base.styles` cleanly around `base_surf`!
            let blend_clipped_as_group = base
                .psd_meta
                .as_ref()
                .map_or(true, |m| m.blend_clipped_as_group);
            if !blend_clipped_as_group {
                // `clbl == 0`: Composite `base` first, then blend each clipped follower independently against `dst`!
                composite_single_layer(dst, base, offset_x, offset_y, env);
                for cl in clipped_followers {
                    composite_clipped_onto_existing_mask(dst, cl, base, offset_x, offset_y, env);
                }
                i = j;
                continue;
            }

            let (base_surf, bx, by) = materialize_raw_layer_surface(base, env);
            let mut unit = if (base.fill_opacity - 1.0).abs() < 1e-5 {
                base_surf.clone()
            } else {
                let mut scaled = TileSurface::new(base_surf.width, base_surf.height);
                let fop = base.fill_opacity.clamp(0.0, 1.0);
                if fop > 1e-6 {
                    for y in 0..base_surf.height as i32 {
                        for x in 0..base_surf.width as i32 {
                            let p = base_surf.get(x, y).scale_alpha(fop);
                            if p.0[3] > 1e-6 {
                                scaled.set(x, y, p);
                            }
                        }
                    }
                }
                scaled
            };

            for cl in clipped_followers {
                if let LayerKind::Adjustment { ref spec } = cl.kind {
                    // Clipped Adjustment Layer: grades `unit` strictly inside `base_surf`!
                    let eff_op = (cl.opacity * cl.fill_opacity).clamp(0.0, 1.0);
                    if eff_op > 1e-6 {
                        // `unit` pixel `(ux, uy)` is at document `(bx + ux, by + uy)`, so `offset` relative to doc is `(-bx, -by)`!
                        let mask_opt = build_adjustment_mask(cl, unit.width, unit.height, -bx, -by, env);
                        let mask_ref = mask_opt.as_ref().map(|(s, mx, my)| (s, *mx, *my));
                        apply_adjustment_onto_surface(&mut unit, spec, mask_ref, eff_op, cl.blend_mode);
                    }
                } else {
                    let (cl_surf, cx, cy) = materialize_styled_layer_surface(cl, env);
                    let rel_x = cx - bx;
                    let rel_y = cy - by;
                    composite_src_atop(&mut unit, &base_surf, &cl_surf, rel_x, rel_y, cl.blend_mode, cl.opacity);
                }
            }

            let has_fx = env.effects_visible && base.styles.has_active_effects();
            if has_fx {
                composite_styled_layer_onto(
                    dst,
                    &base_surf,
                    Some(&unit),
                    bx + offset_x,
                    by + offset_y,
                    1.0,
                    base.opacity,
                    base.blend_mode,
                    &base.styles,
                    env.global_angle,
                    env.global_altitude,
                );
            } else {
                dst.composite_from(&unit, bx + offset_x, by + offset_y, base.blend_mode, base.opacity);
            }
            i = j;
        }
    }
}

/// Materialize a layer's unstyled silhouette/fill `(TileSurface, x_doc, y_doc)` with `vector_mask` applied!
pub(crate) fn materialize_raw_layer_surface(layer: &Layer, env: StyleEnv) -> (TileSurface, i32, i32) {
    let (mut surf, rx, ry) = match &layer.kind {
        LayerKind::Group { children, .. } if layer.surface.allocated_tile_count() == 0 => {
            let has_adj_child = children.iter().any(|c| c.visible && matches!(c.kind, LayerKind::Adjustment { .. }));
            let bbox_opt = union_children_bbox(children).or_else(|| {
                if has_adj_child {
                    Some([0, 0, env.doc_w as i32, env.doc_h as i32])
                } else {
                    None
                }
            });
            if let Some([gx, gy, gw, gh]) = bbox_opt {
                let mut sub = TileSurface::new(gw.max(1) as u32, gh.max(1) as u32);
                composite_layer_list_with_env(&mut sub, children, -(gx + layer.x), -(gy + layer.y), env);
                (sub, gx + layer.x, gy + layer.y)
            } else {
                (TileSurface::new(1, 1), layer.x, layer.y)
            }
        }
        _ => (layer.surface.clone(), layer.x, layer.y),
    };

    if let Some(ref vm) = layer.vector_mask {
        if !vm.disabled && surf.width > 0 && surf.height > 0 {
            let w = surf.width as usize;
            let h = surf.height as usize;
            let cov = rasterize_vector_mask_window(vm, env.doc_w, env.doc_h, rx, ry, w, h);
            let mut masked = TileSurface::new(surf.width, surf.height);
            for y in 0..h {
                for x in 0..w {
                    let c = cov[y * w + x].clamp(0.0, 1.0);
                    if c > 1e-6 {
                        let px = surf.get(x as i32, y as i32);
                        if px.0[3] > 1e-6 {
                            masked.set(x as i32, y as i32, px.scale_alpha(c));
                        }
                    }
                }
            }
            surf = masked;
        }
    }

    (surf, rx, ry)
}

/// Materialize a layer including its `vector_mask`, `fill_opacity` & `LayerStyles` into `(TileSurface, x, y)`.
fn materialize_styled_layer_surface(layer: &Layer, env: StyleEnv) -> (TileSurface, i32, i32) {
    let (raw_surf, rx, ry) = materialize_raw_layer_surface(layer, env);
    let has_fx = env.effects_visible && layer.styles.has_active_effects();
    if !has_fx && (layer.fill_opacity - 1.0).abs() < 1e-5 {
        return (raw_surf, rx, ry);
    }
    let active_styles = if env.effects_visible {
        &layer.styles
    } else {
        &EMPTY_STYLES
    };
    let (styled, dx, dy) = render_styled_standalone(
        &raw_surf,
        layer.fill_opacity,
        active_styles,
        env.global_angle,
        env.global_altitude,
    );
    (styled, rx + dx, ry + dy)
}

static EMPTY_STYLES: LayerStyles = LayerStyles {
    enabled: false,
    scale_pct: 100.0,
    drop_shadows: Vec::new(),
    inner_shadows: Vec::new(),
    outer_glow: None,
    inner_glow: None,
    bevel_emboss: None,
    satin: None,
    color_overlays: Vec::new(),
    gradient_overlays: Vec::new(),
    pattern_overlays: Vec::new(),
    strokes: Vec::new(),
};

fn composite_single_layer(dst: &mut TileSurface, layer: &Layer, offset_x: i32, offset_y: i32, env: StyleEnv) {
    let has_fx = env.effects_visible && layer.styles.has_active_effects();
    let has_fill_op = (layer.fill_opacity - 1.0).abs() >= 1e-5;
    let has_vm = layer.vector_mask.as_ref().is_some_and(|v| !v.disabled);

    let knockout = layer.psd_meta.as_ref().map_or(0, |m| m.knockout);
    if knockout > 0 && layer.fill_opacity < 1.0 - 1e-5 {
        let (raw_surf, rx, ry) = materialize_raw_layer_surface(layer, env);
        let punch = ((1.0 - layer.fill_opacity) * layer.opacity).clamp(0.0, 1.0);
        if punch > 1e-6 {
            for sy in 0..raw_surf.height as i32 {
                let dy = ry + offset_y + sy;
                if dy < 0 || dy >= dst.height as i32 {
                    continue;
                }
                for sx in 0..raw_surf.width as i32 {
                    let dx = rx + offset_x + sx;
                    if dx < 0 || dx >= dst.width as i32 {
                        continue;
                    }
                    let sa = raw_surf.get(sx, sy).0[3];
                    if sa > 1e-6 {
                        let keep = (1.0 - sa * punch).clamp(0.0, 1.0);
                        dst.set(dx, dy, dst.get(dx, dy).scale_alpha(keep));
                    }
                }
            }
        }
    }

    if has_fx || has_fill_op || has_vm {
        let (raw_surf, rx, ry) = materialize_raw_layer_surface(layer, env);
        let active_styles = if env.effects_visible {
            &layer.styles
        } else {
            &EMPTY_STYLES
        };
        composite_styled_layer_onto(
            dst,
            &raw_surf,
            None,
            rx + offset_x,
            ry + offset_y,
            layer.fill_opacity,
            layer.opacity,
            layer.blend_mode,
            active_styles,
            env.global_angle,
            env.global_altitude,
        );
        return;
    }

    match &layer.kind {
        LayerKind::Group { children, isolated } => {
            if layer.surface.allocated_tile_count() > 0 {
                dst.composite_from(
                    &layer.surface,
                    layer.x + offset_x,
                    layer.y + offset_y,
                    layer.blend_mode,
                    layer.opacity,
                );
            } else if !*isolated && matches!(layer.blend_mode, BlendMode::Normal) && (layer.opacity - 1.0).abs() < 1e-5 {
                // Pass-Through group: children (including Pass-Through Adjustment Layers!) blend directly with canvas backdrop!
                composite_layer_list_with_env(dst, children, layer.x + offset_x, layer.y + offset_y, env);
            } else if let Some([gx, gy, gw, gh]) = union_children_bbox(children) {
                // Isolated group: composite children into temporary transparent group buffer first, then blend onto dst
                let mut group_buf = TileSurface::new(gw.max(1) as u32, gh.max(1) as u32);
                composite_layer_list_with_env(&mut group_buf, children, -(gx + layer.x), -(gy + layer.y), env);
                dst.composite_from(
                    &group_buf,
                    gx + layer.x + offset_x,
                    gy + layer.y + offset_y,
                    layer.blend_mode,
                    layer.opacity,
                );
            }
        }
        _ => {
            dst.composite_from(
                &layer.surface,
                layer.x + offset_x,
                layer.y + offset_y,
                layer.blend_mode,
                layer.opacity,
            );
        }
    }
}

/// Composite `clipped` onto `unit` constrained strictly by `mask_ref` alpha (Porter-Duff Src-Atop + blend mode).
fn composite_src_atop(
    unit: &mut TileSurface,
    mask_ref: &TileSurface,
    clipped: &TileSurface,
    rel_x: i32,
    rel_y: i32,
    mode: BlendMode,
    opacity: f32,
) {
    let op = opacity.clamp(0.0, 1.0);
    if op <= 1e-6 {
        return;
    }
    let x0 = 0.max(-rel_x);
    let y0 = 0.max(-rel_y);
    let x1 = (clipped.width as i32).min(unit.width as i32 - rel_x);
    let y1 = (clipped.height as i32).min(unit.height as i32 - rel_y);
    for sy in y0..y1 {
        let dy = sy + rel_y;
        for sx in x0..x1 {
            let dx = sx + rel_x;
            let base_a = mask_ref.get(dx, dy).0[3];
            if base_a <= 1e-6 {
                continue;
            }
            let src = clipped.get(sx, sy).scale_alpha(op);
            if src.0[3] <= 1e-6 {
                continue;
            }
            let dst_px = unit.get(dx, dy);
            let blended = if dst_px.0[3] <= 1e-5 {
                src.scale_alpha(base_a)
            } else {
                mode.composite(src, dst_px)
            };
            let [r, g, b, a] = blended.to_straight_linear();
            let final_a = a.min(base_a);
            unit.set(dx, dy, PremulRgba::from_straight_linear(r, g, b, final_a));
        }
    }
}

/// Fallback when a clipped layer references a non-adjacent earlier `mask_base` layer.
fn composite_clipped_onto_existing_mask(
    dst: &mut TileSurface,
    clipped_layer: &Layer,
    mask_base: &Layer,
    offset_x: i32,
    offset_y: i32,
    env: StyleEnv,
) {
    let (mask_surf, mx, my) = materialize_raw_layer_surface(mask_base, env);
    if let LayerKind::Adjustment { ref spec } = clipped_layer.kind {
        let eff_op = (clipped_layer.opacity * clipped_layer.fill_opacity * mask_base.opacity).clamp(0.0, 1.0);
        if eff_op > 1e-6 {
            apply_adjustment_onto_surface(
                dst,
                spec,
                Some((&mask_surf, mx + offset_x, my + offset_y)),
                eff_op,
                clipped_layer.blend_mode,
            );
        }
        return;
    }

    let (cl_surf, cx, cy) = materialize_styled_layer_surface(clipped_layer, env);
    let op = (clipped_layer.opacity * mask_base.opacity).clamp(0.0, 1.0);
    if op <= 1e-6 {
        return;
    }
    for sy in 0..cl_surf.height as i32 {
        let gy = cy + sy + offset_y;
        let my_local = (cy + sy) - my;
        if gy < 0 || gy >= dst.height as i32 || my_local < 0 || my_local >= mask_surf.height as i32 {
            continue;
        }
        for sx in 0..cl_surf.width as i32 {
            let gx = cx + sx + offset_x;
            let mx_local = (cx + sx) - mx;
            if gx < 0 || gx >= dst.width as i32 || mx_local < 0 || mx_local >= mask_surf.width as i32 {
                continue;
            }
            let mask_a = mask_surf.get(mx_local, my_local).0[3];
            if mask_a <= 1e-6 {
                continue;
            }
            let src = cl_surf.get(sx, sy).scale_alpha(op * mask_a);
            if src.0[3] > 1e-6 {
                dst.blend_pixel(gx, gy, src, clipped_layer.blend_mode);
            }
        }
    }
}

