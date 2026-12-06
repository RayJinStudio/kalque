//! Photoshop Smart Object (`SoLd` / `SoLE` / `plLd`) & Linked Layer (`lnkD` / `lnk2` / `lnk3` / `lnkE`)
//! resource parser, serializer, external relative-path resolver, and 4-corner perspective homography materializer.

use super::psd_util::{
    decode_action_descriptor_endian, encode_action_descriptor, read_f64_end, read_fourcc_end,
    read_i32_end, read_u32_end, read_u64_end, read_unicode_str_at, ActionDescriptor, DescValue,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdrawable_transform::{perspective_warp, resize_lanczos3};
use crate::app::core::gimpimagefile::read_asset_bytes;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsdLinkKind {
    /// `"liFD"`: Embedded file payload directly inside `lnkD` / `lnk2` / `lnk3`.
    EmbeddedData,
    /// `"liFE"`: External linked file (`fullPath` / `relPath` in `lnkE` / `lnk2`).
    ExternalFile,
    /// `"liFA"`: Alias link.
    Alias,
}

#[derive(Debug, Clone)]
pub struct PsdLinkedAsset {
    pub link_id: String,
    pub original_filename: String,
    pub file_type: [u8; 4],
    pub creator: [u8; 4],
    pub kind: PsdLinkKind,
    pub embedded_bytes: Vec<u8>,
    pub external_full_path: Option<String>,
    pub external_rel_path: Option<String>,
    pub child_doc_id: Option<String>,
    pub mod_time: Option<f64>,
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsdSmartObjectInfo {
    /// UUID matching `PsdLinkedAsset::link_id` (`"Idnt"` in `SoLd` / `SoLE` or Pascal string in `plLd`).
    pub link_id: String,
    pub source_width: f64,
    pub source_height: f64,
    pub resolution_ppi: f64,
    /// 4-corner placed quad `[TL, TR, BR, BL]` in canvas coordinates (`"Trnf"` 8 doubles).
    pub transform_quad: Option<[(f32, f32); 4]>,
    /// 4-corner perspective quad `[TL, TR, BR, BL]` in canvas coordinates (`"nonAffineTransform"` 8 doubles).
    pub non_affine_quad: Option<[(f32, f32); 4]>,
    pub page_number: u32,
}

/// Parse `"plLd"` (`plcL` v3), `"SoLd"` (`soLD` v4), or `"SoLE"` (`soLD` v4/v5) Smart Object / Placed Layer block
/// (`load_resource_lpla` in `psd-layer-res-load.c` lines 911–1041).
pub fn parse_lpla_block(bytes: &[u8], ibm_pc: bool) -> Result<PsdSmartObjectInfo, String> {
    if bytes.len() < 8 {
        return Err("Placed layer block < 8 bytes".to_string());
    }
    let _sig = read_fourcc_end(&bytes[0..4], ibm_pc);
    let version = read_u32_end(&bytes[4..8], ibm_pc);

    if version == 3 {
        // Legacy `"plLd"` (`plcL` v3): Pascal `uniqueID` + 4 `u32`s + 8 `f64` transform quad
        let mut pos = 8_usize;
        if pos >= bytes.len() {
            return Err("Truncated plLd v3 uniqueID".to_string());
        }
        let id_len = bytes[pos] as usize;
        pos += 1;
        if pos + id_len > bytes.len() {
            return Err("Truncated plLd v3 uniqueID chars".to_string());
        }
        let link_id = String::from_utf8_lossy(&bytes[pos..pos + id_len]).into_owned();
        pos += id_len;
        if pos + 16 > bytes.len() {
            return Err("Truncated plLd v3 page info".to_string());
        }
        let page_number = read_u32_end(&bytes[pos..pos + 4], ibm_pc);
        pos += 16; // page_num, total_pages, anti_alias_policy, placed_layer_type
        let mut transform_quad = None;
        if pos + 64 <= bytes.len() {
            let mut q = [(0.0_f32, 0.0_f32); 4];
            for i in 0..4 {
                let x = read_f64_end(&bytes[pos + i * 16..pos + i * 16 + 8], ibm_pc) as f32;
                let y = read_f64_end(&bytes[pos + i * 16 + 8..pos + i * 16 + 16], ibm_pc) as f32;
                q[i] = (x, y);
            }
            transform_quad = Some(q);
        }
        return Ok(PsdSmartObjectInfo {
            link_id,
            source_width: 0.0,
            source_height: 0.0,
            resolution_ppi: 72.0,
            transform_quad,
            non_affine_quad: transform_quad,
            page_number,
        });
    }

    if version == 4 || version == 5 {
        // `version == 4` has `u32 descriptor_version (16)` before `ActionDescriptor`;
        // `version == 5` in GIMP line 1009 starts directly at `ActionDescriptor` (unless `desc_version == 16` is present!).
        let desc_slice = if version == 4 {
            if bytes.len() < 12 {
                return Err("Truncated SoLd v4 descriptor version".to_string());
            }
            &bytes[12..]
        } else if bytes.len() >= 16 && read_u32_end(&bytes[8..12], ibm_pc) == 16 {
            &bytes[12..]
        } else {
            &bytes[8..]
        };

        let (desc, _) = decode_action_descriptor_endian(desc_slice, ibm_pc)?;
        let link_id = match desc.get("Idnt") {
            Some(DescValue::Text(s)) => s.trim_matches('\0').to_string(),
            _ => String::new(),
        };
        let mut source_width = 0.0;
        let mut source_height = 0.0;
        if let Some(sz) = desc.get_objc("Sz  ") {
            source_width = sz.get_f64("Wdth", 0.0);
            source_height = sz.get_f64("Hght", 0.0);
        }
        let resolution_ppi = desc.get_f64("Rslt", 72.0);
        let page_number = desc.get_f64("PgNm", 1.0).max(1.0) as u32;
        let transform_quad = extract_desc_quad(&desc, "Trnf");
        let non_affine_quad = extract_desc_quad(&desc, "nonAffineTransform").or(transform_quad);

        return Ok(PsdSmartObjectInfo {
            link_id,
            source_width,
            source_height,
            resolution_ppi,
            transform_quad,
            non_affine_quad,
            page_number,
        });
    }

    Err(format!("Unsupported placed layer version {version}"))
}

fn extract_desc_quad(desc: &ActionDescriptor, key: &str) -> Option<[(f32, f32); 4]> {
    let list = desc.get_list(key)?;
    if list.len() < 8 {
        return None;
    }
    let mut vals = [0.0_f32; 8];
    for (i, item) in list.iter().take(8).enumerate() {
        vals[i] = match item {
            DescValue::Doub(v) | DescValue::UntF { val: v, .. } => *v as f32,
            DescValue::Long(v) => *v as f32,
            _ => return None,
        };
    }
    Some([
        (vals[0], vals[1]),
        (vals[2], vals[3]),
        (vals[4], vals[5]),
        (vals[6], vals[7]),
    ])
}

/// Encode a `PsdSmartObjectInfo` into a standard `"SoLd"` (`soLD` v4) layer resource block.
pub fn encode_sold_block(info: &PsdSmartObjectInfo) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"soLD");
    out.extend_from_slice(&4_u32.to_be_bytes());
    out.extend_from_slice(&16_u32.to_be_bytes());

    let mut desc = ActionDescriptor::new("null");
    desc.push("Idnt", DescValue::Text(info.link_id.clone()));
    desc.push("PgNm", DescValue::Long(info.page_number as i32));
    desc.push(
        "Rslt",
        DescValue::UntF {
            unit: *b"#Rsl",
            val: info.resolution_ppi,
        },
    );
    if info.source_width > 0.0 && info.source_height > 0.0 {
        let mut sz = ActionDescriptor::new("Pnt ");
        sz.push("Wdth", DescValue::Doub(info.source_width));
        sz.push("Hght", DescValue::Doub(info.source_height));
        desc.push("Sz  ", DescValue::Objc(sz));
    }
    if let Some(q) = info.transform_quad.or(info.non_affine_quad) {
        let vlist = vec![
            DescValue::Doub(f64::from(q[0].0)),
            DescValue::Doub(f64::from(q[0].1)),
            DescValue::Doub(f64::from(q[1].0)),
            DescValue::Doub(f64::from(q[1].1)),
            DescValue::Doub(f64::from(q[2].0)),
            DescValue::Doub(f64::from(q[2].1)),
            DescValue::Doub(f64::from(q[3].0)),
            DescValue::Doub(f64::from(q[3].1)),
        ];
        desc.push("Trnf", DescValue::VlLs(vlist));
    }
    if let Some(nq) = info.non_affine_quad {
        let vlist = vec![
            DescValue::Doub(f64::from(nq[0].0)),
            DescValue::Doub(f64::from(nq[0].1)),
            DescValue::Doub(f64::from(nq[1].0)),
            DescValue::Doub(f64::from(nq[1].1)),
            DescValue::Doub(f64::from(nq[2].0)),
            DescValue::Doub(f64::from(nq[2].1)),
            DescValue::Doub(f64::from(nq[3].0)),
            DescValue::Doub(f64::from(nq[3].1)),
        ];
        desc.push("nonAffineTransform", DescValue::VlLs(vlist));
    }
    out.extend_from_slice(&encode_action_descriptor(&desc));
    out
}

