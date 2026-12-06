//! 1:1 port of GIMP `plug-ins/file-psd/psd.h` & `psd.c`:
//! Core PSD/PSB data structures (`PsdColorMode`, `PsdDocument`, `PsdExtraChannel`, `PsdLayerMeta`,
//! `PsdResolutionInfo`, `PsdGuide`, `PsdDocumentPath`, `PsdLayerComp`) and top-level file/scene entry points.

use super::psd_layer_res_lrfx::LayerStyles;
use super::psd_layer_res_smart::{materialize_smart_object_layer, PsdLinkedAsset, PsdSmartObjectInfo};
use super::psd_load::decode_psd_bytes;
use super::psd_util::TdtaNode;
use crate::app::core::gimpbezierdesc::PsdBezierSubpath;
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpimage::CanvasScene;
use crate::app::core::gimpimagefile::read_asset_bytes;
use crate::app::core::gimplayer::{Layer, LayerKind};
use crate::app::core::gimppattern::{PatternBitmap, PsdPattern, PsdPatternFillSpec};
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use crate::app::paint::gimppaintcore_stroke::PaintTelemetry;
use crate::app::text::gimptextlayer::PsdTextLayerInfo;
use std::path::Path;

pub(crate) const MAX_CHANNELS: usize = 99;
pub(crate) const MAX_DIMENSION: u32 = 300_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsdColorMode {
    Bitmap = 0,
    Grayscale = 1,
    Indexed = 2,
    Rgb = 3,
    Cmyk = 4,
    Multichannel = 7,
    Duotone = 8,
    Lab = 9,
}

impl PsdColorMode {
    pub(crate) fn from_u16(v: u16) -> Result<Self, String> {
        match v {
            0 => Ok(Self::Bitmap),
            1 => Ok(Self::Grayscale),
            2 => Ok(Self::Indexed),
            3 => Ok(Self::Rgb),
            4 => Ok(Self::Cmyk),
            7 => Ok(Self::Multichannel),
            8 => Ok(Self::Duotone),
            9 => Ok(Self::Lab),
            _ => Err(format!("Unsupported PSD color mode: {v}")),
        }
    }

    pub fn base_channel_count(self) -> usize {
        match self {
            Self::Cmyk => 4,
            Self::Rgb | Self::Lab => 3,
            Self::Bitmap
            | Self::Grayscale
            | Self::Indexed
            | Self::Multichannel
            | Self::Duotone => 1,
        }
    }

    pub(crate) fn expected_color_channels(self) -> usize {
        match self {
            Self::Cmyk => 4,
            Self::Rgb | Self::Lab => 3,
            Self::Bitmap | Self::Grayscale | Self::Indexed | Self::Duotone => 1,
            Self::Multichannel => 0,
        }
    }
}

/// Extra document-level alpha, quick-mask, or spot channel decoded from Section 3 + Section 5.
#[derive(Debug, Clone)]
pub struct PsdExtraChannel {
    pub name: String,
    pub channel_id: Option<u32>,
    pub display_color: PremulRgba,
    pub display_opacity: u8,
    /// `0` = selected areas, `1` = masked areas, `2` = spot color channel.
    pub kind: u8,
    pub is_quick_mask: bool,
    pub surface: TileSurface,
}

/// Complete multi-layer, multi-channel, metadata-preserving PSD / PSB document.
#[derive(Debug, Clone)]
pub struct PsdDocument {
    pub version: u16,
    pub ibm_pc_format: bool,
    pub width: u32,
    pub height: u32,
    pub channels: u16,
    pub bps: u16,
    pub color_mode: PsdColorMode,
    pub has_merged_transparency: bool,
    pub resolution: PsdResolutionInfo,
    pub global_light_angle: i32,
    pub global_light_altitude: i32,
    pub effects_visible: bool,
    pub indexed_color_count: Option<u16>,
    pub indexed_transparent_index: Option<u16>,
    pub quick_mask_channel_id: Option<u16>,
    pub quick_mask_empty: bool,
    pub active_layer_index: Option<u16>,
    pub selected_layer_ids: Vec<u32>,
    pub guides: Vec<PsdGuide>,
    pub paths: Vec<PsdDocumentPath>,
    pub clipping_path: Option<PsdClippingPathInfo>,
    pub layer_comps: Vec<PsdLayerComp>,
    pub thumbnail: Option<TileSurface>,
    pub icc_profile: Option<Vec<u8>>,
    pub icc_untagged: bool,
    pub caption: Option<String>,
    pub iptc_data: Option<Vec<u8>>,
    pub exif_data: Option<Vec<u8>>,
    pub xmp_metadata: Option<String>,
    pub duotone_data: Option<Vec<u8>>,
    pub global_text_engine_data: Option<TdtaNode>,
    pub linked_assets: Vec<PsdLinkedAsset>,
    pub patterns: Vec<PsdPattern>,
    pub layers: Vec<Layer>,
    pub merged_surface: Option<TileSurface>,
    pub extra_channels: Vec<PsdExtraChannel>,
}

