//! GIMP-parity Multi-Channel Adobe Photoshop `.psd` (`version = 1`) & `.psb` (`version = 2`) Layer Parser & Importer
//! (clean-room Rust implementation modeled 1-to-1 on GIMP's `plug-ins/file-psd/psd-load.c`, `psd-layer-res-load.c`,
//! `psd-image-res-load.c`, and `psd-util.c`).
//!
//! Supported PSD/PSB capabilities:
//! - File formats: PSD v1 (32-bit block/2-byte RLE lengths) & PSB v2 Large Document Format (64-bit block/4-byte RLE lengths)
//! - Bit depths (`bps`): `1`-bit (`PSD_BITMAP`), `8`-bit, `16`-bit (`Lr16` & inline), and `32`-bit IEEE-754 HDR float (`Lr32` & inline)
//! - All 8 `PSDColorMode`s: `Bitmap (0)`, `Grayscale (1)`, `Indexed (2)`, `RGB (3)`, `CMYK (4)` (white-zero ink),
//!   `Multichannel (7)`, `Duotone (8)`, and `CIE L*a*b* (9)`
//! - All 4 `PSDCompressMode`s: `Raw (0)`, `PackBits RLE (1)`, `ZIP (2)`, and `ZIP with Horizontal Predictor (3)`
//!   (including 8-bit delta, 16-bit big-endian delta, and GIMP's 4-way byte-shuffled `decode_32_bit_predictor`)
//! - Full Layer Hierarchy, Layer Styles & Fill Layers:
//!   - `luni` UTF-16BE Unicode layer names + Pascal fallback
//!   - `lsct` / `lsdk` nested layer groups (`group_type = 3` open marker -> `group_type = 1 | 2` folder header, `"pass"` vs isolated)
//!   - `lrFX` legacy PS5 binary Layer Effects & `lfx2` / `lfxs` PS6–CC ActionDescriptor Layer Styles (incl. `*Multi` stacks)
//!   - `iOpa` Fill Opacity, `SoCo` Solid Color Fill Layers & `GdFl` Gradient Fill Layers
//!   - Image Resources `1037` Global Lighting Angle, `1049` Global Altitude, `1042` Effects Visible
//!   - Clipping groups (`clipping == 1` -> `clip_to` base layer linkage)
//!   - User layer masks (`channel_id == -2` / `-3`, `mask_rect`, `relative_pos`, `def_color`, `disabled`, `invert`)
//!   - Extra document alpha / spot channels (`0x03EE` Pascal & `0x0415` UTF-16BE names + Section 5 channel planes).

use crate::color::{cielab_to_linear_rgb, BlendMode, PremulRgba};
use crate::export::packbits_decode_row;
use crate::paint::PaintTelemetry;
use crate::psd_adj_vec::{
    parse_blnc_block, parse_curv_block, parse_hue_block, parse_levl_block, parse_vmsk_block,
    parse_vscg_block, parse_vstk_block, vector_mask_pixel_bbox, AdjustmentSpec, PsdVectorMask,
    PsdVectorStrokeSettings,
};
use crate::psd_fx::{
    parse_gdfl_fill_block, parse_lfx2_block, parse_lrfx_block, parse_soco_fill_block,
    render_gradient_fill_surface, GradientOverlayStyle, LayerStyles, StyleFill,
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
            Self::Bitmap | Self::Grayscale | Self::Indexed | Self::Multichannel | Self::Duotone => 1,
        }
    }
}

/// Extra document-level alpha or spot channel decoded from Section 3 (`0x03EE`/`0x0415`) + Section 5.
#[derive(Debug, Clone)]
pub struct PsdExtraChannel {
    pub name: String,
    pub surface: TileSurface,
}

/// Parsed multi-layer, multi-channel PSD / PSB document.
#[derive(Debug, Clone)]
pub struct PsdDocument {
    pub version: u16,
    pub width: u32,
    pub height: u32,
    pub channels: u16,
    pub bps: u16,
    pub color_mode: PsdColorMode,
    pub has_merged_transparency: bool,
    pub global_light_angle: i32,
    pub global_light_altitude: i32,
    pub effects_visible: bool,
    pub layers: Vec<Layer>,
    pub merged_surface: Option<TileSurface>,
    pub extra_channels: Vec<PsdExtraChannel>,
}

