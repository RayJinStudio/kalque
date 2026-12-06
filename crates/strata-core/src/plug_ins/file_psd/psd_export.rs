//! 1:1 port of GIMP `plug-ins/file-psd/psd-export.c`:
//! Layered PSD (`version = 1`, up to `30,000x30,000` px) & 64-bit Large Document PSB (`version = 2`, up to `300,000x300,000` px)
//! exporter with streaming scanline PackBits RLE, `Patt` VirtualMemoryArrayList patterns, `PtFl` pattern fill layers,
//! `lfx2` Layer Styles, `vmsk` vector masks, `TySh` text blocks, `SoLd` smart objects, and non-destructive adjustment layers.

use super::psd_layer_res_load::{
    encode_adjustment_block, encode_raw_path_records, encode_vmsk_block,
};
use super::psd_layer_res_lrfx::StyleFill;
use super::psd_layer_res_patt::{encode_patt_block, encode_ptfl_fill_block};
use super::psd_layer_res_smart::encode_sold_block;
use super::psd_layer_res_text::encode_tysh_block_with_bounds;
use super::psd_lfx2_save::encode_lfx2_payload;
use super::psd_util::{is_psb_8byte_resource_key, packbits_encode_row};
use crate::app::core::gimpimage::CanvasScene;
use crate::app::core::gimplayer::{Layer, LayerKind};
use crate::app::core::gimppattern::{
    deterministic_pattern_uuid, PsdPattern, PsdPatternFillSpec,
};

pub const PSD_V1_MAX_DIM: u32 = 30_000;
pub const PSB_V2_MAX_DIM: u32 = 300_000;


#[inline]
fn write_psd_len(buf: &mut Vec<u8>, len: usize, version: u16) {
    if version == 2 {
        buf.extend_from_slice(&(len as u64).to_be_bytes());
    } else {
        buf.extend_from_slice(&(len as u32).to_be_bytes());
    }
}

/// Append a Photoshop Additional Layer Info Tagged Block (`8BIM` + `key` + `u32|u64 len` + `payload` + `pad`).
fn append_tagged_block(
    buf: &mut Vec<u8>,
    version: u16,
    key: &[u8; 4],
    payload: &[u8],
    post_pad_divisor: usize,
) {
    buf.extend_from_slice(b"8BIM");
    buf.extend_from_slice(key);
    if is_psb_8byte_resource_key(version, b"8BIM", key) {
        buf.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    } else {
        buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    }
    buf.extend_from_slice(payload);
    if post_pad_divisor > 1 && payload.len() % post_pad_divisor != 0 {
        let pad = post_pad_divisor - (payload.len() % post_pad_divisor);
        buf.resize(buf.len() + pad, 0);
    }
}

/// Encode a single channel plane with PackBits RLE (`u16` scanline counts in PSD v1; `u32` scanline counts in PSB v2).
fn encode_psd_rle_channel_v(plane: &[u8], width: usize, height: usize, version: u16) -> Vec<u8> {
    if width == 0 || height == 0 {
        return 0_u16.to_be_bytes().to_vec();
    }
    let mut rows: Vec<Vec<u8>> = Vec::with_capacity(height);
    let mut total_payload = 0_usize;
    for y in 0..height {
        let slice = &plane[y * width..(y + 1) * width];
        let rle = packbits_encode_row(slice);
        total_payload += rle.len();
        rows.push(rle);
    }
    let count_sz = if version == 2 { 4 } else { 2 };
    let mut blob = Vec::with_capacity(2 + height * count_sz + total_payload);
    blob.extend_from_slice(&1_u16.to_be_bytes()); // compression = 1 (PackBits RLE)
    if version == 2 {
        for r in &rows {
            blob.extend_from_slice(&(r.len() as u32).to_be_bytes());
        }
    } else {
        for r in &rows {
            blob.extend_from_slice(&(r.len() as u16).to_be_bytes());
        }
    }
    for r in &rows {
        blob.extend_from_slice(r);
    }
    blob
}

enum PsdExportEntry<'a> {
    GroupEndMarker,
    GroupStartHeader {
        layer: &'a Layer,
        isolated: bool,
    },
    Leaf {
        layer: &'a Layer,
        ox: i32,
        oy: i32,
    },
}