impl PsdDocument {
    /// Flatten the decoded layer stack (including non-destructive `LayerStyles`, `Adjustment` layers,
    /// `vmsk` vector masks, `clbl` clipping modes & `fill_opacity`), or return `merged_surface` if flat.
    pub fn composite_surface(&self) -> TileSurface {
        if !self.layers.is_empty() {
            let mut scene = CanvasScene::new();
            scene.current.width = self.width;
            scene.current.height = self.height;
            scene.current.bg_color = PremulRgba::TRANSPARENT;
            scene.current.resolution_ppi = (self.resolution.h_res_ppi, self.resolution.v_res_ppi);
            scene.current.global_light_angle = self.global_light_angle as f32;
            scene.current.global_light_altitude = self.global_light_altitude as f32;
            scene.current.effects_visible = self.effects_visible;
            scene.current.guides = self.guides.clone();
            scene.current.document_paths = self.paths.clone();
            scene.current.patterns = self.patterns.clone();
            scene.current.layers = self.layers.clone();
            scene.flatten()
        } else if let Some(ref m) = self.merged_surface {
            m.clone()
        } else {
            TileSurface::new(self.width.max(1), self.height.max(1))
        }
    }

    /// Find a layer or nested child (`"Group/Child"` or `"LayerName"`) by name.
    pub fn find_layer_by_path(&self, query: &str) -> Option<&Layer> {
        let parts: Vec<&str> = query.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return None;
        }
        find_in_slice(&self.layers, &parts)
    }

    /// Resolve which layer names are marked active/selected according to GIMP's priority rule
    /// (`psd-load.c` lines 3163–3178: `1069` `selected_layer_ids` takes priority over `1024` `active_layer_index`).
    pub fn selected_layer_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if !self.selected_layer_ids.is_empty() {
            collect_selected_by_id(&self.layers, &self.selected_layer_ids, &mut names);
            if !names.is_empty() {
                return names;
            }
        }
        if let Some(idx) = self.active_layer_index {
            if let Some(l) = self.layers.get(idx as usize) {
                names.push(l.name.clone());
            }
        }
        names
    }

    /// Materialize a Smart Object layer directly from its embedded/external `lnkD`/`lnk2` source + 4-corner perspective quad!
    pub fn unpack_smart_object(&self, layer_query: &str, hint_path: &Path) -> Option<(TileSurface, i32, i32)> {
        let layer = self.find_layer_by_path(layer_query)?;
        let so = layer.psd_meta.as_ref()?.smart_object.as_ref()?;
        materialize_smart_object_layer(so, &self.linked_assets, hint_path, 0)
    }
}

fn collect_selected_by_id(layers: &[Layer], ids: &[u32], out: &mut Vec<String>) {
    for l in layers {
        if let Some(id) = l.psd_meta.as_ref().and_then(|m| m.layer_id) {
            if ids.contains(&id) {
                out.push(l.name.clone());
            }
        }
        if let LayerKind::Group { ref children, .. } = l.kind {
            collect_selected_by_id(children, ids, out);
        }
    }
}

