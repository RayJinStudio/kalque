//! 1:1 port of GIMP `plug-ins/file-psd/psd-load.c` (`read_layer_info` & `add_layers`):
//! Section 4 hierarchical layer-tree, `lsct` group stack, `clbl` clipping chains, `vmsk` vector masks,
//! `PtFl`/`SoCo`/`GdFl` fill layers, `TySh` text layers, `SoLd` smart objects, and adjustment layer builder.

use super::psd::{PsdColorMode, PsdLayerMeta, MAX_CHANNELS};
use super::psd_channel_load::{
    apply_user_layer_mask, assemble_layer_surface, decode_channel_slice_endian, DecodedPlane,
    PaletteContext,
};
use super::psd_layer_res_load::{
    parse_blnc_block_endian, parse_blwh_block_endian, parse_curv_block_endian,
    parse_expa_block_endian, parse_gdfl_fill_block_endian, parse_hue_block_endian,
    parse_levl_block_endian, parse_mixr_block_endian, parse_phfl_block_endian,
    parse_soco_fill_block_endian, parse_vmsk_block_endian, parse_vscg_block_endian,
    parse_vstk_block_endian, PsdVectorStrokeSettings,
};
use super::psd_layer_res_lrfx::{
    parse_lrfx_block_endian, GradientOverlayStyle, LayerStyles, StyleFill,
};
use super::psd_layer_res_patt::{parse_patt_block_endian, parse_ptfl_fill_block_endian};
use super::psd_layer_res_smart::{
    materialize_smart_object_layer, parse_lpla_block, PsdLinkedAsset,
};
use super::psd_layer_res_text::parse_tysh_block;
use super::psd_layer_styles_render::render_gradient_fill_surface;
use super::psd_lfx2_load::parse_lfx2_block_endian;
use super::psd_util::{
    is_psb_8byte_resource_key, parse_psd_blend_key, read_f64_end, read_fourcc_end, read_i16_end,
    read_u16_end, read_u32_end, PsdCursor,
};
use crate::app::core::gimpbezierdesc::{vector_mask_pixel_bbox, PsdVectorMask};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimplayer::{Layer, LayerKind};
use crate::app::core::gimppattern::{
    render_pattern_fill_surface, PatternBitmap, PsdPattern, PsdPatternFillSpec,
};
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use crate::app::operations::AdjustmentSpec;
use crate::app::paint::gimppaintcore_stroke::PaintTelemetry;
use crate::app::text::gimptextlayer::render_psd_text_layer;
use std::path::Path;
use std::sync::Arc;

#[derive(Default, Clone)]
pub(crate) struct RawMaskInfo {
    pub(crate) present: bool,
    pub(crate) top: i32,
    pub(crate) left: i32,
    pub(crate) bottom: i32,
    pub(crate) right: i32,
    pub(crate) def_color: u8,
    pub(crate) relative_pos: bool,
    pub(crate) disabled: bool,
    pub(crate) invert: bool,
    pub(crate) rendered: bool,
    pub(crate) has_extra_real_mask: bool,
    pub(crate) extra_top: i32,
    pub(crate) extra_left: i32,
    pub(crate) extra_bottom: i32,
    pub(crate) extra_right: i32,
    pub(crate) extra_def_color: u8,
    pub(crate) extra_disabled: bool,
    pub(crate) extra_invert: bool,
}

pub(crate) struct RawLayerRecord {
    pub(crate) top: i32,
    pub(crate) left: i32,
    pub(crate) bottom: i32,
    pub(crate) right: i32,
    pub(crate) channels: Vec<(i16, usize)>,
    pub(crate) blend_key: [u8; 4],
    pub(crate) opacity: u8,
    pub(crate) fill_opacity: f32,
    pub(crate) clipping: u8,
    pub(crate) visible: bool,
    pub(crate) name: String,
    pub(crate) group_type: u32,
    pub(crate) mask: RawMaskInfo,
    pub(crate) legacy_styles: Option<LayerStyles>,
    pub(crate) modern_styles: Option<LayerStyles>,
    pub(crate) fill_solid: Option<PremulRgba>,
    pub(crate) fill_grad: Option<GradientOverlayStyle>,
    pub(crate) fill_pattern: Option<PsdPatternFillSpec>,
    pub(crate) adjustment: Option<AdjustmentSpec>,
    pub(crate) vector_mask: Option<PsdVectorMask>,
    pub(crate) vec_fill: Option<StyleFill>,
    pub(crate) vec_stroke: Option<PsdVectorStrokeSettings>,
    pub(crate) meta: PsdLayerMeta,
    pub(crate) ibm_pc: bool,
}


