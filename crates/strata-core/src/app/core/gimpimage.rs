//! 1:1 port of GIMP `app/core/gimpimage.c`, `gimpimage-guides.c`, and `gimpimage-undo.c`:
//! `CanvasScene` & `SceneState` managing layer stack, resolution PPI, global light, guides, `Patt` patterns, and CoW undo/redo snapshots.

use super::gimpbuffer::TileSurface;
use super::gimplayer::{union_children_bbox, Layer, LayerKind};
use super::gimppattern::{lookup_psd_pattern, PsdPattern};
use super::gimpprojection::{composite_layer_list_with_env, StyleEnv};
use crate::app::operations::layer_modes::{PremulRgba, Srgb8};
use crate::plug_ins::file_psd::psd::{PsdDocumentPath, PsdGuide};
use std::collections::BTreeMap;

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
    /// Document-level Photoshop Patterns (`Patt` / `Pat2` / `Pat3` VirtualMemoryArrayList).
    pub patterns: Vec<PsdPattern>,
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
            patterns: Vec::new(),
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

    /// Register or update a document-level `PsdPattern` (`Patt` resource block) by `pattern_id` or `name`.
    pub fn define_pattern(&mut self, pat: PsdPattern) {
        if let Some(existing) = self
            .current
            .patterns
            .iter_mut()
            .find(|p| (!pat.pattern_id.is_empty() && p.pattern_id == pat.pattern_id) || (!pat.name.is_empty() && p.name == pat.name && p.pattern_id == pat.pattern_id))
        {
            *existing = pat;
        } else {
            self.current.patterns.push(pat);
        }
    }

    /// Lookup a registered `PsdPattern` by `pattern_id` first, then `pattern_name`.
    pub fn find_pattern(&self, pattern_id: &str, pattern_name: &str) -> Option<&PsdPattern> {
        lookup_psd_pattern(&self.current.patterns, pattern_id, pattern_name)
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
