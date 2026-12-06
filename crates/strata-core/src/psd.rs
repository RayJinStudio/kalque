//! GIMP-Parity Complete Adobe Photoshop `.psd` (`version = 1`) & `.psb` (`version = 2`) Parser & Importer
//! (1-to-1 clean-room Rust reproduction of GNOME GIMP's `plug-ins/file-psd/`: `psd-load.c`, `psd-image-res-load.c`,
//! `psd-layer-res-load.c`, and `psd-util.c`).
//!
//! Full coverage across all 5 PSD/PSB sections:
//! - **Section 1 (Header)**: `8BPS` v1 (PSD) & v2 (PSB), `1`..`99` channels, `1`/`8`/`16`/`32`-bit depths, all 8 `PsdColorMode`s
//! - **Section 2 (Color Mode Data)**: Indexed 768-byte planar RGB table (with `1046` count & `1047` transparent index) & Duotone data
//! - **Section 3 (Image Resources)**:
//!   - `1005` ResolutionInfo (`Fixed16_16` PPI + units), `1006`/`1045` Pascal & UTF-16BE Alpha Channel Names, `1053` Alpha IDs
//!   - `1007` `DisplayInfo` & `1077` `DisplayInfoNew` (RGB/HSB/CMYK/Lab/Gray channel colors, opacity & spot/mask kind)
//!   - `1008` Caption, `1022` Quick Mask channel, `1024` Active Layer State, `1069` Layer Selection IDs, `1065` Layer Comps
//!   - `1025` Working Path, `2000..=2998` Named Saved Bezier Paths, `2999` Clipping Path Name & Flatness
//!   - `1028` IPTC, `1032` Grid & Guides (`fLocation / 32.0` px), `1033` BGR JPEG Thumbnail & `1036` RGB JPEG Thumbnail
//!   - `1037` Global Lighting Angle, `1049` Global Altitude, `1042` Master Effects Visible
//!   - `1039` ICC Profile bytes, `1041` ICC Untagged flag, `1058`/`1059` Exif, `1060` XMP XML
//! - **Section 4 (Layer & Mask Information)**:
//!   - Both Big-Endian (`8BIM`/`8B64`) and IBM PC Little-Endian (`MIB8`, `ibm_pc_format = true`) layer & resource blocks
//!   - Global Additional Layer Resources: `Lr16`/`Lr32`/`Layr`, `Mtrn`/`Mt16`/`Mt32`, `Txt2` (`EngineData`), `lnkD`/`lnk2`/`lnk3`/`lnkE`
//!   - Per-Layer Resources: `luni`, `lsct`/`lsdk`, `lyid`, `lclr`, `clbl`, `infx`, `knko`, `lspf`, `fxrp`, `iOpa`,
//!     `lrFX`, `lfx2`/`lfxs` (`*Multi`), `SoCo`, `GdFl`, `vmsk`/`vsms`, `vscg`, `vstk`,
//!     `TySh`/`tySh` (with `parse_tdta` `EngineData` multi-run font/size/color/align + 2x3 affine matrix reconstruction),
//!     `plLd`/`SoLd`/`SoLE` (embedded PNG/JPEG/WebP/SVG/GBR/nested-PSD & external link unpacking + 4-corner perspective warp),
//!     and all Adjustment Layers (`levl`, `curv`, `hue2`/`hue `, `blnc`, `mixr`, `expA`, `phfl`, `blwh`, `brit`, `nvrt`, `post`, `thrs`)
//! - **Section 5 (Merged Image & Extra Spot/Alpha Channels)**:
//!   - `Raw (0)`, `PackBits RLE (1)`, `ZIP (2)`, `ZIP + Horizontal Predictor (3)` (incl. 32-bit float byte unshuffling)
//!   - Photoshop/GIMP white-backdrop unblending (`(c + a - 1.0) / a`) when `has_merged_transparency` is active.

use crate::color::{cielab_to_linear_rgb, BlendMode, PremulRgba, Srgb8};
use crate::export::packbits_decode_row;
use crate::paint::PaintTelemetry;
use crate::psd_adj_vec::{
    parse_blnc_block_endian, parse_blwh_block_endian, parse_curv_block_endian,
    parse_expa_block_endian, parse_hue_block_endian, parse_levl_block_endian,
    parse_mixr_block_endian, parse_phfl_block_endian, parse_vmsk_block_endian,
    parse_vscg_block_endian, parse_vstk_block_endian, vector_mask_pixel_bbox, AdjustmentSpec,
    PsdVectorMask, PsdVectorStrokeSettings,
};
use crate::psd_fx::{
    parse_gdfl_fill_block_endian, parse_lfx2_block_endian, parse_lrfx_block_endian,
    parse_soco_fill_block_endian, render_gradient_fill_surface, GradientOverlayStyle, LayerStyles,
    StyleFill,
};
use crate::psd_smart_text::{
    materialize_smart_object_layer, parse_llnk_block, parse_lpla_block, parse_res_1005,
    parse_res_1032_guides, parse_res_1065_layer_comps, parse_res_2999_clipping_path,
    parse_res_display_info, parse_res_document_path, parse_res_thumbnail, parse_tdta,
    parse_tysh_block, read_f64_end, read_fourcc_end, read_i16_end, read_i32_end, read_u16_end,
    read_u32_end, read_u64_end, render_psd_text_layer, PsdAlphaDisplayInfo, PsdClippingPathInfo,
    PsdDocumentPath, PsdGuide, PsdLayerComp, PsdLayerMeta, PsdLinkedAsset, PsdResolutionInfo,
    TdtaNode,
};
use crate::scene::{CanvasScene, Layer, LayerKind};
use crate::tile::TileSurface;
use crate::vfs::read_asset_bytes;
use flate2::read::ZlibDecoder;
use std::io::Read;
use std::path::Path;

const MAX_CHANNELS: usize = 99;
const MAX_DIMENSION: u32 = 300_000;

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
    fn from_u16(v: u16) -> Result<Self, String> {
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

// ============================================================================
// Bounds-Checked Binary Cursor (with Big-Endian `8BIM` & Little-Endian `MIB8` support)
// ============================================================================

struct PsdCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> PsdCursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn seek(&mut self, target: usize) -> Result<(), String> {
        if target > self.buf.len() {
            return Err(format!(
                "PSD unexpected EOF seeking to {target} (len {})",
                self.buf.len()
            ));
        }
        self.pos = target;
        Ok(())
    }

    fn skip(&mut self, n: usize) -> Result<(), String> {
        let next = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "PSD offset overflow".to_string())?;
        self.seek(next)
    }

    fn read_slice(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "PSD slice overflow".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "PSD unexpected EOF reading {n} bytes at offset {} (total {})",
                self.pos,
                self.buf.len()
            ));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_fourcc(&mut self) -> Result<[u8; 4], String> {
        let s = self.read_slice(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }

    fn read_fourcc_end(&mut self, ibm_pc: bool) -> Result<[u8; 4], String> {
        let s = self.read_slice(4)?;
        Ok(read_fourcc_end(s, ibm_pc))
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn read_u16_end(&mut self, ibm_pc: bool) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(read_u16_end(s, ibm_pc))
    }

    fn read_i16_end(&mut self, ibm_pc: bool) -> Result<i16, String> {
        let s = self.read_slice(2)?;
        Ok(read_i16_end(s, ibm_pc))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u32_end(&mut self, ibm_pc: bool) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(read_u32_end(s, ibm_pc))
    }

    fn read_i32_end(&mut self, ibm_pc: bool) -> Result<i32, String> {
        let s = self.read_slice(4)?;
        Ok(read_i32_end(s, ibm_pc))
    }

    fn read_u64_end(&mut self, ibm_pc: bool) -> Result<u64, String> {
        let s = self.read_slice(8)?;
        Ok(read_u64_end(s, ibm_pc))
    }

    /// `psd_read_len`: 4-byte `u32` in PSD (`version == 1`), 8-byte `u64` in PSB (`version == 2`).
    fn read_psd_len_end(&mut self, version: u16, ibm_pc: bool) -> Result<usize, String> {
        if version == 2 {
            let v = self.read_u64_end(ibm_pc)?;
            usize::try_from(v).map_err(|_| format!("PSB 64-bit block size {v} overflows usize"))
        } else {
            Ok(self.read_u32_end(ibm_pc)? as usize)
        }
    }
}

/// Exact PSB 8-byte resource length table from GIMP `psd-layer-res-load.c` lines 294–310!
fn is_psb_8byte_resource_key(version: u16, sig: &[u8; 4], key: &[u8; 4]) -> bool {
    if sig == b"8B64" {
        return true;
    }
    if version < 2 {
        return false;
    }
    matches!(
        key,
        b"LMsk"
            | b"Lr16"
            | b"Lr32"
            | b"Layr"
            | b"Mt16"
            | b"Mt32"
            | b"Mtrn"
            | b"Alph"
            | b"FMsk"
            | b"lnk2"
            | b"lnkE"
            | b"FEid"
            | b"FXid"
            | b"PxSD"
            | b"pths"
    )
}

/// Map PSD 4-char blend mode key to `(BlendMode, is_pass_through)` (`psd-util.c` `psd_to_gimp_blend_mode`).
pub fn parse_psd_blend_key(key: &[u8; 4]) -> (BlendMode, bool) {
    match key {
        b"pass" => (BlendMode::Normal, true),
        b"norm" | b"diss" => (BlendMode::Normal, false),
        b"mul " => (BlendMode::Multiply, false),
        b"scrn" => (BlendMode::Screen, false),
        b"over" => (BlendMode::Overlay, false),
        b"sLit" => (BlendMode::SoftLight, false),
        b"hLit" => (BlendMode::HardLight, false),
        b"div " => (BlendMode::Dodge, false),
        b"idiv" => (BlendMode::Burn, false),
        b"fdiv" => (BlendMode::Divide, false),
        b"lddg" => (BlendMode::Addition, false),
        b"fsub" => (BlendMode::Subtract, false),
        b"diff" => (BlendMode::Difference, false),
        b"smud" => (BlendMode::Exclusion, false),
        b"vLit" => (BlendMode::VividLight, false),
        b"pLit" => (BlendMode::PinLight, false),
        b"lLit" => (BlendMode::LinearLight, false),
        b"lbrn" => (BlendMode::LinearBurn, false),
        b"hMix" => (BlendMode::HardMix, false),
        b"dark" | b"dkCl" => (BlendMode::Darken, false),
        b"lite" | b"lgCl" => (BlendMode::Lighten, false),
        b"hue " => (BlendMode::LchHue, false),
        b"sat " => (BlendMode::LchChroma, false),
        b"colr" => (BlendMode::LchColor, false),
        b"lum " => (BlendMode::LchLightness, false),
        _ => (BlendMode::Normal, false),
    }
}