fn collect_psd_entries<'a>(layers: &'a [Layer], ox: i32, oy: i32, out: &mut Vec<PsdExportEntry<'a>>) {
    for l in layers {
        if l.is_helper {
            continue;
        }
        match &l.kind {
            // Unbaked `Group` -> emit native Photoshop/GIMP `lsct` section divider pair (`type = 3` .. children .. `type = 1`)!
            LayerKind::Group { children, isolated } if l.surface.allocated_tile_count() == 0 => {
                out.push(PsdExportEntry::GroupEndMarker);
                collect_psd_entries(children, ox + l.x, oy + l.y, out);
                out.push(PsdExportEntry::GroupStartHeader {
                    layer: l,
                    isolated: *isolated,
                });
            }
            _ => {
                out.push(PsdExportEntry::Leaf { layer: l, ox, oy });
            }
        }
    }
}

fn ensure_pattern_registered(spec: &PsdPatternFillSpec, patterns: &mut Vec<PsdPattern>) -> PsdPatternFillSpec {
    let mut normalized = spec.clone();
    if normalized.pattern_id.is_empty() {
        if let Some(ref bm) = normalized.bitmap {
            let nm = if normalized.pattern_name.is_empty() {
                "Pattern"
            } else {
                normalized.pattern_name.as_str()
            };
            normalized.pattern_id =
                deterministic_pattern_uuid(nm, bm.0.width, bm.0.height, &bm.0);
        }
    }
    if normalized.pattern_name.is_empty() {
        normalized.pattern_name = "Pattern".to_string();
    }
    if !normalized.pattern_id.is_empty()
        && !patterns.iter().any(|p| p.pattern_id == normalized.pattern_id)
    {
        if let Some(pat) = normalized.to_psd_pattern() {
            patterns.push(pat);
        }
    }
    normalized
}

fn collect_patterns_from_layers(layers: &[Layer], patterns: &mut Vec<PsdPattern>) {
    for l in layers {
        if l.is_helper {
            continue;
        }
        if let Some(ref meta) = l.psd_meta {
            if let Some(ref pf) = meta.pattern_fill {
                let _ = ensure_pattern_registered(pf, patterns);
            }
        }
        for po in &l.styles.pattern_overlays {
            let _ = ensure_pattern_registered(&po.spec, patterns);
        }
        for st in &l.styles.strokes {
            if let StyleFill::Pattern(ref pf) = st.fill {
                let _ = ensure_pattern_registered(pf, patterns);
            }
        }
        if let Some(ref og) = l.styles.outer_glow {
            if let StyleFill::Pattern(ref pf) = og.fill {
                let _ = ensure_pattern_registered(pf, patterns);
            }
        }
        if let Some(ref ig) = l.styles.inner_glow {
            if let StyleFill::Pattern(ref pf) = ig.fill {
                let _ = ensure_pattern_registered(pf, patterns);
            }
        }
        if let LayerKind::Group { ref children, .. } = l.kind {
            collect_patterns_from_layers(children, patterns);
        }
    }
}

fn append_luni_tagged_block(extra: &mut Vec<u8>, version: u16, name: &str) {
    let utf16: Vec<u16> = name.encode_utf16().collect();
    let mut data = Vec::with_capacity(4 + utf16.len() * 2);
    data.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    for u in utf16 {
        data.extend_from_slice(&u.to_be_bytes());
    }
    if data.len() % 4 != 0 {
        let pad = 4 - (data.len() % 4);
        data.resize(data.len() + pad, 0);
    }
    append_tagged_block(extra, version, b"luni", &data, 1);
}

fn append_lsct_tagged_block(
    extra: &mut Vec<u8>,
    version: u16,
    group_type: u32,
    section_blend: Option<&[u8; 4]>,
) {
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&group_type.to_be_bytes());
    if let Some(bkey) = section_blend {
        data.extend_from_slice(b"8BIM");
        data.extend_from_slice(bkey);
    }
    append_tagged_block(extra, version, b"lsct", &data, 1);
}

