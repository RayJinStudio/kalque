//! 1:1 port of GIMP `app/core/gimplayer.c`:
//! `Layer`, `LayerKind` (Raster, Vector/Shape, Text, Pass-Through/Isolated Group, Non-Destructive Adjustment), and style baking.

use super::gimpbezierdesc::{vector_mask_pixel_bbox, PsdVectorMask};
use super::gimpbuffer::TileSurface;
use super::gimppattern::render_pattern_fill_surface;
use super::gimpprojection::{materialize_raw_layer_surface, StyleEnv};
use crate::app::text::gimptextlayer::render_psd_text_layer;
use crate::app::operations::gimpoperationpointfilter::AdjustmentSpec;
use crate::app::operations::layer_modes::BlendMode;
use crate::app::paint::gimppaintcore_stroke::PaintTelemetry;
use crate::plug_ins::file_psd::psd::PsdLayerMeta;
use crate::plug_ins::file_psd::psd_layer_res_lrfx::LayerStyles;
use crate::plug_ins::file_psd::psd_layer_styles_render::render_styled_standalone;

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

    /// Translate layer (and if a vector mask is linked `!not_linked` or a `PtFl` pattern fill is `linked`, update phase/knots).
    pub fn translate(&mut self, dx: i32, dy: i32) {
        if let Some(ref mut meta) = self.psd_meta {
            if let Some(ref mut ti) = meta.text_info {
                ti.transform[4] += f64::from(dx);
                ti.transform[5] += f64::from(dy);
            }
            if let Some(ref mut pf) = meta.pattern_fill {
                if pf.linked {
                    pf.phase.0 += dx as f32;
                    pf.phase.1 += dy as f32;
                }
                if meta.pattern_user_mask.is_none() {
                    self.surface = render_pattern_fill_surface(
                        self.surface.width,
                        self.surface.height,
                        self.x + dx,
                        self.y + dy,
                        meta.reference_point,
                        pf,
                    );
                }
            }
        }
        self.x += dx;
        self.y += dy;
    }

    pub fn translate_on_canvas(&mut self, dx: i32, dy: i32, doc_w: u32, doc_h: u32) {
        self.translate(dx, dy);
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
        if let Some(ref mut meta) = self.psd_meta {
            meta.text_info = None;
        }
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