/// Parse global `"lnkD"` / `"lnk2"` / `"lnk3"` / `"lnkE"` Linked Layer stream (`load_resource_llnk` in `psd-layer-res-load.c`).
pub fn parse_llnk_block(bytes: &[u8], ibm_pc: bool) -> Vec<PsdLinkedAsset> {
    let mut assets = Vec::new();
    let mut rec_offset = 0_usize;

    while rec_offset + 16 <= bytes.len() {
        let data_size_u64 = read_u64_end(&bytes[rec_offset..rec_offset + 8], ibm_pc);
        let Ok(data_size) = usize::try_from(data_size_u64) else {
            break;
        };
        if data_size < 16 {
            break;
        }
        let payload_start = rec_offset + 8;
        let payload_end = payload_start.saturating_add(data_size).min(bytes.len());
        if payload_start + 12 > payload_end {
            break;
        }

        let rec = &bytes[payload_start..payload_end];
        if let Ok(asset) = parse_single_linked_record(rec, ibm_pc) {
            assets.push(asset);
        }

        // Advance to next 4-byte-aligned record (`next_block_offset = (link_data_offset + 8 + data_size + 3) / 4 * 4`)
        let padded_data = (data_size + 3) & !3;
        rec_offset = match payload_start.checked_add(padded_data) {
            Some(n) => n,
            None => break,
        };
    }

    assets
}