fn find_in_slice<'a>(layers: &'a [Layer], parts: &[&str]) -> Option<&'a Layer> {
    if parts.is_empty() {
        return None;
    }
    let head = parts[0];
    if parts.len() == 1 {
        for l in layers.iter().rev() {
            if l.name == head {
                return Some(l);
            }
            if let LayerKind::Group { ref children, .. } = l.kind {
                if let Some(found) = find_in_slice(children, parts) {
                    return Some(found);
                }
            }
        }
        None
    } else {
        for l in layers.iter().rev() {
            if l.name == head {
                if let LayerKind::Group { ref children, .. } = l.kind {
                    if let Some(found) = find_in_slice(children, &parts[1..]) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
}


/// Image Resource `1005` (`PSD_RESN_INFO`, 16 bytes, `load_resource_1005`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdResolutionInfo {
    /// Horizontal resolution in pixels/inch (`Fixed16_16` `hRes / 65536.0`).
    pub h_res_ppi: f32,
    /// `1` = pixels/inch, `2` = pixels/cm.
    pub h_res_unit: u16,
    /// `1` = inches, `2` = cm, `3` = pt, `4` = picas, `5` = columns.
    pub width_unit: u16,
    /// Vertical resolution in pixels/inch (`Fixed16_16` `vRes / 65536.0`).
    pub v_res_ppi: f32,
    pub v_res_unit: u16,
    pub height_unit: u16,
}

impl Default for PsdResolutionInfo {
    fn default() -> Self {
        Self {
            h_res_ppi: 72.0,
            h_res_unit: 1,
            width_unit: 1,
            v_res_ppi: 72.0,
            v_res_unit: 1,
            height_unit: 1,
        }
    }
}

/// Image Resource `1007` (`DisplayInfo`, 14-byte records) & `1077` (`DisplayInfoNew`, 4-byte ver + 13-byte records).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdAlphaDisplayInfo {
    pub color: PremulRgba,
    pub opacity: u8,
    /// `0` = selected areas, `1` = masked areas, `2` = spot color channel (`PSDChannelKind`).
    pub kind: u8,
    pub color_space: i16,
}

/// Image Resource `1032` (`PSD_GRID_GUIDE`, `load_resource_1032`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdGuide {
    /// Guide coordinate in canvas pixels (`fLocation / 32.0` in PSD `1032`).
    pub position_px: f32,
    /// `true` = Vertical guide (`fDirection == 0`), `false` = Horizontal guide (`fDirection == 1`).
    pub vertical: bool,
}

/// Image Resource `1025` (`Working Path`) & `2000..=2998` (`Saved Paths`, `load_resource_2000`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdDocumentPath {
    pub resource_id: u16,
    pub name: String,
    pub is_working_path: bool,
    pub is_clipping_path: bool,
    pub subpaths: Vec<PsdBezierSubpath>,
}

/// Image Resource `2999` (`PSD_CLIPPING_PATH`, `load_resource_2999`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdClippingPathInfo {
    pub path_name: String,
    pub flatness: f32,
}

/// Image Resource `1065` (`PSD_LAYER_COMPS`, `load_resource_1065`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdLayerComp {
    pub name: String,
    pub comp_id: i32,
    pub captured_info: i32,
    pub comment: String,
}

/// Per-layer non-destructive PSD metadata (`lyid`, `lclr`, `clbl`, `infx`, `knko`, `lspf`, `fxrp`, `TySh`, `SoLd`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdLayerMeta {
    /// `lyid`: Unique layer tattoo ID (`load_resource_lyid`).
    pub layer_id: Option<u32>,
    /// `lclr`: Sheet color tag (`0` = None, `1` = Red, `2` = Orange, `3` = Yellow, `4` = Green, `5` = Blue, `6` = Violet, `7` = Gray).
    pub color_tag: u16,
    /// `clbl`: Blend Clipped Elements as Group (`true` default; when `false`, clipped children blend independently onto backdrop!).
    pub blend_clipped_as_group: bool,
    /// `infx`: Blend Interior Effects as Group (`false` default).
    pub blend_interior_effects: bool,
    /// `knko`: Knockout (`0` = None, `1` = Shallow, `2` = Deep).
    pub knockout: u8,
    /// `lspf`: Protection flags (`bit 0` = transparency, `bit 1` = composite/pixels, `bit 2` = position).
    pub protection_flags: u32,
    /// `fxrp`: Transform reference point `(x, y)` in canvas coordinates.
    pub reference_point: Option<(f64, f64)>,
    /// `TySh` / `tySh`: Editable Type Tool metadata + `EngineData` style runs + affine matrix.
    pub text_info: Option<PsdTextLayerInfo>,
    /// `plLd` / `SoLd` / `SoLE`: Smart Object / Placed Layer link ID + 4-corner perspective quad.
    pub smart_object: Option<PsdSmartObjectInfo>,
    /// `PtFl`: Non-destructive Pattern Fill Layer specification (`Ptrn`, `Scl `, `Angl`, `Algn`, `Lnkd`, `phase`).
    pub pattern_fill: Option<PsdPatternFillSpec>,
    /// Optional separate `-2` user pixel mask on a `PtFl` Pattern Fill Layer (kept distinct from pattern tile alpha).
    pub pattern_user_mask: Option<PatternBitmap>,
}