impl PsdDocument {
    /// Flatten the decoded layer stack (including non-destructive `LayerStyles` & `fill_opacity`),
    /// or return the merged composite image if no layers are stored.
    pub fn composite_surface(&self) -> TileSurface {
        if !self.layers.is_empty() {
            let mut scene = CanvasScene::new();
            scene.current.width = self.width;
            scene.current.height = self.height;
            scene.current.bg_color = PremulRgba::TRANSPARENT;
            scene.current.global_light_angle = self.global_light_angle as f32;
            scene.current.global_light_altitude = self.global_light_altitude as f32;
            scene.current.effects_visible = self.effects_visible;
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
// Bounds-Checked Binary Cursor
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
            return Err(format!("PSD unexpected EOF seeking to {target} (len {})", self.buf.len()));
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

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, String> {
        let s = self.read_slice(2)?;
        Ok(i16::from_be_bytes([s[0], s[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let s = self.read_slice(4)?;
        Ok(i32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let s = self.read_slice(8)?;
        Ok(u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    }

    fn read_psd_len(&mut self, version: u16) -> Result<usize, String> {
        if version == 2 {
            usize::try_from(self.read_u64()?).map_err(|_| "PSB block length exceeds usize".to_string())
        } else {
            Ok(self.read_u32()? as usize)
        }
    }
}

// ============================================================================
// Blend Mode Mapping (`psd-util.c` `layer_mode_map` + `descriptor_mode_map`)
// ============================================================================

/// Convert 4-byte PSD blend key to Strata/GIMP `BlendMode`, plus whether it is `"pass"` (Pass-Through group).
pub fn parse_psd_blend_key(key: &[u8; 4]) -> (BlendMode, bool) {
    match key {
        b"pass" => (BlendMode::Normal, true),
        b"norm" | b"Nrml" | b"diss" | b"Dslv" => (BlendMode::Normal, false),
        b"mul " | b"Mltp" => (BlendMode::Multiply, false),
        b"scrn" | b"Scrn" => (BlendMode::Screen, false),
        b"over" | b"Ovrl" => (BlendMode::Overlay, false),
        b"sLit" | b"SftL" => (BlendMode::SoftLight, false),
        b"hLit" | b"HrdL" => (BlendMode::HardLight, false),
        b"div " | b"CDdg" => (BlendMode::Dodge, false),
        b"idiv" | b"CBrn" => (BlendMode::Burn, false),
        b"fdiv" => (BlendMode::Divide, false),
        b"lddg" => (BlendMode::Addition, false),
        b"fsub" => (BlendMode::Subtract, false),
        b"diff" | b"Dfrn" => (BlendMode::Difference, false),
        b"smud" | b"Xclu" => (BlendMode::Exclusion, false),
        b"vLit" => (BlendMode::VividLight, false),
        b"pLit" => (BlendMode::PinLight, false),
        b"lLit" => (BlendMode::LinearLight, false),
        b"lbrn" => (BlendMode::LinearBurn, false),
        b"hMix" => (BlendMode::HardMix, false),
        b"dark" | b"Drkn" | b"dkCl" => (BlendMode::Darken, false),
        b"lite" | b"Lghn" | b"lgCl" => (BlendMode::Lighten, false),
        b"hue " | b"H   " => (BlendMode::LchHue, false),
        b"sat " | b"Strt" => (BlendMode::LchChroma, false),
        b"colr" | b"Clr " => (BlendMode::LchColor, false),
        b"lum " | b"Lmns" => (BlendMode::LchLightness, false),
        _ => (BlendMode::Normal, false),
    }
}

/// Returns `true` if a tagged Additional Layer Information key uses 8-byte length in PSB (`version == 2`).
#[inline]
fn is_psb_8byte_resource_key(version: u16, sig: &[u8; 4], key: &[u8; 4]) -> bool {
    if sig == b"8B64" {
        return true;
    }
    version == 2
        && matches!(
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
                | b"FEid"
                | b"FXid"
                | b"PxSD"
        )
}

// ============================================================================
// Internal Layer Record & Channel Structures
// ============================================================================

#[derive(Debug, Clone, Default)]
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
}

#[derive(Debug, Clone)]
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
}

struct DecodedPlane {
    id: i16,
    cols: usize,
    rows: usize,
    samples: Vec<f32>,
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

/// Import all layers, nested groups, clipping masks, non-destructive `LayerStyles` (`lrFX` / `lfx2`),
/// `SoCo`/`GdFl` fill layers, and (optionally) extra spot/alpha channels from a `.psd` / `.psb` file into `scene`!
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
    scene.current.global_light_angle = doc.global_light_angle as f32;
    scene.current.global_light_altitude = doc.global_light_altitude as f32;
    scene.current.effects_visible = doc.effects_visible;

    let mut imported_names = Vec::new();
    let layers_to_add = if doc.layers.is_empty() {
        // Flat PSD (`num_layers == 0`) -> import merged composite as `"Background"` layer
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
                opacity: 1.0,
                fill_opacity: 1.0,
                blend_mode: BlendMode::Normal,
                visible: false,
                is_helper: true,
                clip_to: None,
                vector_mask: None,
                styles: LayerStyles::default(),
                telemetry: PaintTelemetry::default(),
            });
        }
    }

    Ok(imported_names)
}

/// Full multi-section PSD / PSB decoder modeled on GIMP's `load_image` (`plug-ins/file-psd/psd-load.c`).
pub fn decode_psd_bytes(bytes: &[u8], hint_path: &Path) -> Result<PsdDocument, String> {
    let mut cur = PsdCursor::new(bytes);

    // 1. Header Block (26 bytes)
    let sig = cur.read_fourcc()?;
    if &sig != b"8BPS" {
        return Err(format!("'{}' is not a valid Photoshop PSD/PSB file (missing 8BPS)", hint_path.display()));
    }
    let version = cur.read_u16()?;
    if version != 1 && version != 2 {
        return Err(format!("Unsupported PSD version {version} in '{}'", hint_path.display()));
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
    if color_mode == PsdColorMode::Indexed {
        if color_mode_len < 768 {
            return Err("Corrupt Indexed PSD: color mode table < 768 bytes".to_string());
        }
        let pal = cur.read_slice(768)?;
        // `psd_to_gimp_color_map`: planar `[R0..R255, G0..G255, B0..B255]`
        for i in 0..256 {
            indexed_palette[i] = [pal[i], pal[i + 256], pal[i + 512]];
        }
        if color_mode_len > 768 {
            cur.skip(color_mode_len - 768)?;
        }
    } else {
        cur.skip(color_mode_len)?;
    }

    // 3. Image Resources Block (`1006`/`1045` alpha names, `1037` global angle, `1049` global altitude, `1042` effects visible)
    let img_res_len = cur.read_u32()? as usize;
    let img_res_end = cur.pos + img_res_len;
    if img_res_end > bytes.len() {
        return Err("Truncated PSD Image Resources section".to_string());
    }
    let img_res = parse_image_resources(&bytes[cur.pos..img_res_end]);
    cur.seek(img_res_end)?;

    // 4. Layer and Mask Information Section (`read_layer_block`)
    let lmi_len = cur.read_psd_len(version)?;
    let lmi_start = cur.pos;
    let lmi_end = lmi_start
        .checked_add(lmi_len)
        .ok_or_else(|| "PSD Layer & Mask length overflow".to_string())?;
    if lmi_end > bytes.len() {
        return Err("Truncated PSD Layer & Mask section".to_string());
    }

    let mut has_merged_transparency = false;
    let mut parsed_layers: Vec<Layer> = Vec::new();

    if lmi_len > 0 {
        let layer_info_len = cur.read_psd_len(version)?;
        let layer_info_start = cur.pos;
        let padded_layer_info_len = (layer_info_len + 1) & !1;
        if layer_info_len > 0 {
            let (lyrs, trans) = parse_layer_info_stream(
                &mut cur,
                version,
                cols,
                rows,
                bps,
                color_mode,
                &indexed_palette,
            )?;
            parsed_layers = lyrs;
            has_merged_transparency = trans;
        }
        let after_li = (layer_info_start + padded_layer_info_len).min(lmi_end);
        cur.seek(after_li)?;

        // Global Layer Mask Info (`u32` len)
        if cur.pos + 4 <= lmi_end {
            let global_mask_len = cur.read_u32()? as usize;
            let gm_end = (cur.pos + global_mask_len).min(lmi_end);
            cur.seek(gm_end)?;
        }

        // Additional Global Layer Information (`Lr16`, `Lr32`, `Layr`, `Mtrn`, `Mt16`, `Mt32`)
        while cur.pos + 12 <= lmi_end {
            let r_sig = cur.read_fourcc()?;
            if &r_sig != b"8BIM" && &r_sig != b"8B64" {
                break;
            }
            let r_key = cur.read_fourcc()?;
            let r_len = if is_psb_8byte_resource_key(version, &r_sig, &r_key) {
                usize::try_from(cur.read_u64()?).unwrap_or(0)
            } else {
                cur.read_u32()? as usize
            };
            let r_data_start = cur.pos;
            let padded_r_len = (r_len + 3) & !3;
            if r_data_start + r_len > lmi_end {
                break;
            }
            if matches!(&r_key, b"Mtrn" | b"Mt16" | b"Mt32") {
                has_merged_transparency = true;
            } else if matches!(&r_key, b"Lr16" | b"Lr32" | b"Layr") && parsed_layers.is_empty() && r_len > 0 {
                let effective_bps = if &r_key == b"Lr16" {
                    16
                } else if &r_key == b"Lr32" {
                    32
                } else {
                    bps
                };
                let (lyrs, trans) = parse_layer_info_stream(
                    &mut cur,
                    version,
                    cols,
                    rows,
                    effective_bps,
                    color_mode,
                    &indexed_palette,
                )?;
                parsed_layers = lyrs;
                has_merged_transparency |= trans;
            }
            let next_pos = (r_data_start + padded_r_len).min(lmi_end);
            cur.seek(next_pos)?;
        }

        cur.seek(lmi_end)?;
    }

    // 5. Merged Image Data & Extra Spot/Alpha Channels (`add_merged_image`)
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
            &indexed_palette,
            &img_res.alpha_names,
        ) {
            merged_surface = Some(merged);
            extra_channels = extras;
        }
    }

    Ok(PsdDocument {
        version,
        width: cols,
        height: rows,
        channels,
        bps,
        color_mode,
        has_merged_transparency,
        global_light_angle: img_res.global_light_angle,
        global_light_altitude: img_res.global_light_altitude,
        effects_visible: img_res.effects_visible,
        layers: parsed_layers,
        merged_surface,
        extra_channels,
    })
}

// ============================================================================
// Image Resources (`1006`/`1045` Alpha Names + `1037`/`1049` Global Light + `1042` Effects Visible)
// ============================================================================

struct PsdImageResources {
    alpha_names: Vec<String>,
    global_light_angle: i32,
    global_light_altitude: i32,
    effects_visible: bool,
}

fn parse_image_resources(res_bytes: &[u8]) -> PsdImageResources {
    let mut cur = PsdCursor::new(res_bytes);
    let mut pascal_names = Vec::new();
    let mut uni_names = Vec::new();
    // GIMP `psd-load.c` initializes `global_light_angle = 30` when `1037` is absent (`load_resource_1037`)
    let mut global_light_angle = 30_i32;
    let mut global_light_altitude = 30_i32;
    let mut effects_visible = true;

    while cur.remaining() >= 10 {
        let Ok(sig) = cur.read_fourcc() else { break };
        if &sig != b"8BIM" {
            break;
        }
        let Ok(res_id) = cur.read_u16() else { break };
        let Ok(name_len) = cur.read_u8() else { break };
        let padded_name = if (1 + name_len as usize) % 2 != 0 {
            name_len as usize + 1
        } else {
            name_len as usize
        };
        if cur.skip(padded_name).is_err() {
            break;
        }
        let Ok(data_len_u32) = cur.read_u32() else { break };
        let data_len = data_len_u32 as usize;
        let data_start = cur.pos;
        if data_start + data_len > res_bytes.len() {
            break;
        }
        let slice = &res_bytes[data_start..data_start + data_len];
        match res_id {
            1006 => {
                // `PSD_ALPHA_NAMES`: consecutive Pascal strings
                let mut sub = PsdCursor::new(slice);
                while sub.remaining() >= 1 {
                    let Ok(slen) = sub.read_u8() else { break };
                    let Ok(sbytes) = sub.read_slice(slen as usize) else { break };
                    pascal_names.push(String::from_utf8_lossy(sbytes).into_owned());
                }
            }
            1037 if data_len >= 4 => {
                // `PSD_GLOBAL_ANGLE` (`load_resource_1037` in GIMP `psd-image-res-load.c`)
                global_light_angle = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
            }
            1042 if data_len >= 1 => {
                // `PSD_EFFECTS_VISIBLE`: `1` = show all effects, `0` = hide all effects
                effects_visible = slice[0] != 0;
            }
            1045 => {
                // `PSD_ALPHA_NAMES_UNI`: consecutive UTF-16BE strings (`u32` char count + `u16`s)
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
            1049 if data_len >= 4 => {
                // `PSD_GLOBAL_ALT`: Global Lighting Altitude (`i32` big-endian)
                global_light_altitude = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
            }
            _ => {}
        }
        let padded_data = (data_len + 1) & !1;
        if cur.seek((data_start + padded_data).min(res_bytes.len())).is_err() {
            break;
        }
    }

    PsdImageResources {
        alpha_names: if !uni_names.is_empty() { uni_names } else { pascal_names },
        global_light_angle,
        global_light_altitude,
        effects_visible,
    }
}

// ============================================================================
// Layer Info & Channel Stream Decoder (`read_layer_info` + `add_layers`)
// ============================================================================

fn parse_layer_info_stream(
    cur: &mut PsdCursor<'_>,
    version: u16,
    doc_cols: u32,
    doc_rows: u32,
    bps: u16,
    color_mode: PsdColorMode,
    indexed_palette: &[[u8; 3]; 256],
) -> Result<(Vec<Layer>, bool), String> {
    let raw_count = cur.read_i16()?;
    if raw_count == i16::MIN {
        return Err("Invalid PSD layer count -32768".to_string());
    }
    let has_transparency = raw_count < 0;
    let num_layers = raw_count.unsigned_abs() as usize;
    if num_layers == 0 {
        return Ok((Vec::new(), has_transparency));
    }

    // 1. Read all Layer Directory Records
    let mut records = Vec::with_capacity(num_layers);
    for lidx in 0..num_layers {
        let top = cur.read_i32()?;
        let left = cur.read_i32()?;
        let bottom = cur.read_i32()?;
        let right = cur.read_i32()?;
        let num_ch = cur.read_u16()? as usize;
        if num_ch > MAX_CHANNELS {
            return Err(format!("Too many channels ({num_ch}) on PSD layer {lidx}"));
        }
        let mut ch_list = Vec::with_capacity(num_ch);
        for _ in 0..num_ch {
            let ch_id = cur.read_i16()?;
            let ch_len = cur.read_psd_len(version)?;
            ch_list.push((ch_id, ch_len));
        }

        let mode_sig = cur.read_fourcc()?;
        if &mode_sig != b"8BIM" && &mode_sig != b"8B64" && &mode_sig != b"MIB8" {
            return Err(format!("Corrupt PSD layer {lidx} blend signature {mode_sig:?}"));
        }
        let mut blend_key = cur.read_fourcc()?;
        let opacity = cur.read_u8()?;
        let clipping = cur.read_u8()?;
        let flags = cur.read_u8()?;
        let _filler = cur.read_u8()?;
        let extra_len = cur.read_u32()? as usize;
        let extra_start = cur.pos;
        let extra_end = extra_start
            .checked_add(extra_len)
            .ok_or_else(|| "PSD layer extra_len overflow".to_string())?;
        if extra_end > cur.buf.len() {
            return Err(format!("Truncated extra data on PSD layer {lidx}"));
        }

        // 1a. Layer Mask Data (`block_len = 0 | 20 | 36 | ...`, `psd-load.c` lines 1185–1335)
        let mut mask = RawMaskInfo::default();
        if cur.pos + 4 <= extra_end {
            let m_len = cur.read_u32()? as usize;
            let m_start = cur.pos;
            if m_len >= 18 && m_start + m_len <= extra_end {
                mask.present = true;
                mask.top = cur.read_i32()?;
                mask.left = cur.read_i32()?;
                mask.bottom = cur.read_i32()?;
                mask.right = cur.read_i32()?;
                mask.def_color = cur.read_u8()?;
                let m_flags = cur.read_u8()?;
                mask.relative_pos = (m_flags & 1) != 0;
                mask.disabled = (m_flags & 2) != 0;
                mask.invert = (m_flags & 4) != 0;
                mask.rendered = (m_flags & 8) != 0;
                if m_len >= 36 {
                    let real_flags = cur.read_u8()?;
                    let real_def = cur.read_u8()?;
                    let r_top = cur.read_i32()?;
                    let r_left = cur.read_i32()?;
                    let r_bottom = cur.read_i32()?;
                    let r_right = cur.read_i32()?;
                    if r_bottom > r_top && r_right > r_left {
                        mask.top = r_top;
                        mask.left = r_left;
                        mask.bottom = r_bottom;
                        mask.right = r_right;
                        mask.def_color = real_def;
                        mask.disabled = (real_flags & 2) != 0;
                        mask.invert = (real_flags & 4) != 0;
                    }
                }
            }
            cur.seek((m_start + m_len).min(extra_end))?;
        }

        // 1b. Layer Blending Ranges
        if cur.pos + 4 <= extra_end {
            let br_len = cur.read_u32()? as usize;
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

        // 1d. Per-Layer Tagged Resource Blocks (`luni`, `lsct`/`lsdk`, `iOpa`, `lrFX`, `lfx2`/`lfxs`, `SoCo`, `GdFl`)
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

        while cur.pos + 12 <= extra_end {
            let r_sig = cur.read_fourcc()?;
            if &r_sig != b"8BIM" && &r_sig != b"8B64" {
                break;
            }
            let r_key = cur.read_fourcc()?;
            let r_len = if is_psb_8byte_resource_key(version, &r_sig, &r_key) {
                if cur.pos + 8 > extra_end {
                    break;
                }
                usize::try_from(cur.read_u64()?).unwrap_or(0)
            } else {
                cur.read_u32()? as usize
            };
            let r_start = cur.pos;
            if r_start + r_len > extra_end {
                break;
            }
            let block_slice = &cur.buf[r_start..r_start + r_len];

            match &r_key {
                b"luni" if r_len >= 4 => {
                    let u16_count = cur.read_u32()? as usize;
                    let max_units = (r_len - 4) / 2;
                    let count = u16_count.min(max_units);
                    let mut units = Vec::with_capacity(count);
                    for _ in 0..count {
                        let u = cur.read_u16()?;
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
                    group_type = cur.read_u32()?;
                    if r_len >= 12 {
                        let s_sig = cur.read_fourcc()?;
                        let s_mode = cur.read_fourcc()?;
                        if &s_sig == b"8BIM" || &s_sig == b"8B64" {
                            blend_key = s_mode;
                        }
                    }
                }
                b"iOpa" if r_len >= 1 => {
                    fill_opacity = f32::from(block_slice[0]) / 255.0;
                }
                b"lrFX" if r_len >= 4 => {
                    if let Ok(parsed) = parse_lrfx_block(block_slice) {
                        legacy_styles = Some(parsed);
                    }
                }
                b"lfx2" | b"lfxs" if r_len >= 8 => {
                    if let Ok(parsed) = parse_lfx2_block(block_slice) {
                        modern_styles = Some(parsed);
                    }
                }
                b"SoCo" if r_len >= 8 => {
                    if let Ok(col) = parse_soco_fill_block(block_slice) {
                        fill_solid = Some(col);
                    }
                }
                b"GdFl" if r_len >= 8 => {
                    if let Ok(grad) = parse_gdfl_fill_block(block_slice) {
                        fill_grad = Some(grad);
                    }
                }
                b"levl" if r_len >= 42 => {
                    if let Ok(lv) = parse_levl_block(block_slice) {
                        adjustment = Some(AdjustmentSpec::Levels(lv));
                    }
                }
                b"curv" if r_len >= 7 => {
                    if let Ok(cv) = parse_curv_block(block_slice) {
                        adjustment = Some(AdjustmentSpec::Curves(cv));
                    }
                }
                b"hue2" if r_len >= 16 => {
                    if let Ok(hs) = parse_hue_block(block_slice, true) {
                        adjustment = Some(AdjustmentSpec::HueSaturation(hs));
                    }
                }
                b"hue " if r_len >= 16 => {
                    if let Ok(hs) = parse_hue_block(block_slice, false) {
                        adjustment = Some(AdjustmentSpec::HueSaturation(hs));
                    }
                }
                b"blnc" if r_len >= 20 => {
                    if let Ok(bl) = parse_blnc_block(block_slice) {
                        adjustment = Some(AdjustmentSpec::ColorBalance(bl));
                    }
                }
                b"brit" if r_len >= 6 => {
                    let b_raw = i16::from_be_bytes([block_slice[2], block_slice[3]]);
                    let c_raw = i16::from_be_bytes([block_slice[4], block_slice[5]]);
                    adjustment = Some(AdjustmentSpec::BrightnessContrast {
                        brightness: (f32::from(b_raw) / 128.0).clamp(-1.0, 1.0),
                        contrast: (f32::from(c_raw) / 128.0).clamp(-1.0, 1.0),
                    });
                }
                b"nvrt" => {
                    adjustment = Some(AdjustmentSpec::Invert);
                }
                b"post" if r_len >= 2 => {
                    let lv = u16::from_be_bytes([block_slice[0], block_slice[1]]).max(2);
                    adjustment = Some(AdjustmentSpec::Posterize { levels: lv });
                }
                b"thrs" if r_len >= 2 => {
                    let lv = u16::from_be_bytes([block_slice[0], block_slice[1]]).min(255) as u8;
                    adjustment = Some(AdjustmentSpec::Threshold { level: lv });
                }
                b"vmsk" if r_len >= 8 && vector_mask.is_none() => {
                    if let Ok(vm) = parse_vmsk_block(block_slice) {
                        vector_mask = Some(vm);
                    }
                }
                b"vsms" if r_len >= 8 => {
                    if let Ok(vm) = parse_vmsk_block(block_slice) {
                        vector_mask = Some(vm);
                    }
                }
                b"vscg" if r_len >= 8 => {
                    if let Ok(vf) = parse_vscg_block(block_slice) {
                        vec_fill = Some(vf);
                    }
                }
                b"vstk" if r_len >= 4 => {
                    if let Ok(vs) = parse_vstk_block(block_slice) {
                        vec_stroke = Some(vs);
                    }
                }
                _ => {}
            }

            // Per-layer resource blocks are padded to even (or 4-byte) alignment inside `extra_end`
            let padded_r = (r_len + 1) & !1;
            let mut next_r = (r_start + padded_r).min(extra_end);
            if next_r + 2 <= extra_end && &cur.buf[next_r..next_r + 2] == b"\0\0" {
                if next_r + 6 <= extra_end
                    && (&cur.buf[next_r + 2..next_r + 6] == b"8BIM"
                        || &cur.buf[next_r + 2..next_r + 6] == b"8B64")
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
        });
    }

    // 2. Decode Channel Image Data for every layer & assemble nested Group + Clipping + LayerStyles hierarchy!
    let mut group_stack: Vec<Vec<(Layer, bool)>> = vec![Vec::new()];

    for rec in &records {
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

            let (p_cols, p_rows) = if ch_id == -2 || ch_id == -3 {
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

            if ch_id == -3 || p_cols == 0 || p_rows == 0 || ch_byte_len <= 2 {
                cur.seek(ch_end)?;
                continue;
            }

            let samples = decode_channel_slice(
                &cur.buf[ch_start..ch_end],
                version,
                p_cols,
                p_rows,
                bps,
            )?;
            decoded_planes.push(DecodedPlane {
                id: ch_id,
                cols: p_cols,
                rows: p_rows,
                samples,
            });
            cur.seek(ch_end)?;
        }

        // GIMP `psd-load.c` lines 3301–3305: prefer modern `lfx2` ActionDescriptor effects over legacy `lrFX`!
        let mut resolved_styles = rec
            .modern_styles
            .clone()
            .or_else(|| rec.legacy_styles.clone())
            .unwrap_or_default();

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
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((group_layer, rec.clipping == 1));
            }
        } else if let Some(ref adj_spec) = rec.adjustment {
            // Non-destructive Adjustment Layer (`levl` / `curv` / `hue2` / `blnc` / `brit` / `nvrt` / `post` / `thrs`)
            let has_user_mask_plane = decoded_planes.iter().any(|p| p.id == -2) && !rec.mask.disabled;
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
                kind: LayerKind::Adjustment { spec: adj_spec.clone() },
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
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((adj_layer, rec.clipping == 1));
            }
        } else if rec.vector_mask.is_some()
            && (rec.vec_fill.is_some() || rec.vec_stroke.is_some() || rec.fill_solid.is_some() || rec.fill_grad.is_some())
        {
            // Vector Shape Layer (`vmsk`/`vsms` + `vscg`/`vstk` or `SoCo`/`GdFl`)!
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
                    StyleFill::Solid(col) => TileSurface::new_filled(vw.max(1) as u32, vh.max(1) as u32, *col),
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
                TileSurface::new_filled(vw.max(1) as u32, vh.max(1) as u32, PremulRgba([1.0, 1.0, 1.0, 1.0]))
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
                telemetry: PaintTelemetry::default(),
            };
            if let Some(parent) = group_stack.last_mut() {
                parent.push((vlayer, rec.clipping == 1));
            }
        } else {
            // Standard Raster / `SoCo` / `GdFl` Layer (with optional `vmsk`/`vsms` Vector Mask!)
            let (surf, final_x, final_y) = if let Some(solid_col) = rec.fill_solid {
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
                    assemble_layer_surface(rec, lw, lh, bps, color_mode, &indexed_palette, &decoded_planes),
                    rec.left,
                    rec.top,
                )
            };

            let (blend_mode, _) = parse_psd_blend_key(&rec.blend_key);
            let layer = Layer {
                name: rec.name.clone(),
                kind: LayerKind::Raster,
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
    Ok((root_layers, has_transparency))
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
// Single-Channel Decompressor (`RAW`, `RLE`, `ZIP`, `ZIP_PRED`)
// ============================================================================

fn decode_channel_slice(
    slice: &[u8],
    version: u16,
    cols: usize,
    rows: usize,
    bps: u16,
) -> Result<Vec<f32>, String> {
    if slice.len() < 2 {
        return Err("PSD channel data shorter than 2-byte compression header".to_string());
    }
    let comp_mode = u16::from_be_bytes([slice[0], slice[1]]);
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
                let rlen = if count_sz == 4 {
                    u32::from_be_bytes([
                        payload[off],
                        payload[off + 1],
                        payload[off + 2],
                        payload[off + 3],
                    ]) as usize
                } else {
                    u16::from_be_bytes([payload[off], payload[off + 1]]) as usize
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
                        raw_bytes[base + c] = raw_bytes[base + c].wrapping_add(raw_bytes[base + c - 1]);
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
// Multi-Channel Pixel & User Layer Mask Assembler
// ============================================================================

fn apply_user_layer_mask(
    surf: &mut TileSurface,
    layer_x: i32,
    layer_y: i32,
    rec: &RawLayerRecord,
    planes: &[DecodedPlane],
) {
    let Some(mp) = planes.iter().find(|p| p.id == -2) else {
        return;
    };
    if rec.mask.disabled {
        return;
    }
    let lm_x = if rec.mask.relative_pos {
        rec.mask.left
    } else {
        rec.mask.left - layer_x
    };
    let lm_y = if rec.mask.relative_pos {
        rec.mask.top
    } else {
        rec.mask.top - layer_y
    };
    let lm_w = mp.cols as i32;
    let lm_h = mp.rows as i32;
    let def_val = f32::from(rec.mask.def_color) / 255.0;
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
            if rec.mask.invert {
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
    indexed_palette: &[[u8; 3]; 256],
    planes: &[DecodedPlane],
) -> TileSurface {
    let find_id = |target: i16| -> Option<&[f32]> {
        planes
            .iter()
            .find(|p| p.id == target && p.cols == lw && p.rows == lh)
            .map(|p| p.samples.as_slice())
    };

    let mut color_planes: Vec<&[f32]> = Vec::new();
    for cid in 0..16_i16 {
        if let Some(s) = find_id(cid) {
            color_planes.push(s);
        }
    }
    let alpha_plane = find_id(-1);

    let mut surf = assemble_channels_to_surface(
        lw,
        lh,
        bps,
        color_mode,
        indexed_palette,
        &color_planes,
        alpha_plane,
    );

    apply_user_layer_mask(&mut surf, rec.left, rec.top, rec, planes);
    surf
}

fn assemble_channels_to_surface(
    w: usize,
    h: usize,
    bps: u16,
    color_mode: PsdColorMode,
    indexed_palette: &[[u8; 3]; 256],
    color_planes: &[&[f32]],
    alpha_plane: Option<&[f32]>,
) -> TileSurface {
    let mut surf = TileSurface::new(w.max(1) as u32, h.max(1) as u32);
    if color_planes.is_empty() && alpha_plane.is_none() {
        return surf;
    }

    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let a = alpha_plane.map_or(1.0, |ap| ap[idx].clamp(0.0, 1.0));
            if a <= 1e-6 {
                continue;
            }

            let px = match color_mode {
                PsdColorMode::Bitmap | PsdColorMode::Grayscale | PsdColorMode::Duotone => {
                    let g = color_planes.first().map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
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
                    let [r8, g8, b8] = indexed_palette[p_idx];
                    PremulRgba::from_perceptual_srgba(
                        f32::from(r8) / 255.0,
                        f32::from(g8) / 255.0,
                        f32::from(b8) / 255.0,
                        a,
                    )
                }
                PsdColorMode::Rgb => {
                    let r = color_planes.first().map_or(0.0, |p| p[idx]);
                    let g = color_planes.get(1).map_or(r, |p| p[idx]);
                    let b = color_planes.get(2).map_or(g, |p| p[idx]);
                    if bps == 32 {
                        PremulRgba::from_straight_linear(r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), a)
                    } else {
                        PremulRgba::from_perceptual_srgba(r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), a)
                    }
                }
                PsdColorMode::Cmyk => {
                    let c_white = color_planes.first().map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let m_white = color_planes.get(1).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let y_white = color_planes.get(2).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let k_white = color_planes.get(3).map_or(1.0, |p| p[idx].clamp(0.0, 1.0));
                    let r_p = c_white * k_white;
                    let g_p = m_white * k_white;
                    let b_p = y_white * k_white;
                    PremulRgba::from_perceptual_srgba(r_p, g_p, b_p, a)
                }
                PsdColorMode::Lab => {
                    let l_norm = color_planes.first().map_or(0.0, |p| p[idx].clamp(0.0, 1.0));
                    let a_norm = color_planes.get(1).map_or(0.5, |p| p[idx].clamp(0.0, 1.0));
                    let b_norm = color_planes.get(2).map_or(0.5, |p| p[idx].clamp(0.0, 1.0));
                    let center = if bps == 16 { 32768.0 / 65535.0 } else { 128.0 / 255.0 };
                    let scale = if bps == 16 { 65535.0 / 256.0 } else { 255.0 };
                    let l_star = l_norm * 100.0;
                    let a_star = (a_norm - center) * scale;
                    let b_star = (b_norm - center) * scale;
                    let [rl, gl, bl] = cielab_to_linear_rgb([l_star, a_star, b_star]);
                    PremulRgba::from_straight_linear(rl.clamp(0.0, 1.0), gl.clamp(0.0, 1.0), bl.clamp(0.0, 1.0), a)
                }
                PsdColorMode::Multichannel => {
                    match color_planes.len() {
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
                    }
                }
            };

            if px.0[3] > 1e-6 {
                surf.set(x as i32, y as i32, px);
            }
        }
    }

    surf
}

// ============================================================================
// Merged Image Data & Extra Spot/Alpha Channels (`add_merged_image`)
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
    indexed_palette: &[[u8; 3]; 256],
    alpha_names: &[String],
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
                all_planes.push(decode_channel_slice(&fake, version, w, h, bps)?);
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
                all_planes.push(decode_channel_slice(&fake, version, w, h, bps)?);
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
                                    chunk[base + x] = chunk[base + x].wrapping_add(chunk[base + x - 1]);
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
                                    u16s[base + x] = u16s[base + x].wrapping_add(u16s[base + x - 1]);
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
                        fplane = decode_channel_slice(&fake, version, w, h, bps)?;
                    }
                }
                all_planes.push(fplane);
            }
        }
        other => return Err(format!("Unsupported PSD merged compression mode {other}")),
    }

    let base_count = color_mode.base_channel_count().min(all_planes.len());
    let color_refs: Vec<&[f32]> = all_planes[..base_count].iter().map(Vec::as_slice).collect();

    let first_name_is_trans = alpha_names
        .first()
        .is_some_and(|n| n.eq_ignore_ascii_case("Transparency"));
    let has_alpha_ch = all_planes.len() > base_count && (has_merged_transparency || first_name_is_trans);

    let (alpha_ref, extra_start_idx, name_offset) = if has_alpha_ch {
        (
            Some(all_planes[base_count].as_slice()),
            base_count + 1,
            usize::from(first_name_is_trans),
        )
    } else {
        (None, base_count, 0)
    };

    let merged_surf = assemble_channels_to_surface(
        w,
        h,
        bps,
        color_mode,
        indexed_palette,
        &color_refs,
        alpha_ref,
    );

    let mut extras = Vec::new();
    for (k, extra_plane) in all_planes[extra_start_idx..].iter().enumerate() {
        let ch_name = alpha_names
            .get(k + name_offset)
            .cloned()
            .unwrap_or_else(|| format!("Alpha {}", k + 1));
        let mut ch_surf = TileSurface::new(cols, rows);
        for y in 0..h {
            for x in 0..w {
                let v = extra_plane[y * w + x].clamp(0.0, 1.0);
                if v > 1e-6 {
                    ch_surf.set(x as i32, y as i32, PremulRgba::from_perceptual_srgba(1.0, 1.0, 1.0, v));
                }
            }
        }
        extras.push(PsdExtraChannel {
            name: ch_name,
            surface: ch_surf,
        });
    }

    Ok((merged_surf, extras))
}