fn parse_single_linked_record(rec: &[u8], ibm_pc: bool) -> Result<PsdLinkedAsset, String> {
    if rec.len() < 10 {
        return Err("Linked record < 10 bytes".to_string());
    }
    let lnk_type = read_fourcc_end(&rec[0..4], ibm_pc);
    let ver = read_u32_end(&rec[4..8], ibm_pc);
    let kind = match &lnk_type {
        b"liFD" => PsdLinkKind::EmbeddedData,
        b"liFE" => PsdLinkKind::ExternalFile,
        b"liFA" => PsdLinkKind::Alias,
        other => {
            return Err(format!(
                "Unknown linked record type '{}'",
                String::from_utf8_lossy(other)
            ))
        }
    };

    let mut pos = 8_usize;
    let id_len = rec[pos] as usize;
    pos += 1;
    if pos + id_len > rec.len() {
        return Err("Truncated linked record uniqueID".to_string());
    }
    let link_id = String::from_utf8_lossy(&rec[pos..pos + id_len]).into_owned();
    pos += id_len;

    let original_filename = read_unicode_str_at(rec, &mut pos, ibm_pc)?;

    if pos + 17 > rec.len() {
        return Err("Truncated linked record file header".to_string());
    }
    let file_type = read_fourcc_end(&rec[pos..pos + 4], ibm_pc);
    let creator = read_fourcc_end(&rec[pos + 4..pos + 8], ibm_pc);
    let raw_file_len = usize::try_from(read_u64_end(&rec[pos + 8..pos + 16], ibm_pc)).unwrap_or(0);
    let file_desc_present = rec[pos + 16] != 0;
    pos += 17;

    if file_desc_present {
        if pos + 4 > rec.len() {
            return Err("Truncated linked file open descriptor version".to_string());
        }
        let _desc_ver = read_u32_end(&rec[pos..pos + 4], ibm_pc);
        pos += 4;
        let (_, used) = decode_action_descriptor_endian(&rec[pos..], ibm_pc)?;
        pos += used;
    }

    let mut embedded_bytes = Vec::new();
    let mut external_full_path = None;
    let mut external_rel_path = None;

    match kind {
        PsdLinkKind::EmbeddedData => {
            let take = raw_file_len.min(rec.len().saturating_sub(pos));
            embedded_bytes = rec[pos..pos + take].to_vec();
            pos += take;
        }
        PsdLinkKind::ExternalFile => {
            if pos + 4 <= rec.len() {
                let _ext_desc_ver = read_i32_end(&rec[pos..pos + 4], ibm_pc);
                pos += 4;
                if let Ok((ext_desc, used)) = decode_action_descriptor_endian(&rec[pos..], ibm_pc) {
                    pos += used;
                    if let Some(DescValue::Text(fp)) = ext_desc.get("fullPath") {
                        external_full_path = Some(fp.clone());
                    }
                    if let Some(DescValue::Text(rp)) = ext_desc.get("relPath") {
                        external_rel_path = Some(rp.clone());
                    }
                    if external_rel_path.is_none() {
                        if let Some(DescValue::Text(nm)) = ext_desc.get("Nm  ") {
                            external_rel_path = Some(nm.clone());
                        }
                    }
                }
            }
            if ver > 3 && pos + 16 <= rec.len() {
                pos += 16; // year(4) + month(1) + day(1) + hour(1) + minute(1) + seconds(8)
            }
            if pos + 8 <= rec.len() {
                pos += 8; // filesize(8)
            }
            if ver == 2 && raw_file_len > 0 && pos + raw_file_len <= rec.len() {
                embedded_bytes = rec[pos..pos + raw_file_len].to_vec();
                pos += raw_file_len;
            }
        }
        PsdLinkKind::Alias => {
            if pos + 8 <= rec.len() {
                pos += 8;
            }
        }
    }

    let mut child_doc_id = None;
    let mut mod_time = None;
    let mut locked = false;

    if ver >= 5 && pos + 4 <= rec.len() {
        if let Ok(cid) = read_unicode_str_at(rec, &mut pos, ibm_pc) {
            if !cid.is_empty() {
                child_doc_id = Some(cid);
            }
        }
    }
    if ver >= 6 && pos + 8 <= rec.len() {
        mod_time = Some(read_f64_end(&rec[pos..pos + 8], ibm_pc));
        pos += 8;
    }
    if ver >= 7 && pos < rec.len() {
        locked = rec[pos] != 0;
    }

    Ok(PsdLinkedAsset {
        link_id,
        original_filename,
        file_type,
        creator,
        kind,
        embedded_bytes,
        external_full_path,
        external_rel_path,
        child_doc_id,
        mod_time,
        locked,
    })
}