#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_layer_info_stream(
    cur: &mut PsdCursor<'_>,
    version: u16,
    doc_cols: u32,
    doc_rows: u32,
    bps: u16,
    color_mode: PsdColorMode,
    pal_ctx: &PaletteContext<'_>,
    linked_assets: &[PsdLinkedAsset],
    doc_patterns: &mut Vec<PsdPattern>,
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
        let mut fill_pattern: Option<PsdPatternFillSpec> = None;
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
                b"Patt" | b"Pat2" | b"Pat3" if r_len >= 4 => {
                    if let Ok(pats) = parse_patt_block_endian(block_slice, res_ibm) {
                        doc_patterns.extend(pats);
                    }
                }
                b"PtFl" if r_len >= 8 => {
                    if let Ok(pf) = parse_ptfl_fill_block_endian(block_slice, res_ibm, doc_patterns) {
                        fill_pattern = Some(pf);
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
            fill_pattern,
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
        resolved_styles.resolve_patterns(doc_patterns);

        let mut rec_meta = rec.meta.clone();
        let mut resolved_fill_pattern = rec.fill_pattern.clone();
        if let Some(ref mut pf) = resolved_fill_pattern {
            if pf.bitmap.is_none() {
                pf.resolve_from_patterns(doc_patterns);
            }
            rec_meta.pattern_fill = Some(pf.clone());
            let has_user_mask_plane = decoded_planes.iter().any(|p| p.id == -2 || p.id == -3) && !rec.mask.disabled;
            if has_user_mask_plane {
                let mut um = TileSurface::new_filled(
                    doc_cols.max(1),
                    doc_rows.max(1),
                    PremulRgba([1.0, 1.0, 1.0, 1.0]),
                );
                apply_user_layer_mask(&mut um, 0, 0, rec, &decoded_planes);
                rec_meta.pattern_user_mask = Some(PatternBitmap(Arc::new(um)));
            }
        }
        let mut resolved_vec_fill = rec.vec_fill.clone();
        if let Some(StyleFill::Pattern(ref mut pf)) = resolved_vec_fill {
            pf.resolve_from_patterns(doc_patterns);
        }
        let mut resolved_vec_stroke = rec.vec_stroke.clone();
        if let Some(ref mut vs) = resolved_vec_stroke {
            if let Some(ref mut st) = vs.stroke {
                if let StyleFill::Pattern(ref mut pf) = st.fill {
                    pf.resolve_from_patterns(doc_patterns);
                }
            }
        }

        let boxed_meta = Some(Box::new(rec_meta));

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
            && (resolved_vec_fill.is_some()
                || resolved_vec_stroke.is_some()
                || rec.fill_solid.is_some()
                || rec.fill_grad.is_some()
                || resolved_fill_pattern.is_some())
        {
            let vm = rec.vector_mask.as_ref().unwrap();
            let [vx, vy, vw, vh] = vector_mask_pixel_bbox(vm, doc_cols, doc_rows);
            let fill_enabled = resolved_vec_stroke.as_ref().map_or(true, |vs| vs.fill_enabled);
            if let Some(ref vs) = resolved_vec_stroke {
                if let Some(ref st) = vs.stroke {
                    resolved_styles.strokes.push(st.clone());
                }
            }
            let effective_fill_op = if fill_enabled { rec.fill_opacity } else { 0.0 };
            let mut surf = if let Some(ref vf) = resolved_vec_fill {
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
                    StyleFill::Pattern(pf) => render_pattern_fill_surface(
                        vw.max(1) as u32,
                        vh.max(1) as u32,
                        vx,
                        vy,
                        rec.meta.reference_point,
                        pf,
                    ),
                }
            } else if let Some(solid_col) = rec.fill_solid {
                TileSurface::new_filled(vw.max(1) as u32, vh.max(1) as u32, solid_col)
            } else if let Some(ref grad_spec) = rec.fill_grad {
                render_gradient_fill_surface(vw.max(1) as u32, vh.max(1) as u32, grad_spec)
            } else if let Some(ref pat_spec) = resolved_fill_pattern {
                render_pattern_fill_surface(
                    vw.max(1) as u32,
                    vh.max(1) as u32,
                    vx,
                    vy,
                    rec.meta.reference_point,
                    pat_spec,
                )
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
            } else if let Some(ref pat_spec) = resolved_fill_pattern {
                let (fx_x, fx_y, fw, fh) = resolve_fill_layer_bounds(rec, lw, lh, doc_cols, doc_rows);
                let mut s = render_pattern_fill_surface(
                    fw.max(1) as u32,
                    fh.max(1) as u32,
                    fx_x,
                    fx_y,
                    rec.meta.reference_point,
                    pat_spec,
                );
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

