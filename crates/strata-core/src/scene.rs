//! Scene state, Layer Groups, Non-Destructive Clipping Masks (`clip_to`), Photoshop Layer Styles (`styles` + `fill_opacity`),
//! Non-Destructive Adjustment Layers (`levl`/`curv`/`hue2`/`blnc`), Bezier Vector Masks (`vmsk`/`vsms`),
//! relational anchors, and CoW (`tx`) history.

use crate::color::{BlendMode, PremulRgba, Srgb8};
use crate::paint::PaintTelemetry;
use crate::psd_adj_vec::{
    apply_adjustment_onto_surface, rasterize_vector_mask_window, vector_mask_pixel_bbox,
    AdjustmentSpec, PsdVectorMask,
};
use crate::psd_fx::{composite_styled_layer_onto, render_styled_standalone, LayerStyles};
use crate::psd_smart_text::{
    render_psd_text_layer, PsdDocumentPath, PsdGuide, PsdLayerMeta,
};
use crate::tile::TileSurface;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub enum LayerKind {
    Background,
    Raster,
    Shape,
    Text { text: String, lines: usize, font_size: f32 },
    Badge { text: String },
    Adjustment { spec: AdjustmentSpec },
    Group {
        children: Vec<Layer>,
        isolated: bool,
    },
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub name: String,
    pub kind: LayerKind,
    pub surface: TileSurface,
    pub x: i32,
    pub y: i32,
    pub opacity: f32,
    /// Non-destructive Photoshop Fill Opacity (`"iOpa"`, `0.0..=1.0`): scales interior fill without fading `styles`!
    pub fill_opacity: f32,
    pub blend_mode: BlendMode,
    pub visible: bool,
    pub is_helper: bool,
    /// Optional non-destructive Clipping Mask base layer name (`layer | clip_to(base)`).
    pub clip_to: Option<String>,
    /// Optional non-destructive Photoshop Bezier Vector Mask (`"vmsk"` / `"vsms"`).
    pub vector_mask: Option<PsdVectorMask>,
    /// Non-destructive Photoshop Layer Styles (`lrFX` / `lfx2` / `Strata-Pipe` `fx_*`).
    pub styles: LayerStyles,
    /// Optional rich Photoshop layer metadata (`lyid`, `lclr`, `clbl`, `knko`, `TySh` text engine, `SoLd` smart object).
    pub psd_meta: Option<Box<PsdLayerMeta>>,
    pub telemetry: PaintTelemetry,
}

impl Layer {
    /// Tight bounding box `[x, y, w, h]` in canvas coordinates (including active outer Layer Styles & Vector Masks).
    pub fn canvas_bbox(&self) -> [i32; 4] {
        self.canvas_bbox_with_doc(1200, 630)
    }

    pub fn canvas_bbox_with_doc(&self, doc_w: u32, doc_h: u32) -> [i32; 4] {
        let mut base = match &self.kind {
            LayerKind::Adjustment { .. } => {
                if let Some(ref vm) = self.vector_mask {
                    if !vm.disabled {
                        vector_mask_pixel_bbox(vm, doc_w, doc_h)
                    } else if self.surface.allocated_tile_count() > 0 {
                        if let Some([lx, ly, lw, lh]) = self.surface.content_bbox(0.01) {
                            [self.x + lx, self.y + ly, lw, lh]
                        } else {
                            [0, 0, doc_w as i32, doc_h as i32]
                        }
                    } else {
                        [0, 0, doc_w as i32, doc_h as i32]
                    }
                } else if self.surface.allocated_tile_count() > 0 {
                    if let Some([lx, ly, lw, lh]) = self.surface.content_bbox(0.01) {
                        [self.x + lx, self.y + ly, lw, lh]
                    } else {
                        [0, 0, doc_w as i32, doc_h as i32]
                    }
                } else {
                    [0, 0, doc_w as i32, doc_h as i32]
                }
            }
            LayerKind::Group { children, .. } if self.surface.allocated_tile_count() == 0 => {
                if let Some(gb) = union_children_bbox(children) {
                    [gb[0] + self.x, gb[1] + self.y, gb[2], gb[3]]
                } else {
                    [self.x, self.y, self.surface.width as i32, self.surface.height as i32]
                }
            }
            _ => {
                if let Some([lx, ly, lw, lh]) = self.surface.content_bbox(0.01) {
                    [self.x + lx, self.y + ly, lw, lh]
                } else {
                    [self.x, self.y, self.surface.width as i32, self.surface.height as i32]
                }
            }
        };

        if let Some(ref vm) = self.vector_mask {
            if !vm.disabled && !matches!(self.kind, LayerKind::Adjustment { .. }) {
                let vb = vector_mask_pixel_bbox(vm, doc_w, doc_h);
                let ix0 = base[0].max(vb[0]);
                let iy0 = base[1].max(vb[1]);
                let ix1 = (base[0] + base[2]).min(vb[0] + vb[2]);
                let iy1 = (base[1] + base[3]).min(vb[1] + vb[3]);
                if ix1 > ix0 && iy1 > iy0 {
                    base = [ix0, iy0, ix1 - ix0, iy1 - iy0];
                }
            }
        }

        if self.styles.has_active_effects() {
            let [ml, mt, mr, mb] = self.styles.outer_bounds_margin(120.0);
            base[0] -= ml;
            base[1] -= mt;
            base[2] += ml + mr;
            base[3] += mt + mb;
        }
        base
    }