#[derive(Default, Clone)]
struct RawMaskInfo {
    present: bool,
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    def_color: u8,
    relative_pos: bool,
    disabled: bool,
    invert: bool,
    rendered: bool,
    has_extra_real_mask: bool,
    extra_top: i32,
    extra_left: i32,
    extra_bottom: i32,
    extra_right: i32,
    extra_def_color: u8,
    extra_disabled: bool,
    extra_invert: bool,
}

struct RawLayerRecord {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    channels: Vec<(i16, usize)>,
    blend_key: [u8; 4],
    opacity: u8,
    fill_opacity: f32,
    clipping: u8,
    visible: bool,
    name: String,
    group_type: u32,
    mask: RawMaskInfo,
    legacy_styles: Option<LayerStyles>,
    modern_styles: Option<LayerStyles>,
    fill_solid: Option<PremulRgba>,
    fill_grad: Option<GradientOverlayStyle>,
    adjustment: Option<AdjustmentSpec>,
    vector_mask: Option<PsdVectorMask>,
    vec_fill: Option<StyleFill>,
    vec_stroke: Option<PsdVectorStrokeSettings>,
    meta: PsdLayerMeta,
    ibm_pc: bool,
}

struct DecodedPlane {
    id: i16,
    cols: usize,
    rows: usize,
    samples: Vec<f32>,
}

struct PaletteContext<'a> {
    table: &'a [[u8; 3]; 256],
    color_count: Option<u16>,
    transparent_index: Option<u16>,
}