impl Default for PsdLayerMeta {
    fn default() -> Self {
        Self {
            layer_id: None,
            color_tag: 0,
            blend_clipped_as_group: true,
            blend_interior_effects: false,
            knockout: 0,
            protection_flags: 0,
            reference_point: None,
            text_info: None,
            smart_object: None,
            pattern_fill: None,
            pattern_user_mask: None,
        }
    }
}

pub fn load_psd_file(path: &Path) -> Result<PsdDocument, String> {
    let bytes = read_asset_bytes(path)?;
    decode_psd_bytes(&bytes, path)
}

pub fn load_psd_merged_surface(
    bytes: &[u8],
    path: &Path,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> Result<TileSurface, String> {
    let doc = decode_psd_bytes(bytes, path)?;
    let surf = doc.composite_surface();
    match (target_w, target_h) {
        (None, None) => Ok(surf),
        (Some(w), Some(h)) => Ok(crate::app::core::gimpdrawable_transform::resize_lanczos3(&surf, w.max(1), h.max(1))),
        (Some(w), None) => {
            let aspect = surf.width as f32 / surf.height.max(1) as f32;
            let th = ((w as f32 / aspect).round() as u32).max(1);
            Ok(crate::app::core::gimpdrawable_transform::resize_lanczos3(&surf, w.max(1), th))
        }
        (None, Some(h)) => {
            let aspect = surf.width as f32 / surf.height.max(1) as f32;
            let tw = ((h as f32 * aspect).round() as u32).max(1);
            Ok(crate::app::core::gimpdrawable_transform::resize_lanczos3(&surf, tw, h.max(1)))
        }
    }
}

/// Import all layers, nested groups, clipping masks, `LayerStyles` (`lrFX` / `lfx2`), Fill/Adjustment/Shape/Text/SmartObject layers,
/// document resolution (`1005`), guides (`1032`), Bezier paths (`1025`/`2000..2998`), and optional extra channels into `scene`!
pub fn import_psd_into_scene(
    scene: &mut CanvasScene,
    path: &Path,
    resize_canvas: bool,
    include_hidden: bool,
    include_extra_channels: bool,
) -> Result<Vec<String>, String> {
    let doc = load_psd_file(path)?;
    if resize_canvas {
        scene.current.width = doc.width;
        scene.current.height = doc.height;
    }
    scene.current.resolution_ppi = (doc.resolution.h_res_ppi, doc.resolution.v_res_ppi);
    scene.current.global_light_angle = doc.global_light_angle as f32;
    scene.current.global_light_altitude = doc.global_light_altitude as f32;
    scene.current.effects_visible = doc.effects_visible;
    scene.current.guides = doc.guides.clone();
    scene.current.document_paths = doc.paths.clone();
    for pat in &doc.patterns {
        scene.define_pattern(pat.clone());
    }

    let mut imported_names = Vec::new();
    let layers_to_add = if doc.layers.is_empty() {
        if let Some(merged) = doc.merged_surface {
            vec![Layer {
                name: "Background".to_string(),
                kind: LayerKind::Raster,
                surface: merged,
                x: 0,
                y: 0,
                opacity: 1.0,
                fill_opacity: 1.0,
                blend_mode: BlendMode::Normal,
                visible: true,
                is_helper: false,
                clip_to: None,
                vector_mask: None,
                styles: LayerStyles::default(),
                psd_meta: None,
                telemetry: PaintTelemetry::default(),
            }]
        } else {
            Vec::new()
        }
    } else {
        doc.layers
    };

    for l in layers_to_add {
        if !include_hidden && !l.visible {
            continue;
        }
        imported_names.push(l.name.clone());
        scene.upsert_layer(l);
    }

    if include_extra_channels {
        for (idx, ch) in doc.extra_channels.into_iter().enumerate() {
            let cname = if ch.name.is_empty() {
                format!("_psd_channel_{idx}")
            } else {
                format!("_psd_ch_{}", ch.name.replace(' ', "_"))
            };
            imported_names.push(cname.clone());
            scene.upsert_layer(Layer {
                name: cname,
                kind: LayerKind::Raster,
                surface: ch.surface,
                x: 0,
                y: 0,
                opacity: f32::from(ch.display_opacity) / 100.0,
                fill_opacity: 1.0,
                blend_mode: BlendMode::Normal,
                visible: ch.is_quick_mask,
                is_helper: true,
                clip_to: None,
                vector_mask: None,
                styles: LayerStyles::default(),
                psd_meta: None,
                telemetry: PaintTelemetry::default(),
            });
        }
    }

    Ok(imported_names)
}