    /// Re-render this layer's surface from its non-destructive `PsdTextLayerInfo` (`TySh` + `EngineData`) if present!
    pub fn rebuild_from_psd_text(&mut self) -> bool {
        if let Some(ref tinfo) = self.psd_meta.as_ref().and_then(|m| m.text_info.as_ref()) {
            let (surf, tx, ty, lines) = render_psd_text_layer(tinfo);
            let fsz = tinfo.primary_font_size_px();
            let txt = tinfo.text.clone();
            self.surface = surf;
            self.x = tx;
            self.y = ty;
            self.kind = LayerKind::Text {
                text: txt,
                lines: lines.max(1),
                font_size: fsz,
            };
            true
        } else {
            false
        }
    }

    /// Translate layer (and if a vector mask is linked `!not_linked`, translate its normalized knots when canvas dims are known).
    pub fn translate(&mut self, dx: i32, dy: i32) {
        self.x += dx;
        self.y += dy;
    }

    pub fn translate_on_canvas(&mut self, dx: i32, dy: i32, doc_w: u32, doc_h: u32) {
        self.x += dx;
        self.y += dy;
        if let Some(ref mut vm) = self.vector_mask {
            if !vm.not_linked && doc_w > 0 && doc_h > 0 {
                let ndx = f64::from(dx) / f64::from(doc_w);
                let ndy = f64::from(dy) / f64::from(doc_h);
                for sp in &mut vm.subpaths {
                    for k in &mut sp.knots {
                        k.in_ctrl.0 += ndx;
                        k.in_ctrl.1 += ndy;
                        k.anchor.0 += ndx;
                        k.anchor.1 += ndy;
                        k.out_ctrl.0 += ndx;
                        k.out_ctrl.1 += ndy;
                    }
                }
            }
        }
    }

    /// Bake `fill_opacity`, `vector_mask`, and `styles` directly into `self.surface` and reset them to identity.
    pub fn bake_styles(&mut self, global_light_angle: f32, global_light_altitude: f32) {
        self.bake_styles_with_doc(1200, 630, global_light_angle, global_light_altitude);
    }

    pub fn bake_styles_with_doc(
        &mut self,
        doc_w: u32,
        doc_h: u32,
        global_light_angle: f32,
        global_light_altitude: f32,
    ) {
        let has_vm = self.vector_mask.as_ref().is_some_and(|v| !v.disabled);
        if !has_vm && !self.styles.has_active_effects() && (self.fill_opacity - 1.0).abs() < 1e-5 {
            return;
        }
        let env = StyleEnv {
            doc_w,
            doc_h,
            global_angle: global_light_angle,
            global_altitude: global_light_altitude,
            effects_visible: true,
        };
        let (raw_masked, rx, ry) = materialize_raw_layer_surface(self, env);
        let (baked, dx, dy) = render_styled_standalone(
            &raw_masked,
            self.fill_opacity,
            &self.styles,
            global_light_angle,
            global_light_altitude,
        );
        let shift_x = (rx + dx) - self.x;
        let shift_y = (ry + dy) - self.y;
        for ch in &mut self.telemetry.spine_preview {
            for pt in ch {
                pt.0 -= shift_x as f32;
                pt.1 -= shift_y as f32;
            }
        }
        self.surface = baked;
        self.x = rx + dx;
        self.y = ry + dy;
        self.fill_opacity = 1.0;
        self.vector_mask = None;
        self.styles = LayerStyles::default();
    }
}