// ============================================================================
// Public Entry Points
// ============================================================================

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
        (Some(w), Some(h)) => Ok(crate::warp::resize_lanczos3(&surf, w.max(1), h.max(1))),
        (Some(w), None) => {
            let aspect = surf.width as f32 / surf.height.max(1) as f32;
            let th = ((w as f32 / aspect).round() as u32).max(1);
            Ok(crate::warp::resize_lanczos3(&surf, w.max(1), th))
        }
        (None, Some(h)) => {
            let aspect = surf.width as f32 / surf.height.max(1) as f32;
            let tw = ((h as f32 * aspect).round() as u32).max(1);
            Ok(crate::warp::resize_lanczos3(&surf, tw, h.max(1)))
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

/// Full multi-section PSD / PSB decoder modeled 1-to-1 on GIMP's `load_image` (`plug-ins/file-psd/psd-load.c`).
pub fn decode_psd_bytes(bytes: &[u8], hint_path: &Path) -> Result<PsdDocument, String> {
    decode_psd_bytes_with_depth(bytes, hint_path, 0)
}

pub(crate) fn decode_psd_bytes_with_depth(
    bytes: &[u8],
    hint_path: &Path,
    recursion_depth: usize,
) -> Result<PsdDocument, String> {
    let mut cur = PsdCursor::new(bytes);

    // 1. Header Block (26 bytes, `read_header_block`)
    let sig = cur.read_fourcc()?;
    if &sig != b"8BPS" {
        return Err(format!(
            "'{}' is not a valid Photoshop PSD/PSB file (missing 8BPS)",
            hint_path.display()
        ));
    }
    let version = cur.read_u16()?;
    if version != 1 && version != 2 {
        return Err(format!(
            "Unsupported PSD version {version} in '{}'",
            hint_path.display()
        ));
    }
    cur.skip(6)?; // reserved
    let channels = cur.read_u16()?;
    let rows = cur.read_u32()?;
    let cols = cur.read_u32()?;
    let bps = cur.read_u16()?;
    let color_mode = PsdColorMode::from_u16(cur.read_u16()?)?;

    if channels == 0 || usize::from(channels) > MAX_CHANNELS {
        return Err(format!("Invalid PSD channel count {channels}"));
    }
    if rows == 0 || cols == 0 || rows > MAX_DIMENSION || cols > MAX_DIMENSION {
        return Err(format!("Invalid PSD dimensions {cols}x{rows}"));
    }
    if !matches!(bps, 1 | 8 | 16 | 32) {
        return Err(format!("Unsupported PSD bit depth {bps}"));
    }

    // 2. Color Mode Data Block (`read_color_mode_block`)
    let color_mode_len = cur.read_u32()? as usize;
    let mut indexed_palette = [[0_u8; 3]; 256];
    let mut duotone_data = None;
    if color_mode == PsdColorMode::Indexed {
        if color_mode_len < 768 {
            return Err("Corrupt Indexed PSD: color mode table < 768 bytes".to_string());
        }
        let pal = cur.read_slice(768)?;
        for i in 0..256 {
            indexed_palette[i] = [pal[i], pal[i + 256], pal[i + 512]];
        }
        if color_mode_len > 768 {
            cur.skip(color_mode_len - 768)?;
        }
    } else if color_mode == PsdColorMode::Duotone && color_mode_len > 0 {
        duotone_data = Some(cur.read_slice(color_mode_len)?.to_vec());
    } else {
        cur.skip(color_mode_len)?;
    }

    // 3. Image Resources Block (`read_image_resource_block` + `add_image_resources`)
    let img_res_len = cur.read_u32()? as usize;
    let img_res_end = cur
        .pos
        .checked_add(img_res_len)
        .ok_or_else(|| "PSD Image Resources length overflow".to_string())?;
    if img_res_end > bytes.len() {
        return Err("Truncated PSD Image Resources section".to_string());
    }
    let mut img_res = parse_image_resources(&bytes[cur.pos..img_res_end]);
    if let Some(ref cp) = img_res.clipping_path {
        for p in &mut img_res.paths {
            if p.name == cp.path_name {
                p.is_clipping_path = true;
            }
        }
    }
    cur.seek(img_res_end)?;

    let pal_ctx = PaletteContext {
        table: &indexed_palette,
        color_count: img_res.indexed_color_count,
        transparent_index: img_res.indexed_transparent_index,
    };

    // 4. Layer and Mask Information Section (`read_layer_block` + `add_layers`)
    let lmi_len = cur.read_psd_len_end(version, false)?;
    let lmi_start = cur.pos;
    let lmi_end = lmi_start
        .checked_add(lmi_len)
        .ok_or_else(|| "PSD Layer & Mask length overflow".to_string())?;
    if lmi_end > bytes.len() {
        return Err("Truncated PSD Layer & Mask section".to_string());
    }

    let mut has_merged_transparency = false;
    let mut parsed_layers: Vec<Layer> = Vec::new();
    let mut linked_assets: Vec<PsdLinkedAsset> = Vec::new();
    let mut global_text_engine_data: Option<TdtaNode> = None;
    let mut ibm_pc_format = false;

    if lmi_len > 0 {
        let layer_info_len = cur.read_psd_len_end(version, false)?;
        let layer_info_start = cur.pos;
        let padded_layer_info_len = (layer_info_len + 1) & !1;
        let after_li = (layer_info_start + padded_layer_info_len).min(lmi_end);

        // First Pass over Section 4 tail: read Global Layer Mask Info + Global Additional Layer Resources
        // (`lnkD`/`lnk2`/`lnk3`/`lnkE`, `Txt2`, `Mtrn`/`Mt16`/`Mt32`, `Lr16`/`Lr32`/`Layr`) BEFORE materializing
        // layers so Smart Objects (`SoLd`) already have `linked_assets` ready!
        let mut global_res_cursor = after_li;
        if global_res_cursor + 4 <= lmi_end {
            let gm_len = u32::from_be_bytes([
                bytes[global_res_cursor],
                bytes[global_res_cursor + 1],
                bytes[global_res_cursor + 2],
                bytes[global_res_cursor + 3],
            ]) as usize;
            global_res_cursor = (global_res_cursor + 4 + gm_len).min(lmi_end);
        }

        let mut deferred_global_layer_block: Option<(usize, usize, u16, bool)> = None;
        {
            let mut gcur = PsdCursor {
                buf: bytes,
                pos: global_res_cursor,
            };
            while gcur.pos + 12 <= lmi_end {
                let raw_sig = gcur.read_fourcc()?;
                let block_ibm = &raw_sig == b"MIB8";
                if &raw_sig != b"8BIM" && &raw_sig != b"8B64" && !block_ibm {
                    break;
                }
                if block_ibm {
                    ibm_pc_format = true;
                }
                let r_key = gcur.read_fourcc_end(block_ibm)?;
                let r_len = if is_psb_8byte_resource_key(version, &raw_sig, &r_key) {
                    if gcur.pos + 8 > lmi_end {
                        break;
                    }
                    usize::try_from(gcur.read_u64_end(block_ibm)?).unwrap_or(0)
                } else {
                    gcur.read_u32_end(block_ibm)? as usize
                };
                let r_data_start = gcur.pos;
                if r_data_start + r_len > lmi_end {
                    break;
                }
                let r_slice = &bytes[r_data_start..r_data_start + r_len];
                match &r_key {
                    b"Mtrn" | b"Mt16" | b"Mt32" => {
                        has_merged_transparency = true;
                    }
                    b"lnkD" | b"lnk2" | b"lnk3" | b"lnkE" => {
                        linked_assets.extend(parse_llnk_block(r_slice, block_ibm));
                    }
                    b"Txt2" if !r_slice.is_empty() => {
                        if let Ok(tdta) = parse_tdta(r_slice) {
                            global_text_engine_data = Some(tdta);
                        }
                    }
                    b"Lr16" | b"Lr32" | b"Layr" if layer_info_len == 0 && r_len > 0 => {
                        let eff_bps = if &r_key == b"Lr16" {
                            16
                        } else if &r_key == b"Lr32" {
                            32
                        } else {
                            bps
                        };
                        deferred_global_layer_block = Some((r_data_start, r_len, eff_bps, block_ibm));
                    }
                    _ => {}
                }
                let padded_r_len = (r_len + 3) & !3;
                let next_pos = (r_data_start + padded_r_len).min(lmi_end);
                gcur.seek(next_pos)?;
            }
        }

        // Second Pass: Decode Layer Directory & Channels (either inline `Layer Info` or deferred `Lr16`/`Lr32`/`Layr`)
        if layer_info_len > 0 {
            cur.seek(layer_info_start)?;
            let (lyrs, trans, saw_ibm) = parse_layer_info_stream(
                &mut cur,
                version,
                cols,
                rows,
                bps,
                color_mode,
                &pal_ctx,
                &linked_assets,
                hint_path,
                recursion_depth,
                false,
            )?;
            parsed_layers = lyrs;
            has_merged_transparency |= trans;
            ibm_pc_format |= saw_ibm;
        } else if let Some((g_start, _g_len, eff_bps, g_ibm)) = deferred_global_layer_block {
            cur.seek(g_start)?;
            let (lyrs, trans, saw_ibm) = parse_layer_info_stream(
                &mut cur,
                version,
                cols,
                rows,
                eff_bps,
                color_mode,
                &pal_ctx,
                &linked_assets,
                hint_path,
                recursion_depth,
                g_ibm,
            )?;
            parsed_layers = lyrs;
            has_merged_transparency |= trans;
            ibm_pc_format |= saw_ibm;
        }

        cur.seek(lmi_end)?;
    }

    // 5. Merged Image Data & Extra Spot/Alpha/QuickMask Channels (`add_merged_image`)
    let mut merged_surface = None;
    let mut extra_channels = Vec::new();
    if cur.remaining() >= 2 {
        if let Ok((merged, extras)) = parse_merged_image_section(
            &mut cur,
            version,
            cols,
            rows,
            channels,
            bps,
            color_mode,
            has_merged_transparency,
            &pal_ctx,
            &img_res,
        ) {
            merged_surface = Some(merged);
            extra_channels = extras;
        }
    }

    Ok(PsdDocument {
        version,
        ibm_pc_format,
        width: cols,
        height: rows,
        channels,
        bps,
        color_mode,
        has_merged_transparency,
        resolution: img_res.resolution,
        global_light_angle: img_res.global_light_angle,
        global_light_altitude: img_res.global_light_altitude,
        effects_visible: img_res.effects_visible,
        indexed_color_count: img_res.indexed_color_count,
        indexed_transparent_index: img_res.indexed_transparent_index,
        quick_mask_channel_id: img_res.quick_mask_channel_id,
        quick_mask_empty: img_res.quick_mask_empty,
        active_layer_index: img_res.active_layer_index,
        selected_layer_ids: img_res.selected_layer_ids,
        guides: img_res.guides,
        paths: img_res.paths,
        clipping_path: img_res.clipping_path,
        layer_comps: img_res.layer_comps,
        thumbnail: img_res.thumbnail,
        icc_profile: img_res.icc_profile,
        icc_untagged: img_res.icc_untagged,
        caption: img_res.caption,
        iptc_data: img_res.iptc_data,
        exif_data: img_res.exif_data,
        xmp_metadata: img_res.xmp_metadata,
        duotone_data,
        global_text_engine_data,
        linked_assets,
        layers: parsed_layers,
        merged_surface,
        extra_channels,
    })
}

// ============================================================================
// Section 3: Complete GIMP Image Resource Block Loader (`psd-image-res-load.c`)
// ============================================================================

struct PsdImageResources {
    resolution: PsdResolutionInfo,
    alpha_names: Vec<String>,
    alpha_ids: Vec<u32>,
    alpha_display: Vec<PsdAlphaDisplayInfo>,
    global_light_angle: i32,
    global_light_altitude: i32,
    effects_visible: bool,
    indexed_color_count: Option<u16>,
    indexed_transparent_index: Option<u16>,
    quick_mask_channel_id: Option<u16>,
    quick_mask_empty: bool,
    active_layer_index: Option<u16>,
    selected_layer_ids: Vec<u32>,
    guides: Vec<PsdGuide>,
    paths: Vec<PsdDocumentPath>,
    clipping_path: Option<PsdClippingPathInfo>,
    layer_comps: Vec<PsdLayerComp>,
    thumbnail: Option<TileSurface>,
    icc_profile: Option<Vec<u8>>,
    icc_untagged: bool,
    caption: Option<String>,
    iptc_data: Option<Vec<u8>>,
    exif_data: Option<Vec<u8>>,
    xmp_metadata: Option<String>,
}

fn parse_image_resources(res_bytes: &[u8]) -> PsdImageResources {
    let mut cur = PsdCursor::new(res_bytes);
    let mut resolution = PsdResolutionInfo::default();
    let mut pascal_names = Vec::new();
    let mut uni_names = Vec::new();
    let mut alpha_ids = Vec::new();
    let mut display_1007 = Vec::new();
    let mut display_1077 = Vec::new();
    // GIMP `psd-load.c` initializes `global_light_angle = 30` when `1037` is absent (`load_resource_1037`)
    let mut global_light_angle = 30_i32;
    let mut global_light_altitude = 30_i32;
    let mut effects_visible = true;
    let mut indexed_color_count = None;
    let mut indexed_transparent_index = None;
    let mut quick_mask_channel_id = None;
    let mut quick_mask_empty = true;
    let mut active_layer_index = None;
    let mut selected_layer_ids = Vec::new();
    let mut guides = Vec::new();
    let mut paths = Vec::new();
    let mut clipping_path = None;
    let mut layer_comps = Vec::new();
    let mut thumb_1033 = None;
    let mut thumb_1036 = None;
    let mut icc_profile = None;
    let mut icc_untagged = false;
    let mut caption = None;
    let mut iptc_data = None;
    let mut exif_data = None;
    let mut xmp_metadata = None;

    while cur.remaining() >= 10 {
        let Ok(sig) = cur.read_fourcc() else { break };
        if &sig != b"8BIM" && &sig != b"MeSa" && &sig != b"PHUT" && &sig != b"AgHg" {
            break;
        }
        let Ok(res_id) = cur.read_u16() else { break };
        let Ok(name_len) = cur.read_u8() else { break };
        let Ok(name_bytes) = cur.read_slice(name_len as usize) else {
            break;
        };
        let res_name = String::from_utf8_lossy(name_bytes).into_owned();
        if (1 + name_len as usize) % 2 != 0 && cur.skip(1).is_err() {
            break;
        }
        let Ok(data_len_u32) = cur.read_u32() else { break };
        let data_len = data_len_u32 as usize;
        let data_start = cur.pos;
        if data_start + data_len > res_bytes.len() {
            break;
        }
        let slice = &res_bytes[data_start..data_start + data_len];

        if &sig == b"8BIM" {
            match res_id {
                1005 => {
                    if let Some(r) = parse_res_1005(slice) {
                        resolution = r;
                    }
                }
                1006 => {
                    let mut sub = PsdCursor::new(slice);
                    while sub.remaining() >= 1 {
                        let Ok(slen) = sub.read_u8() else { break };
                        let Ok(sbytes) = sub.read_slice(slen as usize) else {
                            break;
                        };
                        pascal_names.push(String::from_utf8_lossy(sbytes).into_owned());
                    }
                }
                1007 => {
                    display_1007 = parse_res_display_info(slice, false);
                }
                1008 if !slice.is_empty() => {
                    let slen = (slice[0] as usize).min(slice.len() - 1);
                    caption = Some(String::from_utf8_lossy(&slice[1..1 + slen]).into_owned());
                }
                1022 if data_len >= 3 => {
                    quick_mask_channel_id = Some(u16::from_be_bytes([slice[0], slice[1]]));
                    quick_mask_empty = slice[2] != 0;
                }
                1024 if data_len >= 2 => {
                    active_layer_index = Some(u16::from_be_bytes([slice[0], slice[1]]));
                }
                1025 | 2000..=2998 => {
                    if let Some(p) = parse_res_document_path(res_id, &res_name, slice) {
                        paths.push(p);
                    }
                }
                1028 if !slice.is_empty() => {
                    iptc_data = Some(slice.to_vec());
                }
                1032 => {
                    guides = parse_res_1032_guides(slice);
                }
                1033 => {
                    thumb_1033 = parse_res_thumbnail(slice, true);
                }
                1036 => {
                    thumb_1036 = parse_res_thumbnail(slice, false);
                }
                1037 if data_len >= 4 => {
                    global_light_angle = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
                }
                1039 if !slice.is_empty() => {
                    icc_profile = Some(slice.to_vec());
                }
                1041 if data_len >= 1 => {
                    icc_untagged = slice[0] != 0;
                }
                1042 if data_len >= 1 => {
                    effects_visible = slice[0] != 0;
                }
                1045 => {
                    let mut sub = PsdCursor::new(slice);
                    while sub.remaining() >= 4 {
                        let Ok(u16_count) = sub.read_u32() else { break };
                        let cnt = u16_count as usize;
                        if sub.remaining() < cnt * 2 {
                            break;
                        }
                        let mut units = Vec::with_capacity(cnt);
                        for _ in 0..cnt {
                            if let Ok(u) = sub.read_u16() {
                                if u != 0 {
                                    units.push(u);
                                }
                            }
                        }
                        uni_names.push(String::from_utf16_lossy(&units));
                    }
                }
                1046 if data_len >= 2 => {
                    let cnt = i16::from_be_bytes([slice[0], slice[1]]);
                    if (1..=256).contains(&cnt) {
                        indexed_color_count = Some(cnt as u16);
                    }
                }
                1047 if data_len >= 2 => {
                    let tidx = i16::from_be_bytes([slice[0], slice[1]]);
                    if (0..=255).contains(&tidx) {
                        indexed_transparent_index = Some(tidx as u16);
                    }
                }
                1049 if data_len >= 4 => {
                    global_light_altitude = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
                }
                1053 if data_len >= 4 => {
                    let cnt = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]) as usize;
                    alpha_ids.clear();
                    for i in 0..cnt {
                        let off = 4 + i * 4;
                        if off + 4 <= slice.len() {
                            alpha_ids.push(u32::from_be_bytes([
                                slice[off],
                                slice[off + 1],
                                slice[off + 2],
                                slice[off + 3],
                            ]));
                        }
                    }
                }
                1058 | 1059 if !slice.is_empty() => {
                    exif_data = Some(slice.to_vec());
                }
                1060 if !slice.is_empty() => {
                    xmp_metadata = Some(String::from_utf8_lossy(slice).into_owned());
                }
                1065 => {
                    layer_comps = parse_res_1065_layer_comps(slice);
                }
                1069 if data_len >= 2 => {
                    let cnt = u16::from_be_bytes([slice[0], slice[1]]) as usize;
                    selected_layer_ids.clear();
                    for i in 0..cnt {
                        let off = 2 + i * 4;
                        if off + 4 <= slice.len() {
                            selected_layer_ids.push(u32::from_be_bytes([
                                slice[off],
                                slice[off + 1],
                                slice[off + 2],
                                slice[off + 3],
                            ]));
                        }
                    }
                }
                1077 => {
                    display_1077 = parse_res_display_info(slice, true);
                }
                2999 => {
                    clipping_path = parse_res_2999_clipping_path(slice);
                }
                _ => {}
            }
        }

        let padded_data = (data_len + 1) & !1;
        if cur
            .seek((data_start + padded_data).min(res_bytes.len()))
            .is_err()
        {
            break;
        }
    }

    PsdImageResources {
        resolution,
        alpha_names: if !uni_names.is_empty() {
            uni_names
        } else {
            pascal_names
        },
        alpha_ids,
        alpha_display: if !display_1077.is_empty() {
            display_1077
        } else {
            display_1007
        },
        global_light_angle,
        global_light_altitude,
        effects_visible,
        indexed_color_count,
        indexed_transparent_index,
        quick_mask_channel_id,
        quick_mask_empty,
        active_layer_index,
        selected_layer_ids,
        guides,
        paths,
        clipping_path,
        layer_comps,
        thumbnail: thumb_1036.or(thumb_1033),
        icc_profile,
        icc_untagged,
        caption,
        iptc_data,
        exif_data,
        xmp_metadata,
    }
}