/// Encode `PsdLinkedAsset` entries into a `"lnk2"` Global Layer Resource payload (`u64` length-prefixed, 4-byte padded).
pub fn encode_lnk2_block(assets: &[PsdLinkedAsset]) -> Vec<u8> {
    let mut out = Vec::new();
    for a in assets {
        let mut rec = Vec::new();
        let tag = match a.kind {
            PsdLinkKind::EmbeddedData => b"liFD",
            PsdLinkKind::ExternalFile => b"liFE",
            PsdLinkKind::Alias => b"liFA",
        };
        rec.extend_from_slice(tag);
        rec.extend_from_slice(&3_u32.to_be_bytes()); // version = 3

        let id_bytes = a.link_id.as_bytes();
        let id_len = id_bytes.len().min(255);
        rec.push(id_len as u8);
        rec.extend_from_slice(&id_bytes[..id_len]);

        let utf16: Vec<u16> = a.original_filename.encode_utf16().collect();
        rec.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
        for u in utf16 {
            rec.extend_from_slice(&u.to_be_bytes());
        }

        rec.extend_from_slice(&a.file_type);
        rec.extend_from_slice(&a.creator);
        rec.extend_from_slice(&(a.embedded_bytes.len() as u64).to_be_bytes());
        rec.push(0_u8); // file_descriptor_present = 0

        match a.kind {
            PsdLinkKind::EmbeddedData => {
                rec.extend_from_slice(&a.embedded_bytes);
            }
            PsdLinkKind::ExternalFile => {
                rec.extend_from_slice(&16_i32.to_be_bytes());
                let mut ext = ActionDescriptor::new("null");
                if let Some(ref fp) = a.external_full_path {
                    ext.push("fullPath", DescValue::Text(fp.clone()));
                }
                if let Some(ref rp) = a.external_rel_path {
                    ext.push("relPath", DescValue::Text(rp.clone()));
                }
                rec.extend_from_slice(&encode_action_descriptor(&ext));
                rec.extend_from_slice(&0_u64.to_be_bytes()); // filesize
            }
            PsdLinkKind::Alias => {
                rec.extend_from_slice(&0_u64.to_be_bytes());
            }
        }

        let raw_len = rec.len();
        out.extend_from_slice(&(raw_len as u64).to_be_bytes());
        out.extend_from_slice(&rec);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

/// Unpack a Smart Object's embedded (`liFD`) or external (`liFE`) payload (PNG, JPEG, WebP, SVG, GBR, or nested `.psd`/`.psb`)
/// and warp it onto `non_affine_quad` / `transform_quad` (`get_linked_layer` in GIMP `psd-load.c` + embedded decoding!).
pub fn materialize_smart_object_layer(
    so: &PsdSmartObjectInfo,
    assets: &[PsdLinkedAsset],
    psd_hint_path: &Path,
    recursion_depth: usize,
) -> Option<(TileSurface, i32, i32)> {
    if recursion_depth > 4 {
        return None;
    }
    let asset = assets.iter().find(|a| a.link_id == so.link_id)?;

    let (raw_bytes, ext_hint): (Vec<u8>, String) = match asset.kind {
        PsdLinkKind::EmbeddedData if !asset.embedded_bytes.is_empty() => {
            let ext = infer_linked_ext(&asset.file_type, &asset.original_filename, &asset.embedded_bytes);
            (asset.embedded_bytes.clone(), ext)
        }
        PsdLinkKind::ExternalFile => {
            let resolved = resolve_external_link_path(asset, psd_hint_path)?;
            let bytes = read_asset_bytes(&resolved).ok()?;
            let ext = resolved
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("png")
                .to_ascii_lowercase();
            (bytes, ext)
        }
        _ => return None,
    };

    let src_surf = decode_linked_asset_surface(&raw_bytes, &ext_hint, psd_hint_path, recursion_depth + 1)?;

    if let Some(quad) = so.non_affine_quad.or(so.transform_quad) {
        if let Ok((warped, wx, wy)) = perspective_warp(&src_surf, quad) {
            return Some((warped, wx, wy));
        }
    }

    if so.source_width > 1.0 && so.source_height > 1.0 {
        let tw = (so.source_width.round() as u32).clamp(1, 8192);
        let th = (so.source_height.round() as u32).clamp(1, 8192);
        if tw != src_surf.width || th != src_surf.height {
            return Some((resize_lanczos3(&src_surf, tw, th), 0, 0));
        }
    }

    Some((src_surf, 0, 0))
}

fn infer_linked_ext(file_type: &[u8; 4], filename: &str, data: &[u8]) -> String {
    if data.starts_with(b"8BPS") || matches!(file_type, b"8BPS" | b"8BPB" | b"psd " | b"psb ") {
        return "psd".to_string();
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") || file_type == b"PNGf" || file_type == b"PNG " {
        return "png".to_string();
    }
    if data.starts_with(b"\xFF\xD8\xFF") || file_type == b"JPEG" || file_type == b"jpg " {
        return "jpg".to_string();
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "webp".to_string();
    }
    if file_type == b"svg " || data.starts_with(b"<svg") || data.starts_with(b"<?xml") {
        return "svg".to_string();
    }
    Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase()
}

fn resolve_external_link_path(asset: &PsdLinkedAsset, psd_hint_path: &Path) -> Option<PathBuf> {
    // 1. Check `fullPath` (`file:///...` or direct path), matching GIMP `psd-load.c` lines 4726–4739
    if let Some(ref full) = asset.external_full_path {
        let stripped = full
            .trim()
            .strip_prefix("file://localhost")
            .or_else(|| full.trim().strip_prefix("file://"))
            .unwrap_or(full.trim());
        let p = PathBuf::from(stripped);
        if read_asset_bytes(&p).is_ok() {
            return Some(p);
        }
    }
    // 2. Check `relPath` / `original_filename` relative to the `.psd` file's parent directory (`psd-load.c` lines 4740–4762)
    let parent = psd_hint_path.parent().unwrap_or_else(|| Path::new("."));
    for candidate in [
        asset.external_rel_path.as_deref(),
        Some(asset.original_filename.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        let clean = candidate.trim_start_matches("./").trim_start_matches('\\');
        if clean.is_empty() {
            continue;
        }
        let joined = parent.join(clean);
        if read_asset_bytes(&joined).is_ok() {
            return Some(joined);
        }
    }
    None
}

fn decode_linked_asset_surface(
    bytes: &[u8],
    ext: &str,
    hint_path: &Path,
    recursion_depth: usize,
) -> Option<TileSurface> {
    if ext == "psd" || ext == "psb" || bytes.starts_with(b"8BPS") {
        let doc = super::psd_load::decode_psd_bytes_with_depth(bytes, hint_path, recursion_depth).ok()?;
        return Some(doc.composite_surface());
    }
    let synthetic = PathBuf::from(format!("embedded_smart_object.{ext}"));
    crate::app::core::gimpimagefile::load_image_bytes_sized(bytes, &synthetic, None, None).ok()
}

// ============================================================================