pub fn union_children_bbox(children: &[Layer]) -> Option<[i32; 4]> {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut any = false;
    for ch in children {
        if !ch.visible || matches!(ch.kind, LayerKind::Adjustment { .. }) {
            continue;
        }
        let [bx, by, bw, bh] = ch.canvas_bbox();
        min_x = min_x.min(bx);
        min_y = min_y.min(by);
        max_x = max_x.max(bx + bw);
        max_y = max_y.max(by + bh);
        any = true;
    }
    if any && max_x > min_x && max_y > min_y {
        Some([min_x, min_y, max_x - min_x, max_y - min_y])
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy)]
struct StyleEnv {
    doc_w: u32,
    doc_h: u32,
    global_angle: f32,
    global_altitude: f32,
    effects_visible: bool,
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

fn composite_layer_list_with_env(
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
fn materialize_raw_layer_surface(layer: &Layer, env: StyleEnv) -> (TileSurface, i32, i32) {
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

#[derive(Debug, Clone)]
pub struct SceneState {
    pub width: u32,
    pub height: u32,
    pub bg_color: PremulRgba,
    pub safe_margin: i32,
    /// PSD Image Resource `1005` Horizontal & Vertical Resolution in PPI (`(72.0, 72.0)` default).
    pub resolution_ppi: (f32, f32),
    /// PSD Image Resource `1037` Global Lighting Angle in degrees (`120.0` Photoshop UI default; `30.0` GIMP PSD default).
    pub global_light_angle: f32,
    /// PSD Image Resource `1049` Global Lighting Altitude in degrees (`30.0` default).
    pub global_light_altitude: f32,
    /// PSD Image Resource `1042` Master Show/Hide All Layer Effects (`true` default).
    pub effects_visible: bool,
    /// PSD Image Resource `1032` Horizontal & Vertical Ruler Guides in canvas pixels.
    pub guides: Vec<PsdGuide>,
    /// PSD Image Resource `1025` Working Path & `2000..=2998` Named Document Bezier Paths.
    pub document_paths: Vec<PsdDocumentPath>,
    pub layers: Vec<Layer>,
    pub scalars: BTreeMap<String, f64>,
}

impl Default for SceneState {
    fn default() -> Self {
        Self {
            width: 1200,
            height: 630,
            bg_color: Srgb8([15, 23, 42, 255]).to_premul_linear(),
            safe_margin: 40,
            resolution_ppi: (72.0, 72.0),
            global_light_angle: 120.0,
            global_light_altitude: 30.0,
            effects_visible: true,
            guides: Vec::new(),
            document_paths: Vec::new(),
            layers: Vec::new(),
            scalars: BTreeMap::new(),
        }
    }
}

pub struct CanvasScene {
    pub current: SceneState,
    pub undo_stack: Vec<SceneState>,
    pub checkpoints: BTreeMap<String, SceneState>,
}

impl Default for CanvasScene {
    fn default() -> Self {
        Self::new()
    }
}

impl CanvasScene {
    pub fn new() -> Self {
        Self {
            current: SceneState::default(),
            undo_stack: Vec::new(),
            checkpoints: BTreeMap::new(),
        }
    }

    pub fn push_undo(&mut self) {
        if self.undo_stack.len() >= 32 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.current.clone());
    }

    pub fn checkpoint(&mut self, tag: &str) {
        self.checkpoints.insert(tag.to_string(), self.current.clone());
    }

    pub fn rollback(&mut self, tag: &str) -> Result<(), String> {
        if let Some(saved) = self.checkpoints.get(tag).cloned() {
            self.current = saved;
            Ok(())
        } else {
            Err(format!("Unknown checkpoint tag '{tag}'"))
        }
    }

    pub fn undo(&mut self) -> Result<(), String> {
        if let Some(prev) = self.undo_stack.pop() {
            self.current = prev;
            Ok(())
        } else {
            Err("Nothing to undo".to_string())
        }
    }

    pub fn reset(&mut self) {
        self.push_undo();
        self.current = SceneState::default();
    }

    pub fn upsert_layer(&mut self, layer: Layer) {
        if let Some(existing) = self.current.layers.iter_mut().find(|l| l.name == layer.name) {
            *existing = layer;
        } else {
            self.current.layers.push(layer);
        }
    }

    pub fn delete_layer(&mut self, name: &str) -> bool {
        let before = self.current.layers.len();
        self.current.layers.retain(|l| l.name != name);
        self.current.layers.len() < before
    }

    pub fn find_layer(&self, name: &str) -> Option<&Layer> {
        self.current.layers.iter().find(|l| l.name == name)
    }

    /// Composite visible non-helper layers `[0..end_exclusive]` onto the canvas background.
    pub fn flatten_prefix(&self, end_exclusive: usize) -> TileSurface {
        let st = &self.current;
        let mut out = TileSurface::new_filled(st.width, st.height, st.bg_color);
        let lim = end_exclusive.min(st.layers.len());
        let env = StyleEnv {
            doc_w: st.width,
            doc_h: st.height,
            global_angle: st.global_light_angle,
            global_altitude: st.global_light_altitude,
            effects_visible: st.effects_visible,
        };
        composite_layer_list_with_env(&mut out, &st.layers[..lim], 0, 0, env);
        out
    }

    /// Composite the full visible scene.
    pub fn flatten(&self) -> TileSurface {
        self.flatten_prefix(self.current.layers.len())
    }

    /// Materialize a Group layer's children into `layer.surface` at `(0, 0)` so raster filters can operate on the group!
    pub fn bake_group_surface(layer: &mut Layer) {
        Self::bake_group_surface_with_env(layer, 1200, 630, 120.0, 30.0, true);
    }

    pub fn bake_group_surface_with_env(
        layer: &mut Layer,
        doc_w: u32,
        doc_h: u32,
        global_angle: f32,
        global_altitude: f32,
        effects_visible: bool,
    ) {
        if let LayerKind::Group { ref children, .. } = layer.kind {
            if layer.surface.allocated_tile_count() == 0 {
                if let Some([gx, gy, gw, gh]) = union_children_bbox(children) {
                    let mut buf = TileSurface::new(gw.max(1) as u32, gh.max(1) as u32);
                    let env = StyleEnv {
                        doc_w,
                        doc_h,
                        global_angle,
                        global_altitude,
                        effects_visible,
                    };
                    composite_layer_list_with_env(&mut buf, children, -(gx + layer.x), -(gy + layer.y), env);
                    layer.surface = buf;
                    layer.x += gx;
                    layer.y += gy;
                }
            }
        }
    }

    /// Compute `(x, y)` placement for `layer` given a semantic canvas anchor name.
    pub fn resolve_layer_anchor(&self, layer: &Layer, anchor: &str, dx: i32, dy: i32) -> Result<(i32, i32), String> {
        let cw = self.current.width as i32;
        let ch = self.current.height as i32;
        let safe = self.current.safe_margin;
        let [cur_bx, cur_by, bw, bh] = layer.canvas_bbox_with_doc(self.current.width, self.current.height);
        let local_bx = cur_bx - layer.x;
        let local_by = cur_by - layer.y;

        let (tx, ty) = match anchor.trim().to_ascii_lowercase().as_str() {
            "center" => ((cw - bw) / 2, (ch - bh) / 2),
            "top_left" => (0, 0),
            "top_left_safe" => (safe, safe),
            "top_center_safe" => ((cw - bw) / 2, safe),
            "top_right_safe" => (cw - safe - bw, safe),
            "bottom_left_safe" => (safe, ch - safe - bh),
            "bottom_center_safe" => ((cw - bw) / 2, ch - safe - bh),
            "bottom_right_safe" => (cw - safe - bw, ch - safe - bh),
            "left_safe" => (safe, (ch - bh) / 2),
            "right_safe" => (cw - safe - bw, (ch - bh) / 2),
            "left_third" => (cw / 3 - bw / 2, (ch - bh) / 2),
            "right_third" => ((cw * 2) / 3 - bw / 2, (ch - bh) / 2),
            "golden_top" => ((cw - bw) / 2, ((ch as f32 * 0.382) as i32 - bh / 2).max(safe)),
            _ => {
                return Err(format!(
                    "Unknown anchor '{anchor}'. Valid: center, top_left_safe, top_center_safe, top_right_safe, bottom_left_safe, bottom_center_safe, bottom_right_safe, left_safe, right_safe, left_third, right_third, golden_top"
                ))
            }
        };
        Ok((tx - local_bx + dx, ty - local_by + dy))
    }

    /// Place `layer` relative (`below`, `above`, `beside`, `inside`) to an existing reference layer.
    pub fn resolve_layer_relative(
        &self,
        layer: &Layer,
        ref_name: &str,
        rel: &str,
        gap: i32,
        align: &str,
    ) -> Result<(i32, i32), String> {
        let ref_layer = self
            .find_layer(ref_name)
            .ok_or_else(|| format!("Reference layer '{ref_name}' not found"))?;
        let [rx, ry, rw, rh] = ref_layer.canvas_bbox_with_doc(self.current.width, self.current.height);
        let [cur_bx, cur_by, bw, bh] = layer.canvas_bbox_with_doc(self.current.width, self.current.height);
        let local_bx = cur_bx - layer.x;
        let local_by = cur_by - layer.y;
        let al = align.trim().to_ascii_lowercase();

        let align_x = match al.as_str() {
            "center" => rx + (rw - bw) / 2,
            "right" => rx + rw - bw,
            _ => rx,
        };
        let align_y = match al.as_str() {
            "center" => ry + (rh - bh) / 2,
            "bottom" => ry + rh - bh,
            _ => ry,
        };

        let (tx, ty) = match rel {
            "below" => (align_x, ry + rh + gap),
            "above" => (align_x, ry - gap - bh),
            "beside" => (rx + rw + gap, align_y),
            "inside" => {
                let ix = match al.as_str() {
                    "center" => rx + (rw - bw) / 2,
                    "right" => rx + rw - gap - bw,
                    _ => rx + gap,
                };
                (ix, ry + gap)
            }
            _ => return Err(format!("Unknown relation '{rel}'")),
        };
        Ok((tx - local_bx, ty - local_by))
    }
}