// ============================================================================
// Section 4: Layer Info & Channel Stream Decoder (`read_layer_info` + `add_layers`)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn parse_layer_info_stream(
    cur: &mut PsdCursor<'_>,
    version: u16,
    doc_cols: u32,
    doc_rows: u32,
    bps: u16,
    color_mode: PsdColorMode,
    pal_ctx: &PaletteContext<'_>,
    linked_assets: &[PsdLinkedAsset],
    hint_path: &Path,
    recursion_depth: usize,
    initial_ibm_pc: bool,
) -> Result<(Vec<Layer>, bool, bool), String> {
    let mut stream_ibm_pc = initial_ibm_pc;
    let raw_count = cur.read_i16_end(stream_ibm_pc)?;
    if raw_count == i16::MIN {
        return Err("Invalid PSD layer count -32768".to_string());
    }
    let has_transparency = raw_count < 0;
    let num_layers = raw_count.unsigned_abs() as usize;
    if num_layers == 0 {
        return Ok((Vec::new(), has_transparency, stream_ibm_pc));
    }

    // 1. Read all Layer Directory Records
    let mut records = Vec::with_capacity(num_layers);
    for lidx in 0..num_layers {
        let top = cur.read_i32_end(stream_ibm_pc)?;
        let left = cur.read_i32_end(stream_ibm_pc)?;
        let bottom = cur.read_i32_end(stream_ibm_pc)?;
        let right = cur.read_i32_end(stream_ibm_pc)?;
        let num_ch = cur.read_u16_end(stream_ibm_pc)? as usize;
        if num_ch > MAX_CHANNELS {
            return Err(format!("Too many channels ({num_ch}) on PSD layer {lidx}"));
        }
        let mut ch_list = Vec::with_capacity(num_ch);
        for _ in 0..num_ch {
            let ch_id = cur.read_i16_end(stream_ibm_pc)?;
            let ch_len = cur.read_psd_len_end(version, stream_ibm_pc)?;
            ch_list.push((ch_id, ch_len));
        }

        let raw_mode_sig = cur.read_fourcc()?;
        let layer_ibm = if &raw_mode_sig == b"MIB8" {
            stream_ibm_pc = true;
            true
        } else if &raw_mode_sig == b"8BIM" || &raw_mode_sig == b"8B64" {
            stream_ibm_pc
        } else {
            return Err(format!(
                "Corrupt PSD layer {lidx} blend signature {raw_mode_sig:?}"
            ));
        };

        let mut blend_key = cur.read_fourcc_end(layer_ibm)?;
        let opacity = cur.read_u8()?;
        let clipping = cur.read_u8()?;
        let flags = cur.read_u8()?;
        let _filler = cur.read_u8()?;
        let extra_len = cur.read_u32_end(layer_ibm)? as usize;
        let extra_start = cur.pos;
        let extra_end = extra_start
            .checked_add(extra_len)
            .ok_or_else(|| "PSD layer extra_len overflow".to_string())?;
        if extra_end > cur.buf.len() {
            return Err(format!("Truncated extra data on PSD layer {lidx}"));
        }

        // 1a. Layer Mask Data (`block_len = 0 | 20 | 36 | ...`, `psd-load.c` lines 1145–1335)
        let mut mask = RawMaskInfo::default();
        if cur.pos + 4 <= extra_end {
            let m_len = cur.read_u32_end(layer_ibm)? as usize;
            let m_start = cur.pos;
            if m_len >= 18 && m_start + m_len <= extra_end {
                mask.present = true;
                mask.top = cur.read_i32_end(layer_ibm)?;
                mask.left = cur.read_i32_end(layer_ibm)?;
                mask.bottom = cur.read_i32_end(layer_ibm)?;
                mask.right = cur.read_i32_end(layer_ibm)?;
                mask.def_color = cur.read_u8()?;
                let m_flags = cur.read_u8()?;
                mask.relative_pos = (m_flags & 1) != 0;
                mask.disabled = (m_flags & 2) != 0;
                mask.invert = (m_flags & 4) != 0;
                mask.rendered = (m_flags & 8) != 0;
                if m_len >= 36 {
                    let real_flags = cur.read_u8()?;
                    let real_def = cur.read_u8()?;
                    let r_top = cur.read_i32_end(layer_ibm)?;
                    let r_left = cur.read_i32_end(layer_ibm)?;
                    let r_bottom = cur.read_i32_end(layer_ibm)?;
                    let r_right = cur.read_i32_end(layer_ibm)?;
                    if r_bottom > r_top && r_right > r_left {
                        mask.has_extra_real_mask = true;
                        mask.extra_top = r_top;
                        mask.extra_left = r_left;
                        mask.extra_bottom = r_bottom;
                        mask.extra_right = r_right;
                        mask.extra_def_color = real_def;
                        mask.extra_disabled = (real_flags & 2) != 0;
                        mask.extra_invert = (real_flags & 4) != 0;
                        // If primary `mask_rect` was vector-mask placeholder, promote real user mask!
                        if mask.rendered || mask.bottom <= mask.top || mask.right <= mask.left {
                            mask.top = r_top;
                            mask.left = r_left;
                            mask.bottom = r_bottom;
                            mask.right = r_right;
                            mask.def_color = real_def;
                            mask.disabled = mask.extra_disabled;
                            mask.invert = mask.extra_invert;
                        }
                    }
                }
            }
            cur.seek((m_start + m_len).min(extra_end))?;
        }

        // 1b. Layer Blending Ranges
        if cur.pos + 4 <= extra_end {
            let br_len = cur.read_u32_end(layer_ibm)? as usize;
            cur.seek((cur.pos + br_len).min(extra_end))?;
        }

        // 1c. Pascal Layer Name (padded to multiple of 4 bytes)
        let mut layer_name = format!("Layer_{lidx}");
        if cur.pos < extra_end {
            let nlen = cur.read_u8()? as usize;
            let avail = extra_end.saturating_sub(cur.pos);
            let take = nlen.min(avail);
            let nbytes = cur.read_slice(take)?;
            if !nbytes.is_empty() {
                layer_name = String::from_utf8_lossy(nbytes).into_owned();
            }
            let pad = (4 - ((1 + take) % 4)) % 4;
            cur.seek((cur.pos + pad).min(extra_end))?;
        }

        // 1d. Per-Layer Additional Resource Blocks (`psd-layer-res-load.c`)
        let mut group_type = 0_u32;
        let mut fill_opacity = 1.0_f32;
        let mut legacy_styles: Option<LayerStyles> = None;
        let mut modern_styles: Option<LayerStyles> = None;
        let mut fill_solid: Option<PremulRgba> = None;
        let mut fill_grad: Option<GradientOverlayStyle> = None;
        let mut adjustment: Option<AdjustmentSpec> = None;
        let mut vector_mask: Option<PsdVectorMask> = None;
        let mut vec_fill: Option<StyleFill> = None;
        let mut vec_stroke: Option<PsdVectorStrokeSettings> = None;
        let mut meta = PsdLayerMeta {
            protection_flags: u32::from(flags & 1),
            ..Default::default()
        };

        while cur.pos + 12 <= extra_end {
            let raw_rsig = cur.read_fourcc()?;
            let res_ibm = if &raw_rsig == b"MIB8" {
                true
            } else if &raw_rsig == b"8BIM" || &raw_rsig == b"8B64" {
                layer_ibm
            } else {
                break;
            };
            let r_key = cur.read_fourcc_end(res_ibm)?;
            let r_len = if is_psb_8byte_resource_key(version, &raw_rsig, &r_key) {
                if cur.pos + 8 > extra_end {
                    break;
                }
                usize::try_from(cur.read_u64_end(res_ibm)?).unwrap_or(0)
            } else {
                cur.read_u32_end(res_ibm)? as usize
            };
            let r_start = cur.pos;
            if r_start + r_len > extra_end {
                break;
            }
            let block_slice = &cur.buf[r_start..r_start + r_len];

            match &r_key {
                b"luni" if r_len >= 4 => {
                    let u16_count = read_u32_end(&block_slice[0..4], res_ibm) as usize;
                    let max_units = (r_len - 4) / 2;
                    let count = u16_count.min(max_units);
                    let mut units = Vec::with_capacity(count);
                    for i in 0..count {
                        let off = 4 + i * 2;
                        let u = read_u16_end(&block_slice[off..off + 2], res_ibm);
                        if u != 0 {
                            units.push(u);
                        }
                    }
                    let decoded = String::from_utf16_lossy(&units);
                    if !decoded.is_empty() {
                        layer_name = decoded;
                    }
                }
                b"lsct" | b"lsdk" if r_len >= 4 => {
                    group_type = read_u32_end(&block_slice[0..4], res_ibm);
                    if r_len >= 12 {
                        let s_sig = read_fourcc_end(&block_slice[4..8], res_ibm);
                        let s_mode = read_fourcc_end(&block_slice[8..12], res_ibm);
                        if &s_sig == b"8BIM" || &s_sig == b"8B64" {
                            blend_key = s_mode;
                        }
                    }
                }
                b"lyid" if r_len >= 4 => {
                    meta.layer_id = Some(read_u32_end(&block_slice[0..4], res_ibm));
                }
                b"lclr" if r_len >= 2 => {
                    meta.color_tag = read_u16_end(&block_slice[0..2], res_ibm);
                }
                b"clbl" if r_len >= 1 => {
                    meta.blend_clipped_as_group = block_slice[0] != 0;
                }
                b"infx" if r_len >= 1 => {
                    meta.blend_interior_effects = block_slice[0] != 0;
                }
                b"knko" if r_len >= 1 => {
                    meta.knockout = block_slice[0];
                }
                b"lspf" if r_len >= 4 => {
                    meta.protection_flags |= read_u32_end(&block_slice[0..4], res_ibm);
                }
                b"fxrp" if r_len >= 16 => {
                    let rx = read_f64_end(&block_slice[0..8], res_ibm);
                    let ry = read_f64_end(&block_slice[8..16], res_ibm);
                    meta.reference_point = Some((rx, ry));
                }
                b"iOpa" if r_len >= 1 => {
                    fill_opacity = f32::from(block_slice[0]) / 255.0;
                }
                b"lrFX" if r_len >= 4 => {
                    if let Ok(parsed) = parse_lrfx_block_endian(block_slice, res_ibm) {
                        legacy_styles = Some(parsed);
                    }
                }
                b"lfx2" | b"lfxs" if r_len >= 8 => {
                    if let Ok(parsed) = parse_lfx2_block_endian(block_slice, res_ibm) {
                        modern_styles = Some(parsed);
                    }
                }
                b"SoCo" if r_len >= 8 => {
                    if let Ok(col) = parse_soco_fill_block_endian(block_slice, res_ibm) {
                        fill_solid = Some(col);
                    }
                }
                b"GdFl" if r_len >= 8 => {
                    if let Ok(grad) = parse_gdfl_fill_block_endian(block_slice, res_ibm) {
                        fill_grad = Some(grad);
                    }
                }
                b"levl" if r_len >= 42 => {
                    if let Ok(lv) = parse_levl_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::Levels(lv));
                    }
                }
                b"curv" if r_len >= 7 => {
                    if let Ok(cv) = parse_curv_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::Curves(cv));
                    }
                }
                b"hue2" if r_len >= 16 => {
                    if let Ok(hs) = parse_hue_block_endian(block_slice, true, res_ibm) {
                        adjustment = Some(AdjustmentSpec::HueSaturation(hs));
                    }
                }
                b"hue " if r_len >= 16 => {
                    if let Ok(hs) = parse_hue_block_endian(block_slice, false, res_ibm) {
                        adjustment = Some(AdjustmentSpec::HueSaturation(hs));
                    }
                }
                b"blnc" if r_len >= 20 => {
                    if let Ok(bl) = parse_blnc_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::ColorBalance(bl));
                    }
                }
                b"mixr" if r_len >= 44 => {
                    if let Ok(mx) = parse_mixr_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::ChannelMixer(mx));
                    }
                }
                b"expA" if r_len >= 14 => {
                    if let Ok(ex) = parse_expa_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::Exposure(ex));
                    }
                }
                b"phfl" if r_len >= 12 => {
                    if let Ok(pf) = parse_phfl_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::PhotoFilter(pf));
                    }
                }
                b"blwh" if r_len >= 8 => {
                    if let Ok(bw) = parse_blwh_block_endian(block_slice, res_ibm) {
                        adjustment = Some(AdjustmentSpec::BlackWhite(bw));
                    }
                }
                b"brit" if r_len >= 6 => {
                    let b_raw = read_i16_end(&block_slice[2..4], res_ibm);
                    let c_raw = read_i16_end(&block_slice[4..6], res_ibm);
                    adjustment = Some(AdjustmentSpec::BrightnessContrast {
                        brightness: (f32::from(b_raw) / 128.0).clamp(-1.0, 1.0),
                        contrast: (f32::from(c_raw) / 128.0).clamp(-1.0, 1.0),
                    });
                }
                b"nvrt" => {
                    adjustment = Some(AdjustmentSpec::Invert);
                }
                b"post" if r_len >= 2 => {
                    let lv = read_u16_end(&block_slice[0..2], res_ibm).max(2);
                    adjustment = Some(AdjustmentSpec::Posterize { levels: lv });
                }
                b"thrs" if r_len >= 2 => {
                    let lv = read_u16_end(&block_slice[0..2], res_ibm).min(255) as u8;
                    adjustment = Some(AdjustmentSpec::Threshold { level: lv });
                }
                b"vmsk" if r_len >= 8 && vector_mask.is_none() => {
                    if let Ok(vm) = parse_vmsk_block_endian(block_slice, res_ibm) {
                        vector_mask = Some(vm);
                    }
                }
                b"vsms" if r_len >= 8 => {
                    if let Ok(vm) = parse_vmsk_block_endian(block_slice, res_ibm) {
                        vector_mask = Some(vm);
                    }
                }
                b"vscg" if r_len >= 8 => {
                    if let Ok(vf) = parse_vscg_block_endian(block_slice, res_ibm) {
                        vec_fill = Some(vf);
                    }
                }
                b"vstk" if r_len >= 4 => {
                    if let Ok(vs) = parse_vstk_block_endian(block_slice, res_ibm) {
                        vec_stroke = Some(vs);
                    }
                }
                b"TySh" if r_len >= 56 => {
                    if let Ok(ti) = parse_tysh_block(block_slice, true, res_ibm) {
                        meta.text_info = Some(ti);
                    }
                }
                b"tySh" if r_len >= 50 && meta.text_info.is_none() => {
                    if let Ok(ti) = parse_tysh_block(block_slice, false, res_ibm) {
                        meta.text_info = Some(ti);
                    }
                }
                b"SoLd" | b"SoLE" if r_len >= 12 => {
                    if let Ok(so) = parse_lpla_block(block_slice, res_ibm) {
                        meta.smart_object = Some(so);
                    }
                }
                b"plLd" if r_len >= 8 && meta.smart_object.is_none() => {
                    if let Ok(so) = parse_lpla_block(block_slice, res_ibm) {
                        meta.smart_object = Some(so);
                    }
                }
                _ => {}
            }

            // Per-layer resource blocks are padded to even (or 4-byte) alignment inside `extra_end`
            let padded_r = (r_len + 1) & !1;
            let mut next_r = (r_start + padded_r).min(extra_end);
            if next_r + 2 <= extra_end && &cur.buf[next_r..next_r + 2] == b"\0\0" {
                if next_r + 6 <= extra_end
                    && matches!(
                        &cur.buf[next_r + 2..next_r + 6],
                        b"8BIM" | b"8B64" | b"MIB8"
                    )
                {
                    next_r += 2;
                }
            }
            cur.seek(next_r)?;
        }

        cur.seek(extra_end)?;

        records.push(RawLayerRecord {
            top,
            left,
            bottom,
            right,
            channels: ch_list,
            blend_key,
            opacity,
            fill_opacity,
            clipping,
            visible: (flags & 0x02) == 0,
            name: layer_name,
            group_type,
            mask,
            legacy_styles,
            modern_styles,
            fill_solid,
            fill_grad,
            adjustment,
            vector_mask,
            vec_fill,
            vec_stroke,
            meta,
            ibm_pc: layer_ibm,
        });
    }

    // 2. Decode Channel Image Data for every layer & assemble nested Group + Clipping + Styles + Text + SmartObject hierarchy!
    let mut group_stack: Vec<Vec<(Layer, bool)>> = vec![Vec::new()];

    for rec in &records {
        // GIMP `psd-load.c` lines 3041–3055: fill/adjustment/empty layers can have `bottom - top <= 0` (e.g. `-1`)!
        let lw = (rec.right - rec.left).max(0) as usize;
        let lh = (rec.bottom - rec.top).max(0) as usize;

        let mut decoded_planes: Vec<DecodedPlane> = Vec::with_capacity(rec.channels.len());
        for &(ch_id, ch_byte_len) in &rec.channels {
            let ch_start = cur.pos;
            let ch_end = ch_start
                .checked_add(ch_byte_len)
                .ok_or_else(|| "PSD channel byte length overflow".to_string())?;
            if ch_end > cur.buf.len() {
                return Err(format!("Truncated channel {ch_id} in PSD layer '{}'", rec.name));
            }

            let (p_cols, p_rows) = if ch_id == -3 && rec.mask.has_extra_real_mask {
                let mw = (rec.mask.extra_right - rec.mask.extra_left).max(0) as usize;
                let mh = (rec.mask.extra_bottom - rec.mask.extra_top).max(0) as usize;
                (mw, mh)
            } else if ch_id == -2 || ch_id == -3 {
                let mut mw = (rec.mask.right - rec.mask.left).max(0) as usize;
                let mut mh = (rec.mask.bottom - rec.mask.top).max(0) as usize;
                // Panotools workaround from GIMP `psd-load.c` line 2714
                if (mw == 0 || mh == 0) && ch_byte_len > 2 {
                    mw = lw;
                    mh = lh;
                }
                (mw, mh)
            } else {
                (lw, lh)
            };

            if (ch_id == -3 && !rec.mask.has_extra_real_mask) || p_cols == 0 || p_rows == 0 || ch_byte_len <= 2 {
                cur.seek(ch_end)?;
                continue;
            }

            let samples = decode_channel_slice_endian(
                &cur.buf[ch_start..ch_end],
                version,
                p_cols,
                p_rows,
                bps,
                rec.ibm_pc,
            )?;
            decoded_planes.push(DecodedPlane {
                id: ch_id,
                cols: p_cols,
                rows: p_rows,
                samples,
            });
            cur.seek(ch_end)?;
        }

        // GIMP `psd-load.c` lines 3360–3365: prefer modern `lfx2` ActionDescriptor effects over legacy `lrFX`!
        let mut resolved_styles = rec
            .modern_styles
            .clone()
            .or_else(|| rec.legacy_styles.clone())
            .unwrap_or_default();

        let boxed_meta = Some(Box::new(rec.meta.clone()));

        if rec.group_type == 3 {
            group_stack.push(Vec::new());
        } else if rec.group_type == 1 || rec.group_type == 2 {
            let raw_children = if group_stack.len() > 1 {
                group_stack.pop().unwrap_or_default()
            } else {
                Vec::new()
            };
            let children = resolve_clipping_chain(raw_children);
            let (blend_mode, is_pass_through) = parse_psd_blend_key(&rec.blend_key);
            let isolated = !is_pass_through;
            let group_layer = Layer {
                name: rec.name.clone(),
                kind: LayerKind::Group { children, isolated },
                surface: TileSurface::new(1, 1),
                x: 0,
                y: 0,
                opacity: f32::from(rec.opacity) / 255.0,
                fill_opacity: rec.fill_opacity,
                blend_mode,
                visible: rec.visible,
                is_helper: false,
                clip_to: None,
                vector_mask: rec.vector_mask.clone(),
                styles: resolved_styles,
                psd_meta: boxed_meta,
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((group_layer, rec.clipping == 1));
            }
        } else if let Some(ref adj_spec) = rec.adjustment {
            let has_user_mask_plane = decoded_planes
                .iter()
                .any(|p| p.id == -2 || p.id == -3)
                && !rec.mask.disabled;
            let mask_surf = if has_user_mask_plane {
                let mut m = TileSurface::new_filled(
                    doc_cols.max(1),
                    doc_rows.max(1),
                    PremulRgba([1.0, 1.0, 1.0, 1.0]),
                );
                apply_user_layer_mask(&mut m, 0, 0, rec, &decoded_planes);
                m
            } else {
                TileSurface::new(1, 1)
            };
            let (blend_mode, _) = parse_psd_blend_key(&rec.blend_key);
            let adj_layer = Layer {
                name: rec.name.clone(),
                kind: LayerKind::Adjustment {
                    spec: adj_spec.clone(),
                },
                surface: mask_surf,
                x: 0,
                y: 0,
                opacity: f32::from(rec.opacity) / 255.0,
                fill_opacity: rec.fill_opacity,
                blend_mode,
                visible: rec.visible,
                is_helper: false,
                clip_to: None,
                vector_mask: rec.vector_mask.clone(),
                styles: resolved_styles,
                psd_meta: boxed_meta,
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((adj_layer, rec.clipping == 1));
            }
        } else if rec.vector_mask.is_some()
            && (rec.vec_fill.is_some()
                || rec.vec_stroke.is_some()
                || rec.fill_solid.is_some()
                || rec.fill_grad.is_some())
        {
            let vm = rec.vector_mask.as_ref().unwrap();
            let [vx, vy, vw, vh] = vector_mask_pixel_bbox(vm, doc_cols, doc_rows);
            let fill_enabled = rec.vec_stroke.as_ref().map_or(true, |vs| vs.fill_enabled);
            if let Some(ref vs) = rec.vec_stroke {
                if let Some(ref st) = vs.stroke {
                    resolved_styles.strokes.push(st.clone());
                }
            }
            let effective_fill_op = if fill_enabled { rec.fill_opacity } else { 0.0 };
            let mut surf = if let Some(ref vf) = rec.vec_fill {
                match vf {
                    StyleFill::Solid(col) => {
                        TileSurface::new_filled(vw.max(1) as u32, vh.max(1) as u32, *col)
                    }
                    StyleFill::Gradient {
                        stops,
                        kind,
                        angle_deg,
                        scale_pct,
                        reverse,
                        offset_pct,
                    } => render_gradient_fill_surface(
                        vw.max(1) as u32,
                        vh.max(1) as u32,
                        &GradientOverlayStyle {
                            enabled: true,
                            blend_mode: BlendMode::Normal,
                            opacity: 1.0,
                            stops: stops.clone(),
                            kind: *kind,
                            angle_deg: *angle_deg,
                            scale_pct: *scale_pct,
                            reverse: *reverse,
                            offset_pct: *offset_pct,
                        },
                    ),
                }
            } else if let Some(solid_col) = rec.fill_solid {
                TileSurface::new_filled(vw.max(1) as u32, vh.max(1) as u32, solid_col)
            } else if let Some(ref grad_spec) = rec.fill_grad {
                render_gradient_fill_surface(vw.max(1) as u32, vh.max(1) as u32, grad_spec)
            } else {
                TileSurface::new_filled(
                    vw.max(1) as u32,
                    vh.max(1) as u32,
                    PremulRgba([1.0, 1.0, 1.0, 1.0]),
                )
            };
            apply_user_layer_mask(&mut surf, vx, vy, rec, &decoded_planes);

            let (blend_mode, _) = parse_psd_blend_key(&rec.blend_key);
            let vlayer = Layer {
                name: rec.name.clone(),
                kind: LayerKind::Shape,
                surface: surf,
                x: vx,
                y: vy,
                opacity: f32::from(rec.opacity) / 255.0,
                fill_opacity: effective_fill_op,
                blend_mode,
                visible: rec.visible,
                is_helper: false,
                clip_to: None,
                vector_mask: rec.vector_mask.clone(),
                styles: resolved_styles,
                psd_meta: boxed_meta,
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((vlayer, rec.clipping == 1));
            }
        } else {
            // Raster, `SoCo`/`GdFl` Fill, `TySh` Text, or `SoLd`/`SoLE`/`plLd` Smart Object Layer!
            let (mut surf, mut final_x, mut final_y) = if let Some(solid_col) = rec.fill_solid {
                let (fx_x, fx_y, fw, fh) = resolve_fill_layer_bounds(rec, lw, lh, doc_cols, doc_rows);
                let mut s = TileSurface::new_filled(fw.max(1) as u32, fh.max(1) as u32, solid_col);
                apply_user_layer_mask(&mut s, fx_x, fx_y, rec, &decoded_planes);
                (s, fx_x, fx_y)
            } else if let Some(ref grad_spec) = rec.fill_grad {
                let (fx_x, fx_y, fw, fh) = resolve_fill_layer_bounds(rec, lw, lh, doc_cols, doc_rows);
                let mut s = render_gradient_fill_surface(fw.max(1) as u32, fh.max(1) as u32, grad_spec);
                apply_user_layer_mask(&mut s, fx_x, fx_y, rec, &decoded_planes);
                (s, fx_x, fx_y)
            } else if lw == 0 || lh == 0 {
                (TileSurface::new(1, 1), rec.left, rec.top)
            } else {
                (
                    assemble_layer_surface(rec, lw, lh, bps, color_mode, pal_ctx, &decoded_planes),
                    rec.left,
                    rec.top,
                )
            };

            let mut kind = LayerKind::Raster;

            // 1:1 with GIMP `get_linked_layer` (`psd-load.c` lines 3075–3081 & 4607–4773) + embedded Smart Object unpacking:
            // If `smart_object` is present and the PSD layer has no pre-cached raster pixels, materialize & warp the linked asset!
            if let Some(ref so_info) = rec.meta.smart_object {
                if surf.allocated_tile_count() == 0 {
                    if let Some((mut so_surf, sx, sy)) =
                        materialize_smart_object_layer(so_info, linked_assets, hint_path, recursion_depth)
                    {
                        apply_user_layer_mask(&mut so_surf, sx, sy, rec, &decoded_planes);
                        surf = so_surf;
                        final_x = sx;
                        final_y = sy;
                    }
                }
            }

            // 1:1 with GIMP `get_text_layer` (`psd-load.c` lines 3082–3085 & 4479–4604):
            // Attach editable `LayerKind::Text`, and if no pre-rendered glyph bitmap is stored in channels, synthesize styled text!
            if let Some(ref tinfo) = rec.meta.text_info {
                let font_size = tinfo.primary_font_size_px();
                let line_cnt = tinfo.text.lines().count().max(1);
                kind = LayerKind::Text {
                    text: tinfo.text.clone(),
                    lines: line_cnt,
                    font_size,
                };
                if surf.allocated_tile_count() == 0 && !tinfo.text.is_empty() {
                    let (mut tsurf, tx_px, ty_px, tlines) = render_psd_text_layer(tinfo);
                    apply_user_layer_mask(&mut tsurf, tx_px, ty_px, rec, &decoded_planes);
                    surf = tsurf;
                    final_x = tx_px;
                    final_y = ty_px;
                    kind = LayerKind::Text {
                        text: tinfo.text.clone(),
                        lines: tlines.max(1),
                        font_size,
                    };
                }
            }

            let (blend_mode, _) = parse_psd_blend_key(&rec.blend_key);
            let layer = Layer {
                name: rec.name.clone(),
                kind,
                surface: surf,
                x: final_x,
                y: final_y,
                opacity: f32::from(rec.opacity) / 255.0,
                fill_opacity: rec.fill_opacity,
                blend_mode,
                visible: rec.visible,
                is_helper: false,
                clip_to: None,
                vector_mask: rec.vector_mask.clone(),
                styles: resolved_styles,
                psd_meta: boxed_meta,
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((layer, rec.clipping == 1));
            }
        }
    }

    // Flush any unclosed trailing group frames gracefully
    while group_stack.len() > 1 {
        let orphan = resolve_clipping_chain(group_stack.pop().unwrap_or_default());
        if let Some(parent) = group_stack.last_mut() {
            for l in orphan {
                parent.push((l, false));
            }
        }
    }

    let root_layers = resolve_clipping_chain(group_stack.pop().unwrap_or_default());
    Ok((root_layers, has_transparency, stream_ibm_pc))
}