fn append_iopa_and_lfx2_blocks(
    extra: &mut Vec<u8>,
    version: u16,
    layer: &Layer,
    patterns: &mut Vec<PsdPattern>,
    ox: i32,
    oy: i32,
    pixel_rect: Option<[i32; 4]>,
) {
    if let LayerKind::Adjustment { ref spec } = layer.kind {
        let (akey, mut apayload) = encode_adjustment_block(spec);
        if apayload.len() % 4 != 0 {
            let pad = 4 - (apayload.len() % 4);
            apayload.resize(apayload.len() + pad, 0);
        }
        append_tagged_block(extra, version, akey, &apayload, 1);
    }
    if let Some(ref meta) = layer.psd_meta {
        if let Some(ref pf) = meta.pattern_fill {
            let norm_pf = ensure_pattern_registered(pf, patterns);
            let mut ptfl_bytes = encode_ptfl_fill_block(&norm_pf);
            if ptfl_bytes.len() % 4 != 0 {
                let pad = 4 - (ptfl_bytes.len() % 4);
                ptfl_bytes.resize(ptfl_bytes.len() + pad, 0);
            }
            append_tagged_block(extra, version, b"PtFl", &ptfl_bytes, 1);
        }
        let fxrp_pt = meta.reference_point.or_else(|| {
            if meta.pattern_fill.is_some() {
                Some((f64::from(layer.x), f64::from(layer.y)))
            } else {
                None
            }
        });
        if let Some((rx, ry)) = fxrp_pt {
            let mut fxrp = Vec::with_capacity(16);
            fxrp.extend_from_slice(&rx.to_be_bytes());
            fxrp.extend_from_slice(&ry.to_be_bytes());
            append_tagged_block(extra, version, b"fxrp", &fxrp, 1);
        }
    }
    if let Some(ref vm) = layer.vector_mask {
        let mut vpayload = encode_vmsk_block(vm);
        if vpayload.len() % 4 != 0 {
            let pad = 4 - (vpayload.len() % 4);
            vpayload.resize(vpayload.len() + pad, 0);
        }
        append_tagged_block(extra, version, b"vmsk", &vpayload, 1);
    }
    if (layer.fill_opacity - 1.0).abs() > 1e-4 {
        let fop_u8 = (layer.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        append_tagged_block(extra, version, b"iOpa", &[fop_u8, 0, 0, 0], 1);
    }
    if !layer.styles.is_empty() {
        let mut styles_norm = layer.styles.clone();
        for po in &mut styles_norm.pattern_overlays {
            po.spec = ensure_pattern_registered(&po.spec, patterns);
        }
        for st in &mut styles_norm.strokes {
            if let StyleFill::Pattern(ref pf) = st.fill {
                st.fill = StyleFill::Pattern(ensure_pattern_registered(pf, patterns));
            }
        }
        let payload = encode_lfx2_payload(&styles_norm);
        append_tagged_block(extra, version, b"lfx2", &payload, 1);
    }
    if let Some(ref meta) = layer.psd_meta {
        if let Some(lyid) = meta.layer_id {
            append_tagged_block(extra, version, b"lyid", &lyid.to_be_bytes(), 1);
        }
        if meta.color_tag != 0 {
            let mut cbuf = [0_u8; 8];
            cbuf[0..2].copy_from_slice(&meta.color_tag.to_be_bytes());
            append_tagged_block(extra, version, b"lclr", &cbuf, 1);
        }
        if !meta.blend_clipped_as_group {
            append_tagged_block(extra, version, b"clbl", &[0_u8, 0, 0, 0], 1);
        }
        if meta.knockout != 0 {
            append_tagged_block(extra, version, b"knko", &[meta.knockout, 0, 0, 0], 1);
        }
        if let Some(ref ti) = meta.text_info {
            let mut ti_shifted = ti.clone();
            ti_shifted.transform[4] += f64::from(ox);
            ti_shifted.transform[5] += f64::from(oy);
            let rwh = Some((
                f64::from(layer.surface.width.max(1)),
                f64::from(layer.surface.height.max(1)),
            ));
            let mut tp = encode_tysh_block_with_bounds(&ti_shifted, pixel_rect, rwh);
            if tp.len() % 4 != 0 {
                let pad = 4 - (tp.len() % 4);
                tp.resize(tp.len() + pad, 0);
            }
            append_tagged_block(extra, version, b"TySh", &tp, 1);
        }
        if let Some(ref so) = meta.smart_object {
            let mut sp = encode_sold_block(so);
            if sp.len() % 4 != 0 {
                let pad = 4 - (sp.len() % 4);
                sp.resize(sp.len() + pad, 0);
            }
            append_tagged_block(extra, version, b"SoLd", &sp, 1);
        }
    }
}

fn append_image_resource_block_named(buf: &mut Vec<u8>, res_id: u16, name: &str, data: &[u8]) {
    buf.extend_from_slice(b"8BIM");
    buf.extend_from_slice(&res_id.to_be_bytes());
    let nb: Vec<u8> = name.bytes().take(255).collect();
    buf.push(nb.len() as u8);
    buf.extend_from_slice(&nb);
    if (1 + nb.len()) % 2 != 0 {
        buf.push(0);
    }
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
    if data.len() % 2 != 0 {
        buf.push(0);
    }
}

fn append_image_resource_block(buf: &mut Vec<u8>, res_id: u16, data: &[u8]) {
    append_image_resource_block_named(buf, res_id, "", data);
}

fn append_pascal_name_padded4(extra: &mut Vec<u8>, name: &str) {
    let ascii: Vec<u8> = name
        .bytes()
        .map(|b| if b.is_ascii() { b } else { b'_' })
        .take(255)
        .collect();
    let nlen = ascii.len();
    extra.push(nlen as u8);
    extra.extend_from_slice(&ascii);
    let pad = (4 - ((1 + nlen) % 4)) % 4;
    extra.resize(extra.len() + pad, 0);
}

/// Encode an Adobe Photoshop `.psd` (`version = 1`, max `30,000` px) OR 64-bit Large Document `.psb`
/// (`version = 2`, max `300,000` px), modeled 1-to-1 on GIMP `plug-ins/file-psd/psd-export.c` & Adobe spec!
pub fn encode_psd_version_bytes(scene: &CanvasScene, version: u16) -> Result<Vec<u8>, String> {
    if version != 1 && version != 2 {
        return Err(format!("Unsupported PSD/PSB export version {version} (expected 1 or 2)"));
    }
    let st = &scene.current;
    let cw = st.width.max(1);
    let ch = st.height.max(1);
    let max_dim = if version == 2 { PSB_V2_MAX_DIM } else { PSD_V1_MAX_DIM };
    if cw > max_dim || ch > max_dim {
        return Err(format!(
            "{} dimensions {cw}x{ch} exceed {max_dim} px format limit{}",
            if version == 2 { "PSB" } else { "PSD" },
            if version == 1 {
                " (export as .psb for up to 300,000 px)"
            } else {
                ""
            }
        ));
    }

    let mut entries = Vec::new();
    collect_psd_entries(&st.layers, 0, 0, &mut entries);

    // Gather all document-level `Patt` patterns (explicitly defined + auto-discovered on layers/styles)
    let mut all_patterns = st.patterns.clone();
    collect_patterns_from_layers(&st.layers, &mut all_patterns);

    let mut out = Vec::new();
    // 1. File Header (26 bytes: `8BPS`, `version` = 1 or 2)
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&version.to_be_bytes());
    out.extend_from_slice(&[0_u8; 6]);
    out.extend_from_slice(&4_u16.to_be_bytes()); // RGBA 4 channels
    out.extend_from_slice(&ch.to_be_bytes());
    out.extend_from_slice(&cw.to_be_bytes());
    out.extend_from_slice(&8_u16.to_be_bytes()); // 8 bits per channel
    out.extend_from_slice(&3_u16.to_be_bytes()); // RGB mode = 3

    // 2. Color Mode Data Section
    out.extend_from_slice(&0_u32.to_be_bytes());

    // 3. Image Resources (`1005` Resolution, `1032` Guides, `1037`/`1049`/`1042` Global Light, `1025`/`2000+` Paths)
    let mut img_res = Vec::new();
    let mut res_1005 = Vec::with_capacity(16);
    res_1005.extend_from_slice(&((st.resolution_ppi.0.max(1.0) * 65536.0).round() as i32).to_be_bytes());
    res_1005.extend_from_slice(&1_u16.to_be_bytes());
    res_1005.extend_from_slice(&1_u16.to_be_bytes());
    res_1005.extend_from_slice(&((st.resolution_ppi.1.max(1.0) * 65536.0).round() as i32).to_be_bytes());
    res_1005.extend_from_slice(&1_u16.to_be_bytes());
    res_1005.extend_from_slice(&1_u16.to_be_bytes());
    append_image_resource_block(&mut img_res, 1005, &res_1005);

    if !st.guides.is_empty() {
        let mut gbuf = Vec::with_capacity(16 + st.guides.len() * 5);
        gbuf.extend_from_slice(&1_u32.to_be_bytes());
        gbuf.extend_from_slice(&576_u32.to_be_bytes());
        gbuf.extend_from_slice(&576_u32.to_be_bytes());
        gbuf.extend_from_slice(&(st.guides.len() as u32).to_be_bytes());
        for g in &st.guides {
            gbuf.extend_from_slice(&((g.position_px * 32.0).round() as i32).to_be_bytes());
            gbuf.push(if g.vertical { 0 } else { 1 });
        }
        append_image_resource_block(&mut img_res, 1032, &gbuf);
    }

    let gl_ang = st.global_light_angle.round() as i32;
    let gl_alt = st.global_light_altitude.round() as i32;
    append_image_resource_block(&mut img_res, 1037, &gl_ang.to_be_bytes());
    append_image_resource_block(&mut img_res, 1049, &gl_alt.to_be_bytes());
    append_image_resource_block(&mut img_res, 1042, &[u8::from(st.effects_visible)]);

    let mut next_saved_path_id = 2000_u16;
    for dp in &st.document_paths {
        let raw_recs = encode_raw_path_records(&dp.subpaths);
        let rid = if dp.is_working_path {
            1025
        } else if (2000..=2998).contains(&dp.resource_id) {
            dp.resource_id
        } else {
            let id = next_saved_path_id;
            next_saved_path_id = (next_saved_path_id + 1).min(2998);
            id
        };
        let pname = if dp.is_working_path { "" } else { dp.name.as_str() };
        append_image_resource_block_named(&mut img_res, rid, pname, &raw_recs);
    }
    out.extend_from_slice(&(img_res.len() as u32).to_be_bytes());
    out.extend_from_slice(&img_res);

    // 4. Layer and Mask Information Section (`u32` length in PSD v1, `u64` 8-byte length in PSB v2!)
    let mut layer_info = Vec::new();
    if !entries.is_empty() {
        let layer_count = entries.len() as i16;
        layer_info.extend_from_slice(&(-layer_count).to_be_bytes());

        let mut channel_blobs: Vec<Vec<Vec<u8>>> = Vec::with_capacity(entries.len());

        for entry in &entries {
            match entry {
                PsdExportEntry::GroupEndMarker => {
                    let empty_ch = encode_psd_rle_channel_v(&[], 0, 0, version);
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&4_u16.to_be_bytes());
                    for ch_id in [0_i16, 1, 2, -1] {
                        layer_info.extend_from_slice(&ch_id.to_be_bytes());
                        write_psd_len(&mut layer_info, empty_ch.len(), version);
                    }
                    layer_info.extend_from_slice(b"8BIM");
                    layer_info.extend_from_slice(b"norm");
                    layer_info.push(255);
                    layer_info.push(0);
                    layer_info.push(0x18);
                    layer_info.push(0);

                    let mut extra = Vec::new();
                    extra.extend_from_slice(&0_u32.to_be_bytes());
                    extra.extend_from_slice(&0_u32.to_be_bytes());
                    append_pascal_name_padded4(&mut extra, "</Layer group>");
                    append_luni_tagged_block(&mut extra, version, "</Layer group>");
                    append_lsct_tagged_block(&mut extra, version, 3, None);

                    layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                    layer_info.extend_from_slice(&extra);
                    channel_blobs.push(vec![
                        empty_ch.clone(),
                        empty_ch.clone(),
                        empty_ch.clone(),
                        empty_ch,
                    ]);
                }
                PsdExportEntry::GroupStartHeader { layer, isolated } => {
                    let empty_ch = encode_psd_rle_channel_v(&[], 0, 0, version);
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&0_i32.to_be_bytes());
                    layer_info.extend_from_slice(&4_u16.to_be_bytes());
                    for ch_id in [0_i16, 1, 2, -1] {
                        layer_info.extend_from_slice(&ch_id.to_be_bytes());
                        write_psd_len(&mut layer_info, empty_ch.len(), version);
                    }
                    let is_pass_through = !*isolated
                        && matches!(layer.blend_mode, crate::app::operations::layer_modes::BlendMode::Normal)
                        && (layer.opacity - 1.0).abs() < 1e-5;
                    let section_key: &[u8; 4] = if is_pass_through {
                        b"pass"
                    } else {
                        layer.blend_mode.psd_key()
                    };
                    layer_info.extend_from_slice(b"8BIM");
                    layer_info.extend_from_slice(b"norm");
                    let op_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                    layer_info.push(op_u8);
                    layer_info.push(u8::from(layer.clip_to.is_some()));
                    let flags: u8 = 0x18 | if layer.visible { 0 } else { 0x02 };
                    layer_info.push(flags);
                    layer_info.push(0);

                    let mut extra = Vec::new();
                    extra.extend_from_slice(&0_u32.to_be_bytes());
                    extra.extend_from_slice(&0_u32.to_be_bytes());
                    append_pascal_name_padded4(&mut extra, &layer.name);
                    append_luni_tagged_block(&mut extra, version, &layer.name);
                    append_lsct_tagged_block(&mut extra, version, 1, Some(section_key));
                    append_iopa_and_lfx2_blocks(&mut extra, version, layer, &mut all_patterns, 0, 0, None);

                    layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                    layer_info.extend_from_slice(&extra);
                    channel_blobs.push(vec![
                        empty_ch.clone(),
                        empty_ch.clone(),
                        empty_ch.clone(),
                        empty_ch,
                    ]);
                }
                PsdExportEntry::Leaf { layer, ox, oy } => {
                    let is_adj = matches!(layer.kind, LayerKind::Adjustment { .. });
                    let is_ptfl = layer
                        .psd_meta
                        .as_ref()
                        .is_some_and(|m| m.pattern_fill.is_some());

                    if is_adj || is_ptfl {
                        // Adjustment & `PtFl` Pattern Fill layers use `0x0` pixel rect + `flags = 0x18` + optional `-2` user mask!
                        let empty_ch = encode_psd_rle_channel_v(&[], 0, 0, version);
                        let mask_rle = if is_adj && layer.surface.allocated_tile_count() > 0 {
                            let mw = cw as usize;
                            let mh = ch as usize;
                            let mut m_raw = Vec::with_capacity(mw * mh);
                            for gy in 0..ch as i32 {
                                for gx in 0..cw as i32 {
                                    let a = layer
                                        .surface
                                        .get(gx - (layer.x + *ox), gy - (layer.y + *oy))
                                        .0[3];
                                    m_raw.push((a.clamp(0.0, 1.0) * 255.0).round() as u8);
                                }
                            }
                            Some(encode_psd_rle_channel_v(&m_raw, mw, mh, version))
                        } else if is_ptfl {
                            if let Some(ref um) = layer
                                .psd_meta
                                .as_ref()
                                .and_then(|m| m.pattern_user_mask.as_ref())
                            {
                                let mw = cw as usize;
                                let mh = ch as usize;
                                let mut m_raw = Vec::with_capacity(mw * mh);
                                for gy in 0..ch as i32 {
                                    for gx in 0..cw as i32 {
                                        let a = um.0.get(gx, gy).0[3];
                                        m_raw.push((a.clamp(0.0, 1.0) * 255.0).round() as u8);
                                    }
                                }
                                Some(encode_psd_rle_channel_v(&m_raw, mw, mh, version))
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        layer_info.extend_from_slice(&0_i32.to_be_bytes());
                        layer_info.extend_from_slice(&0_i32.to_be_bytes());
                        layer_info.extend_from_slice(&0_i32.to_be_bytes());
                        layer_info.extend_from_slice(&0_i32.to_be_bytes());

                        let ch_cnt: u16 = if mask_rle.is_some() { 5 } else { 4 };
                        layer_info.extend_from_slice(&ch_cnt.to_be_bytes());
                        for ch_id in [0_i16, 1, 2, -1] {
                            layer_info.extend_from_slice(&ch_id.to_be_bytes());
                            write_psd_len(&mut layer_info, empty_ch.len(), version);
                        }
                        if let Some(ref mrle) = mask_rle {
                            layer_info.extend_from_slice(&(-2_i16).to_be_bytes());
                            write_psd_len(&mut layer_info, mrle.len(), version);
                        }

                        layer_info.extend_from_slice(b"8BIM");
                        layer_info.extend_from_slice(layer.blend_mode.psd_key());
                        let op_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                        layer_info.push(op_u8);
                        layer_info.push(u8::from(layer.clip_to.is_some()));
                        let flags: u8 = 0x18 | if layer.visible { 0 } else { 0x02 };
                        layer_info.push(flags);
                        layer_info.push(0);

                        let mut extra = Vec::new();
                        if mask_rle.is_some() {
                            extra.extend_from_slice(&20_u32.to_be_bytes());
                            extra.extend_from_slice(&0_i32.to_be_bytes());
                            extra.extend_from_slice(&0_i32.to_be_bytes());
                            extra.extend_from_slice(&(ch as i32).to_be_bytes());
                            extra.extend_from_slice(&(cw as i32).to_be_bytes());
                            extra.extend_from_slice(&[0_u8, 0, 0, 0]);
                        } else {
                            extra.extend_from_slice(&0_u32.to_be_bytes());
                        }
                        extra.extend_from_slice(&0_u32.to_be_bytes());
                        append_pascal_name_padded4(&mut extra, &layer.name);
                        append_luni_tagged_block(&mut extra, version, &layer.name);
                        append_iopa_and_lfx2_blocks(&mut extra, version, layer, &mut all_patterns, *ox, *oy, None);

                        layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                        layer_info.extend_from_slice(&extra);

                        let mut planes = vec![
                            empty_ch.clone(),
                            empty_ch.clone(),
                            empty_ch.clone(),
                            empty_ch,
                        ];
                        if let Some(mrle) = mask_rle {
                            planes.push(mrle);
                        }
                        channel_blobs.push(planes);
                    } else {
                        let gx_base = layer.x + *ox;
                        let gy_base = layer.y + *oy;
                        let x0 = gx_base.clamp(0, cw as i32);
                        let y0 = gy_base.clamp(0, ch as i32);
                        let x1 = (gx_base + layer.surface.width as i32).clamp(x0, cw as i32);
                        let y1 = (gy_base + layer.surface.height as i32).clamp(y0, ch as i32);
                        let lw = (x1 - x0).max(0) as usize;
                        let lh = (y1 - y0).max(0) as usize;

                        let mut r_raw = Vec::with_capacity(lw * lh);
                        let mut g_raw = Vec::with_capacity(lw * lh);
                        let mut b_raw = Vec::with_capacity(lw * lh);
                        let mut a_raw = Vec::with_capacity(lw * lh);
                        for gy in y0..y1 {
                            for gx in x0..x1 {
                                let srgb = layer
                                    .surface
                                    .get(gx - gx_base, gy - gy_base)
                                    .to_srgb8_dithered(gx as usize, gy as usize);
                                r_raw.push(srgb.0[0]);
                                g_raw.push(srgb.0[1]);
                                b_raw.push(srgb.0[2]);
                                a_raw.push(srgb.0[3]);
                            }
                        }

                        let r_rle = encode_psd_rle_channel_v(&r_raw, lw, lh, version);
                        let g_rle = encode_psd_rle_channel_v(&g_raw, lw, lh, version);
                        let b_rle = encode_psd_rle_channel_v(&b_raw, lw, lh, version);
                        let a_rle = encode_psd_rle_channel_v(&a_raw, lw, lh, version);

                        layer_info.extend_from_slice(&y0.to_be_bytes());
                        layer_info.extend_from_slice(&x0.to_be_bytes());
                        layer_info.extend_from_slice(&y1.to_be_bytes());
                        layer_info.extend_from_slice(&x1.to_be_bytes());

                        layer_info.extend_from_slice(&4_u16.to_be_bytes());
                        for (ch_id, blob) in [(0_i16, &r_rle), (1, &g_rle), (2, &b_rle), (-1, &a_rle)] {
                            layer_info.extend_from_slice(&ch_id.to_be_bytes());
                            write_psd_len(&mut layer_info, blob.len(), version);
                        }

                        layer_info.extend_from_slice(b"8BIM");
                        layer_info.extend_from_slice(layer.blend_mode.psd_key());
                        let op_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                        layer_info.push(op_u8);
                        layer_info.push(u8::from(layer.clip_to.is_some()));
                        let flags: u8 = if layer.visible { 0 } else { 0x02 };
                        layer_info.push(flags);
                        layer_info.push(0);

                        let mut extra = Vec::new();
                        extra.extend_from_slice(&0_u32.to_be_bytes());
                        extra.extend_from_slice(&0_u32.to_be_bytes());
                        append_pascal_name_padded4(&mut extra, &layer.name);
                        append_luni_tagged_block(&mut extra, version, &layer.name);
                        append_iopa_and_lfx2_blocks(&mut extra, version, layer, &mut all_patterns, *ox, *oy, Some([x0, y0, x1, y1]));

                        layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                        layer_info.extend_from_slice(&extra);

                        channel_blobs.push(vec![r_rle, g_rle, b_rle, a_rle]);
                    }
                }
            }
        }

        for planes in &channel_blobs {
            for plane in planes {
                layer_info.extend_from_slice(plane);
            }
        }
        if layer_info.len() % 2 != 0 {
            layer_info.push(0);
        }
    }

    let mut lmi_section = Vec::new();
    if !entries.is_empty() || !all_patterns.is_empty() {
        write_psd_len(&mut lmi_section, layer_info.len(), version);
        lmi_section.extend_from_slice(&layer_info);
        // Global Layer Mask Info (`0_u32`)
        lmi_section.extend_from_slice(&0_u32.to_be_bytes());
        // Global Additional Layer Information (`Patt` VirtualMemoryArrayList, 4-byte block padding)
        if !all_patterns.is_empty() {
            let patt_payload = encode_patt_block(&all_patterns);
            append_tagged_block(&mut lmi_section, version, b"Patt", &patt_payload, 4);
        }
    }
    write_psd_len(&mut out, lmi_section.len(), version);
    out.extend_from_slice(&lmi_section);

    // 5. Merged Image Data Section — Streaming Scanline PackBits RLE (`u16` counts in PSD v1; `u32` counts in PSB v2)
    let flat = scene.flatten();
    let w_usize = cw as usize;
    let h_usize = ch as usize;
    let mut r_rows: Vec<Vec<u8>> = Vec::with_capacity(h_usize);
    let mut g_rows: Vec<Vec<u8>> = Vec::with_capacity(h_usize);
    let mut b_rows: Vec<Vec<u8>> = Vec::with_capacity(h_usize);
    let mut a_rows: Vec<Vec<u8>> = Vec::with_capacity(h_usize);
    let mut r_line = vec![0_u8; w_usize];
    let mut g_line = vec![0_u8; w_usize];
    let mut b_line = vec![0_u8; w_usize];
    let mut a_line = vec![0_u8; w_usize];
    let has_neg_layer_count = !entries.is_empty();

    for y in 0..h_usize {
        for x in 0..w_usize {
            let c = flat.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            let a = u32::from(c.0[3]);
            // GIMP `psd-export.c` line 2359: blend merged RGB against white when `layer_count < 0`!
            let blend_white = |ch_v: u8| -> u8 {
                if !has_neg_layer_count || a == 255 {
                    ch_v
                } else {
                    (((u32::from(ch_v) * a + 128) / 255) + (255 - a)).min(255) as u8
                }
            };
            r_line[x] = blend_white(c.0[0]);
            g_line[x] = blend_white(c.0[1]);
            b_line[x] = blend_white(c.0[2]);
            a_line[x] = c.0[3];
        }
        r_rows.push(packbits_encode_row(&r_line));
        g_rows.push(packbits_encode_row(&g_line));
        b_rows.push(packbits_encode_row(&b_line));
        a_rows.push(packbits_encode_row(&a_line));
    }

    out.extend_from_slice(&1_u16.to_be_bytes()); // Compression = 1 (PackBits RLE)
    let all_planes = [&r_rows, &g_rows, &b_rows, &a_rows];
    if version == 2 {
        for plane in all_planes {
            for row in plane {
                out.extend_from_slice(&(row.len() as u32).to_be_bytes());
            }
        }
    } else {
        for plane in all_planes {
            for row in plane {
                out.extend_from_slice(&(row.len() as u16).to_be_bytes());
            }
        }
    }
    for plane in all_planes {
        for row in plane {
            out.extend_from_slice(row);
        }
    }
    Ok(out)
}

/// Encode a PackBits RLE-compressed multi-layer Adobe Photoshop `.psd` file (`8BPS` v1),
/// automatically promoting to `.psb` (`version = 2`) if canvas width or height exceeds `30,000` px
/// (matching GIMP `psd-export.c` line 2610)!
pub fn encode_psd_bytes(scene: &CanvasScene) -> Vec<u8> {
    let ver = if scene.current.width > PSD_V1_MAX_DIM || scene.current.height > PSD_V1_MAX_DIM {
        2
    } else {
        1
    };
    encode_psd_version_bytes(scene, ver).unwrap_or_default()
}

/// Encode a 64-bit Adobe Photoshop Large Document Format `.psb` file (`8BPS` `version = 2`, up to `300,000` px).
pub fn encode_psb_bytes(scene: &CanvasScene) -> Vec<u8> {
    encode_psd_version_bytes(scene, 2).unwrap_or_default()
}

