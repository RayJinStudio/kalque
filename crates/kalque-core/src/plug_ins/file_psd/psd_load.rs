//! 1:1 port of GIMP `plug-ins/file-psd/psd-load.c` (`load_image`, `read_header_block`, `read_color_mode_block`,
//! `read_layer_block`, `read_merged_image_block`):
//! Top-level Section 1–5 PSD (`version = 1`) & 64-bit PSB (`version = 2`) document decoder.

use super::psd::{PsdColorMode, PsdDocument, MAX_CHANNELS, MAX_DIMENSION};
use super::psd_channel_load::{parse_merged_image_section, PaletteContext};
use super::psd_image_res_load::parse_image_resources;
pub(crate) use super::psd_layer_info_load::RawLayerRecord;
use super::psd_layer_info_load::parse_layer_info_stream;
use super::psd_layer_res_patt::parse_patt_block_endian;
use super::psd_layer_res_smart::{parse_llnk_block, PsdLinkedAsset};
use super::psd_util::{is_psb_8byte_resource_key, parse_tdta, PsdCursor, TdtaNode};
use crate::app::core::gimplayer::Layer;
use crate::app::core::gimppattern::PsdPattern;
use std::path::Path;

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
    let mut doc_patterns: Vec<PsdPattern> = Vec::new();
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
                    b"Patt" | b"Pat2" | b"Pat3" if !r_slice.is_empty() => {
                        if let Ok(pats) = parse_patt_block_endian(r_slice, block_ibm) {
                            doc_patterns.extend(pats);
                        }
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
                &mut doc_patterns,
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
                &mut doc_patterns,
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
        patterns: doc_patterns,
        layers: parsed_layers,
        merged_surface,
        extra_channels,
    })
}