fn resolve_fill_layer_bounds(
    rec: &RawLayerRecord,
    lw: usize,
    lh: usize,
    doc_cols: u32,
    doc_rows: u32,
) -> (i32, i32, usize, usize) {
    if lw > 0 && lh > 0 {
        (rec.left, rec.top, lw, lh)
    } else if rec.mask.present && rec.mask.right > rec.mask.left && rec.mask.bottom > rec.mask.top {
        (
            rec.mask.left,
            rec.mask.top,
            (rec.mask.right - rec.mask.left) as usize,
            (rec.mask.bottom - rec.mask.top) as usize,
        )
    } else {
        (0, 0, doc_cols.max(1) as usize, doc_rows.max(1) as usize)
    }
}

/// Link contiguous `clipping == 1` layers to their non-clipped base layer (`clip_to = Some(base.name)`).
fn resolve_clipping_chain(items: Vec<(Layer, bool)>) -> Vec<Layer> {
    let mut out: Vec<Layer> = Vec::with_capacity(items.len());
    let mut current_base_name: Option<String> = None;

    for (mut layer, is_clipped) in items {
        if !is_clipped {
            if layer.name.is_empty() {
                layer.name = format!("layer_{}", out.len());
            }
            current_base_name = Some(layer.name.clone());
            layer.clip_to = None;
        } else if let Some(ref bname) = current_base_name {
            layer.clip_to = Some(bname.clone());
        }
        out.push(layer);
    }
    out
}

// ============================================================================
// Single-Channel Decompressor (`RAW`, `RLE`, `ZIP`, `ZIP_PRED`, Big & Little Endian)
// ============================================================================

fn decode_channel_slice_endian(
    slice: &[u8],
    version: u16,
    cols: usize,
    rows: usize,
    bps: u16,
    ibm_pc: bool,
) -> Result<Vec<f32>, String> {
    if slice.len() < 2 {
        return Err("PSD channel data shorter than 2-byte compression header".to_string());
    }
    // GIMP `psd-load.c` lines 2762–2765: `comp_mode` honors `ibm_pc_format`!
    let comp_mode = read_u16_end(&slice[0..2], ibm_pc);
    let payload = &slice[2..];
    let row_bytes = if bps == 1 {
        cols.div_ceil(8)
    } else {
        cols.checked_mul((bps as usize) / 8)
            .ok_or_else(|| "PSD row byte overflow".to_string())?
    };
    let raw_total = row_bytes
        .checked_mul(rows)
        .ok_or_else(|| "PSD channel allocation overflow".to_string())?;

    let mut raw_bytes = match comp_mode {
        0 => {
            if payload.len() < raw_total {
                let mut padded = vec![0_u8; raw_total];
                padded[..payload.len()].copy_from_slice(payload);
                padded
            } else {
                payload[..raw_total].to_vec()
            }
        }
        1 => {
            let count_sz = if version == 2 { 4 } else { 2 };
            let header_bytes = rows * count_sz;
            if payload.len() < header_bytes {
                return Err("Truncated PSD PackBits RLE row table".to_string());
            }
            let mut row_lens = Vec::with_capacity(rows);
            for r in 0..rows {
                let off = r * count_sz;
                // GIMP `read_RLE_channel` lines 2000–2007: RLE row lengths also honor `ibm_pc_format`!
                let rlen = if count_sz == 4 {
                    read_u32_end(&payload[off..off + 4], ibm_pc) as usize
                } else {
                    read_u16_end(&payload[off..off + 2], ibm_pc) as usize
                };
                row_lens.push(rlen);
            }
            let mut out = Vec::with_capacity(raw_total);
            let mut data_off = header_bytes;
            for rlen in row_lens {
                let end = (data_off + rlen).min(payload.len());
                let mut decoded_row = packbits_decode_row(&payload[data_off..end], row_bytes)?;
                decoded_row.resize(row_bytes, 0);
                out.extend_from_slice(&decoded_row);
                data_off = end;
            }
            out
        }
        2 | 3 => {
            let mut decoder = ZlibDecoder::new(payload);
            let mut out = Vec::with_capacity(raw_total);
            decoder
                .read_to_end(&mut out)
                .map_err(|e| format!("PSD Zlib inflate failed: {e}"))?;
            out.resize(raw_total, 0);
            out
        }
        other => return Err(format!("Unsupported PSD channel compression mode {other}")),
    };

    let npix = cols * rows;
    let mut out_f32 = Vec::with_capacity(npix);
    match bps {
        1 => {
            for r in 0..rows {
                let row_slice = &raw_bytes[r * row_bytes..(r + 1) * row_bytes];
                for c in 0..cols {
                    let byte = row_slice[c / 8];
                    let mask = 0x80_u8 >> (c & 7);
                    out_f32.push(if (byte & mask) != 0 { 0.0 } else { 1.0 });
                }
            }
        }
        8 => {
            if comp_mode == 3 {
                for r in 0..rows {
                    let base = r * cols;
                    for c in 1..cols {
                        raw_bytes[base + c] =
                            raw_bytes[base + c].wrapping_add(raw_bytes[base + c - 1]);
                    }
                }
            }
            for &b in &raw_bytes[..npix] {
                out_f32.push(f32::from(b) / 255.0);
            }
        }
        16 => {
            let mut u16_buf = Vec::with_capacity(npix);
            for chunk in raw_bytes.chunks_exact(2).take(npix) {
                u16_buf.push(u16::from_be_bytes([chunk[0], chunk[1]]));
            }
            if comp_mode == 3 {
                for r in 0..rows {
                    let base = r * cols;
                    for c in 1..cols {
                        u16_buf[base + c] = u16_buf[base + c].wrapping_add(u16_buf[base + c - 1]);
                    }
                }
            }
            for v in u16_buf {
                out_f32.push(f32::from(v) / 65535.0);
            }
        }
        32 => {
            let unshuffled = if comp_mode == 3 {
                decode_32bit_predictor_bytes(&mut raw_bytes, rows, cols)
            } else {
                raw_bytes
            };
            for chunk in unshuffled.chunks_exact(4).take(npix) {
                out_f32.push(f32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        _ => return Err(format!("Unsupported bit depth {bps}")),
    }

    Ok(out_f32)
}

fn decode_32bit_predictor_bytes(src: &mut [u8], rows: usize, cols: usize) -> Vec<u8> {
    let rowsize = cols * 4;
    for r in 0..rows {
        let offset = r * rowsize;
        for j in 0..rowsize.saturating_sub(1) {
            let pos = offset + j;
            src[pos + 1] = src[pos + 1].wrapping_add(src[pos]);
        }
    }
    let mut dst = Vec::with_capacity(rows * rowsize);
    for r in 0..rows {
        let row_off = r * rowsize;
        for c in 0..cols {
            dst.push(src[row_off + c]);
            dst.push(src[row_off + cols + c]);
            dst.push(src[row_off + cols * 2 + c]);
            dst.push(src[row_off + cols * 3 + c]);
        }
    }
    dst
}

// ============================================================================
// Multi-Channel Pixel & User Layer Mask Assembler (`psd-load.c` lines 2843–3355)
// ============================================================================

fn apply_user_layer_mask(
    surf: &mut TileSurface,
    layer_x: i32,
    layer_y: i32,
    rec: &RawLayerRecord,
    planes: &[DecodedPlane],
) {
    // GIMP `psd-load.c` lines 2847–2860: when both a vector mask and a real user mask (`-3`) are present,
    // prefer `-3` (`PSD_CHANNEL_EXTRA_MASK`) if decoded, otherwise `-2` (`PSD_CHANNEL_MASK`).
    let (mp, m_left, m_top, m_def, m_disabled, m_invert) = if rec.mask.has_extra_real_mask {
        if let Some(p3) = planes.iter().find(|p| p.id == -3) {
            (
                p3,
                rec.mask.extra_left,
                rec.mask.extra_top,
                rec.mask.extra_def_color,
                rec.mask.extra_disabled,
                rec.mask.extra_invert,
            )
        } else if let Some(p2) = planes.iter().find(|p| p.id == -2) {
            (
                p2,
                rec.mask.left,
                rec.mask.top,
                rec.mask.def_color,
                rec.mask.disabled,
                rec.mask.invert,
            )
        } else {
            return;
        }
    } else if let Some(p2) = planes.iter().find(|p| p.id == -2) {
        (
            p2,
            rec.mask.left,
            rec.mask.top,
            rec.mask.def_color,
            rec.mask.disabled,
            rec.mask.invert,
        )
    } else {
        return;
    };

    if m_disabled {
        return;
    }
    let lm_x = if rec.mask.relative_pos {
        m_left
    } else {
        m_left - layer_x
    };
    let lm_y = if rec.mask.relative_pos {
        m_top
    } else {
        m_top - layer_y
    };
    let lm_w = mp.cols as i32;
    let lm_h = mp.rows as i32;
    let def_val = f32::from(m_def) / 255.0;
    let lw = surf.width as i32;
    let lh = surf.height as i32;

    let mut masked = TileSurface::new(surf.width, surf.height);
    for y in 0..lh {
        for x in 0..lw {
            let px = surf.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            let mx = x - lm_x;
            let my = y - lm_y;
            let mut m_val = if mx >= 0 && my >= 0 && mx < lm_w && my < lm_h {
                mp.samples[(my as usize) * mp.cols + (mx as usize)].clamp(0.0, 1.0)
            } else {
                def_val
            };
            if m_invert {
                m_val = 1.0 - m_val;
            }
            if m_val > 1e-6 {
                masked.set(x, y, px.scale_alpha(m_val));
            }
        }
    }
    *surf = masked;
}

fn assemble_layer_surface(
    rec: &RawLayerRecord,
    lw: usize,
    lh: usize,
    bps: u16,
    color_mode: PsdColorMode,
    pal_ctx: &PaletteContext<'_>,
    planes: &[DecodedPlane],
) -> TileSurface {
    let base_channels = color_mode.base_channel_count();
    let mut color_planes: Vec<&[f32]> = Vec::new();
    let mut extra_planes: Vec<&[f32]> = Vec::new();
    let mut alpha_plane: Option<&[f32]> = None;

    // GIMP `psd-load.c` lines 2844–2926: re-hash channels in record order (handles extra layer channels `#8411` / `#11131`)!
    for p in planes {
        if p.cols != lw || p.rows != lh {
            continue;
        }
        if p.id == -2 || p.id == -3 {
            continue;
        } else if p.id == -1 {
            alpha_plane = Some(p.samples.as_slice());
        } else if color_planes.len() < base_channels {
            color_planes.push(p.samples.as_slice());
        } else {
            extra_planes.push(p.samples.as_slice());
        }
    }
    if alpha_plane.is_none() && !extra_planes.is_empty() {
        // GIMP line 2924: when no `-1` alpha channel exists, use the extra channel as alpha!
        alpha_plane = extra_planes.last().copied();
    }

    let mut surf = assemble_channels_to_surface(
        lw,
        lh,
        bps,
        color_mode,
        pal_ctx,
        &color_planes,
        alpha_plane,
        false,
    );

    apply_user_layer_mask(&mut surf, rec.left, rec.top, rec, planes);
    surf
}

#[allow(clippy::too_many_arguments)]
fn assemble_channels_to_surface(
    w: usize,
    h: usize,
    bps: u16,
    color_mode: PsdColorMode,
    pal_ctx: &PaletteContext<'_>,
    color_planes: &[&[f32]],
    alpha_plane: Option<&[f32]>,
    unblend_white_merged_transparency: bool,
) -> TileSurface {
    let mut surf = TileSurface::new(w.max(1) as u32, h.max(1) as u32);
    if color_planes.is_empty() && alpha_plane.is_none() {
        return surf;
    }

    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let mut a = alpha_plane.map_or(1.0, |ap| ap[idx].clamp(0.0, 1.0));
            if a <= 1e-6 {
                continue;
            }

            let px = match color_mode {
                PsdColorMode::Bitmap | PsdColorMode::Grayscale | PsdColorMode::Duotone => {
                    let mut g = color_planes.first().map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    if unblend_white_merged_transparency && a < 1.0 - 1e-5 {
                        g = ((g + a - 1.0) / a).clamp(0.0, 1.0);
                    }
                    if bps == 32 {
                        PremulRgba::from_straight_linear(g, g, g, a)
                    } else {
                        PremulRgba::from_perceptual_srgba(g, g, g, a)
                    }
                }
                PsdColorMode::Indexed => {
                    let p_idx = color_planes
                        .first()
                        .map_or(0, |p| (p[idx] * 255.0 + 0.5).clamp(0.0, 255.0) as usize);
                    // Image Resource `1047`: Indexed transparent palette index!
                    if pal_ctx.transparent_index.is_some_and(|ti| usize::from(ti) == p_idx) {
                        a = 0.0;
                    }
                    if a <= 1e-6 {
                        continue;
                    }
                    let max_idx = pal_ctx.color_count.map_or(256, usize::from).max(1) - 1;
                    let [r8, g8, b8] = pal_ctx.table[p_idx.min(max_idx)];
                    PremulRgba::from_perceptual_srgba(
                        f32::from(r8) / 255.0,
                        f32::from(g8) / 255.0,
                        f32::from(b8) / 255.0,
                        a,
                    )
                }
                PsdColorMode::Rgb => {
                    let mut r = color_planes.first().map_or(0.0, |p| p[idx]).clamp(0.0, 1.0);
                    let mut g = color_planes.get(1).map_or(r, |p| p[idx]).clamp(0.0, 1.0);
                    let mut b = color_planes.get(2).map_or(g, |p| p[idx]).clamp(0.0, 1.0);
                    // GIMP `psd-load.c` lines 5520–5546: unblend white background on Section 5 merged transparency!
                    if unblend_white_merged_transparency && a < 1.0 - 1e-5 {
                        r = ((r + a - 1.0) / a).clamp(0.0, 1.0);
                        g = ((g + a - 1.0) / a).clamp(0.0, 1.0);
                        b = ((b + a - 1.0) / a).clamp(0.0, 1.0);
                    }
                    if bps == 32 {
                        PremulRgba::from_straight_linear(r, g, b, a)
                    } else {
                        PremulRgba::from_perceptual_srgba(r, g, b, a)
                    }
                }
                PsdColorMode::Cmyk => {
                    let c_white = color_planes.first().map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let m_white = color_planes.get(1).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let y_white = color_planes.get(2).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let k_white = color_planes.get(3).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let mut r_p = c_white * k_white;
                    let mut g_p = m_white * k_white;
                    let mut b_p = y_white * k_white;
                    if unblend_white_merged_transparency && a < 1.0 - 1e-5 {
                        r_p = ((r_p + a - 1.0) / a).clamp(0.0, 1.0);
                        g_p = ((g_p + a - 1.0) / a).clamp(0.0, 1.0);
                        b_p = ((b_p + a - 1.0) / a).clamp(0.0, 1.0);
                    }
                    PremulRgba::from_perceptual_srgba(r_p, g_p, b_p, a)
                }
                PsdColorMode::Lab => {
                    let l_norm = color_planes.first().map_or(0.0, |p| p[idx].clamp(0.0, 1.0));
                    let a_norm = color_planes.get(1).map_or(0.5, |p| p[idx].clamp(0.0, 1.0));
                    let b_norm = color_planes.get(2).map_or(0.5, |p| p[idx].clamp(0.0, 1.0));
                    let center = if bps == 16 {
                        32768.0 / 65535.0
                    } else {
                        128.0 / 255.0
                    };
                    let scale = if bps == 16 { 65535.0 / 256.0 } else { 255.0 };
                    let l_star = l_norm * 100.0;
                    let a_star = (a_norm - center) * scale;
                    let b_star = (b_norm - center) * scale;
                    let [rl, gl, bl] = cielab_to_linear_rgb([l_star, a_star, b_star]);
                    PremulRgba::from_straight_linear(
                        rl.clamp(0.0, 1.0),
                        gl.clamp(0.0, 1.0),
                        bl.clamp(0.0, 1.0),
                        a,
                    )
                }
                PsdColorMode::Multichannel => match color_planes.len() {
                    0 => PremulRgba::TRANSPARENT,
                    1 => {
                        let v = color_planes[0][idx].clamp(0.0, 1.0);
                        PremulRgba::from_perceptual_srgba(v, v, v, a)
                    }
                    2 => {
                        let c0 = color_planes[0][idx].clamp(0.0, 1.0);
                        let c1 = color_planes[1][idx].clamp(0.0, 1.0);
                        PremulRgba::from_perceptual_srgba(c0, c1, 1.0, a)
                    }
                    _ => {
                        let c0 = color_planes[0][idx].clamp(0.0, 1.0);
                        let c1 = color_planes[1][idx].clamp(0.0, 1.0);
                        let c2 = color_planes[2][idx].clamp(0.0, 1.0);
                        let k = color_planes.get(3).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                        PremulRgba::from_perceptual_srgba(c0 * k, c1 * k, c2 * k, a)
                    }
                },
            };

            if px.0[3] > 1e-6 {
                surf.set(x as i32, y as i32, px);
            }
        }
    }

    surf
}

// ============================================================================
// Section 5: Merged Image Data & Extra Spot/Alpha Channels (`add_merged_image`)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn parse_merged_image_section(
    cur: &mut PsdCursor<'_>,
    version: u16,
    cols: u32,
    rows: u32,
    total_channels_u16: u16,
    bps: u16,
    color_mode: PsdColorMode,
    has_merged_transparency: bool,
    pal_ctx: &PaletteContext<'_>,
    img_res: &PsdImageResources,
) -> Result<(TileSurface, Vec<PsdExtraChannel>), String> {
    let comp_mode = cur.read_u16()?;
    let w = cols as usize;
    let h = rows as usize;
    let total_ch = total_channels_u16 as usize;
    let row_bytes = if bps == 1 {
        w.div_ceil(8)
    } else {
        w * ((bps as usize) / 8)
    };
    let plane_raw_bytes = row_bytes * h;

    let mut all_planes: Vec<Vec<f32>> = Vec::with_capacity(total_ch);

    match comp_mode {
        0 => {
            for _ in 0..total_ch {
                let avail = cur.remaining().min(plane_raw_bytes);
                let mut fake = Vec::with_capacity(2 + avail);
                fake.extend_from_slice(&0_u16.to_be_bytes());
                fake.extend_from_slice(cur.read_slice(avail)?);
                all_planes.push(decode_channel_slice_endian(&fake, version, w, h, bps, false)?);
            }
        }
        1 => {
            let count_sz = if version == 2 { 4 } else { 2 };
            let mut ch_row_lens: Vec<Vec<usize>> = Vec::with_capacity(total_ch);
            for _ in 0..total_ch {
                let mut lens = Vec::with_capacity(h);
                for _ in 0..h {
                    let rlen = if count_sz == 4 {
                        cur.read_u32()? as usize
                    } else {
                        cur.read_u16()? as usize
                    };
                    lens.push(rlen);
                }
                ch_row_lens.push(lens);
            }

            for lens in ch_row_lens {
                let mut raw_plane = Vec::with_capacity(plane_raw_bytes);
                for rlen in lens {
                    let take = cur.remaining().min(rlen);
                    let enc = cur.read_slice(take)?;
                    let mut dec = packbits_decode_row(enc, row_bytes)?;
                    dec.resize(row_bytes, 0);
                    raw_plane.extend_from_slice(&dec);
                }
                let mut fake = Vec::with_capacity(2 + raw_plane.len());
                fake.extend_from_slice(&0_u16.to_be_bytes());
                fake.extend_from_slice(&raw_plane);
                all_planes.push(decode_channel_slice_endian(&fake, version, w, h, bps, false)?);
            }
        }
        2 | 3 => {
            let zbytes = cur.read_slice(cur.remaining())?;
            let mut zdec = ZlibDecoder::new(zbytes);
            let mut inflated = Vec::with_capacity(total_ch * plane_raw_bytes);
            zdec.read_to_end(&mut inflated)
                .map_err(|e| format!("Merged PSD Zlib inflate failed: {e}"))?;
            inflated.resize(total_ch * plane_raw_bytes, 0);

            for c in 0..total_ch {
                let mut chunk = inflated[c * plane_raw_bytes..(c + 1) * plane_raw_bytes].to_vec();
                let npix = w * h;
                let mut fplane = Vec::with_capacity(npix);
                match bps {
                    8 => {
                        if comp_mode == 3 {
                            for r in 0..h {
                                let base = r * w;
                                for x in 1..w {
                                    chunk[base + x] =
                                        chunk[base + x].wrapping_add(chunk[base + x - 1]);
                                }
                            }
                        }
                        for &b in &chunk[..npix] {
                            fplane.push(f32::from(b) / 255.0);
                        }
                    }
                    16 => {
                        let mut u16s: Vec<u16> = chunk
                            .chunks_exact(2)
                            .take(npix)
                            .map(|p| u16::from_be_bytes([p[0], p[1]]))
                            .collect();
                        if comp_mode == 3 {
                            for r in 0..h {
                                let base = r * w;
                                for x in 1..w {
                                    u16s[base + x] =
                                        u16s[base + x].wrapping_add(u16s[base + x - 1]);
                                }
                            }
                        }
                        for v in u16s {
                            fplane.push(f32::from(v) / 65535.0);
                        }
                    }
                    32 => {
                        let unshuf = if comp_mode == 3 {
                            decode_32bit_predictor_bytes(&mut chunk, h, w)
                        } else {
                            chunk
                        };
                        for p in unshuf.chunks_exact(4).take(npix) {
                            fplane.push(f32::from_be_bytes([p[0], p[1], p[2], p[3]]));
                        }
                    }
                    _ => {
                        let mut fake = Vec::with_capacity(2 + chunk.len());
                        fake.extend_from_slice(&0_u16.to_be_bytes());
                        fake.extend_from_slice(&chunk);
                        fplane = decode_channel_slice_endian(&fake, version, w, h, bps, false)?;
                    }
                }
                all_planes.push(fplane);
            }
        }
        other => return Err(format!("Unsupported PSD merged compression mode {other}")),
    }

    let base_count = color_mode.base_channel_count().min(all_planes.len());
    let color_refs: Vec<&[f32]> = all_planes[..base_count].iter().map(Vec::as_slice).collect();

    let first_name_is_trans = img_res
        .alpha_names
        .first()
        .is_some_and(|n| n.eq_ignore_ascii_case("Transparency"));
    let has_alpha_ch =
        all_planes.len() > base_count && (has_merged_transparency || first_name_is_trans);

    let (alpha_ref, extra_start_idx, res_offset) = if has_alpha_ch {
        (
            Some(all_planes[base_count].as_slice()),
            base_count + 1,
            usize::from(has_merged_transparency || first_name_is_trans),
        )
    } else {
        (None, base_count, 0)
    };

    let merged_surf = assemble_channels_to_surface(
        w,
        h,
        bps,
        color_mode,
        pal_ctx,
        &color_refs,
        alpha_ref,
        has_merged_transparency,
    );

    // GIMP `add_merged_image` lines 5574–5660: Multichannel mode also exposes channel 0..N as named channels when `alpha_id`s exist!
    let (extra_plane_slice, ch_base_idx) =
        if color_mode == PsdColorMode::Multichannel && !img_res.alpha_ids.is_empty() {
            let take = img_res.alpha_ids.len().min(all_planes.len());
            (&all_planes[..take], 0_usize)
        } else {
            (&all_planes[extra_start_idx..], extra_start_idx)
        };

    let default_red = Srgb8([255, 0, 0, 255]).to_premul_linear();
    let mut extras = Vec::new();
    for (k, extra_plane) in extra_plane_slice.iter().enumerate() {
        let abs_ch_idx = ch_base_idx + k;
        let is_quick_mask = img_res
            .quick_mask_channel_id
            .is_some_and(|qid| usize::from(qid) == abs_ch_idx);

        // Name resolution matching GIMP `psd-load.c` lines 5606–5624
        let ch_name = if is_quick_mask {
            "Quick Mask".to_string()
        } else {
            img_res
                .alpha_names
                .get(k + res_offset)
                .or_else(|| {
                    if res_offset > 0 && img_res.alpha_names.len() == extra_plane_slice.len() {
                        img_res.alpha_names.get(k)
                    } else {
                        None
                    }
                })
                .cloned()
                .unwrap_or_else(|| format!("Alpha {}", k + 1))
        };

        let channel_id = img_res
            .alpha_ids
            .get(k + res_offset)
            .or_else(|| {
                if res_offset > 0 && img_res.alpha_ids.len() == extra_plane_slice.len() {
                    img_res.alpha_ids.get(k)
                } else {
                    None
                }
            })
            .copied();

        let disp_opt = img_res
            .alpha_display
            .get(k + res_offset)
            .or_else(|| {
                if res_offset > 0 && img_res.alpha_display.len() == extra_plane_slice.len() {
                    img_res.alpha_display.get(k)
                } else {
                    None
                }
            })
            .copied();

        let (display_color, display_opacity, kind) = if let Some(d) = disp_opt {
            (d.color, d.opacity, d.kind)
        } else {
            (default_red, 50, 1)
        };

        let [tr, tg, tb, _] = if disp_opt.is_some() {
            display_color.to_perceptual_srgba()
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };

        let mut ch_surf = TileSurface::new(cols, rows);
        for y in 0..h {
            for x in 0..w {
                let mut v = extra_plane[y * w + x].clamp(0.0, 1.0);
                // In PSD spot channels (`kind == 2`), `0` is 100% ink and `255` (`1.0`) is 0% ink in DisplayInfo!
                if disp_opt.is_some_and(|d| d.kind == 2) {
                    v = 1.0 - v;
                }
                if v > 1e-6 {
                    ch_surf.set(
                        x as i32,
                        y as i32,
                        PremulRgba::from_perceptual_srgba(tr, tg, tb, v),
                    );
                }
            }
        }

        extras.push(PsdExtraChannel {
            name: ch_name,
            channel_id,
            display_color,
            display_opacity,
            kind,
            is_quick_mask,
            surface: ch_surf,
        });
    }

    Ok((merged_surf, extras))
}
