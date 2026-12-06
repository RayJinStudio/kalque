//! Multi-format exporters: PNG, JPEG, Lossless WebP (`.webp`), PackBits RLE Adobe `.psd` (`8BPS` with `luni` Unicode,
//! `lsct` groups, `iOpa` Fill Opacity, Image Resources `1037`/`1042`/`1049`, and `lfx2` ActionDescriptor Layer Styles),
//! GIMP `.gbr`, and `.svg`.

use crate::psd_adj_vec::{encode_adjustment_block, encode_raw_path_records, encode_vmsk_block};
use crate::psd_fx::encode_lfx2_payload;
use crate::psd_smart_text::{encode_sold_block, encode_tysh_block};
use crate::scene::{CanvasScene, Layer, LayerKind};
use crate::shapes::encode_gbr_v2_bytes;
use crate::tile::TileSurface;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ExportBlob {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Encode a `TileSurface` to 8-bit RGBA PNG bytes in memory.
pub fn encode_png_bytes(surf: &TileSurface) -> Result<Vec<u8>, String> {
    let w = surf.width;
    let h = surf.height;
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let srgb = surf.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            rgba.extend_from_slice(&srgb.0);
        }
    }
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG write header error: {e}"))?;
        writer
            .write_image_data(&rgba)
            .map_err(|e| format!("PNG write data error: {e}"))?;
    }
    Ok(buf)
}

/// Encode a `TileSurface` to 8-bit RGB JPEG (`.jpg`/`.jpeg`) bytes in memory with configurable `quality` (`1..=100`).
pub fn encode_jpeg_bytes(surf: &TileSurface, quality: u8) -> Result<Vec<u8>, String> {
    let w = surf.width;
    let h = surf.height;
    if w > u32::from(u16::MAX) || h > u32::from(u16::MAX) {
        return Err(format!("JPEG dimensions {w}x{h} exceed 65535 maximum"));
    }
    let q = quality.clamp(1, 100);
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let srgb = surf.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            rgb.push(srgb.0[0]);
            rgb.push(srgb.0[1]);
            rgb.push(srgb.0[2]);
        }
    }
    let mut buf = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut buf, q);
    encoder
        .encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("JPEG encode error: {e}"))?;
    Ok(buf)
}

/// Encode a `TileSurface` to lossless RGBA8 WebP (`.webp`) bytes in pure Rust (`image-webp`).
pub fn encode_webp_bytes(surf: &TileSurface) -> Result<Vec<u8>, String> {
    let w = surf.width;
    let h = surf.height;
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let srgb = surf.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            rgba.extend_from_slice(&srgb.0);
        }
    }
    let mut buf = Vec::new();
    let encoder = image_webp::WebPEncoder::new(&mut buf);
    encoder
        .encode(&rgba, w, h, image_webp::ColorType::Rgba8)
        .map_err(|e| format!("WebP encode error: {e}"))?;
    Ok(buf)
}

/// Apple / Adobe Photoshop PackBits RLE scanline encoder (`compression = 1`).
pub fn packbits_encode_row(row: &[u8]) -> Vec<u8> {
    let n = row.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n + (n / 128) + 2);
    let mut i = 0;
    while i < n {
        let b = row[i];
        let mut run = 1;
        while i + run < n && row[i + run] == b && run < 128 {
            run += 1;
        }
        if run >= 3 || (run == 2 && i + 2 == n) {
            out.push((257 - run) as u8);
            out.push(b);
            i += run;
        } else {
            let lit_start = i;
            let mut lit_len = 0;
            while i < n && lit_len < 128 {
                if i + 2 < n && row[i] == row[i + 1] && row[i] == row[i + 2] {
                    break;
                }
                i += 1;
                lit_len += 1;
            }
            out.push((lit_len - 1) as u8);
            out.extend_from_slice(&row[lit_start..lit_start + lit_len]);
        }
    }
    out
}

/// PackBits RLE scanline decoder (`decode_packbits` in GIMP `psd-util.c`).
pub fn packbits_decode_row(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0;
    while i < encoded.len() && out.len() < expected_len {
        let hdr = encoded[i] as i8;
        i += 1;
        if hdr >= 0 {
            let count = (hdr as usize) + 1;
            if i + count > encoded.len() {
                return Err("Truncated PackBits literal run".to_string());
            }
            let take = count.min(expected_len - out.len());
            out.extend_from_slice(&encoded[i..i + take]);
            i += count;
        } else if hdr != -128 {
            let count = (1 - isize::from(hdr)) as usize;
            if i >= encoded.len() {
                return Err("Truncated PackBits repeat byte".to_string());
            }
            let val = encoded[i];
            i += 1;
            let take = count.min(expected_len - out.len());
            out.resize(out.len() + take, val);
        }
    }
    Ok(out)
}

fn encode_psd_rle_channel(plane: &[u8], width: usize, height: usize) -> Vec<u8> {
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
    let mut blob = Vec::with_capacity(2 + height * 2 + total_payload);
    blob.extend_from_slice(&1_u16.to_be_bytes()); // compression = 1 (PackBits RLE)
    for r in &rows {
        blob.extend_from_slice(&(r.len() as u16).to_be_bytes());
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

fn append_luni_tagged_block(extra: &mut Vec<u8>, name: &str) {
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
    extra.extend_from_slice(b"8BIM");
    extra.extend_from_slice(b"luni");
    extra.extend_from_slice(&(data.len() as u32).to_be_bytes());
    extra.extend_from_slice(&data);
}

fn append_lsct_tagged_block(extra: &mut Vec<u8>, group_type: u32, section_blend: Option<&[u8; 4]>) {
    extra.extend_from_slice(b"8BIM");
    extra.extend_from_slice(b"lsct");
    if let Some(bkey) = section_blend {
        extra.extend_from_slice(&12_u32.to_be_bytes());
        extra.extend_from_slice(&group_type.to_be_bytes());
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(bkey);
    } else {
        extra.extend_from_slice(&4_u32.to_be_bytes());
        extra.extend_from_slice(&group_type.to_be_bytes());
    }
}

fn append_iopa_and_lfx2_blocks(extra: &mut Vec<u8>, layer: &Layer) {
    if let LayerKind::Adjustment { ref spec } = layer.kind {
        let (akey, mut apayload) = encode_adjustment_block(spec);
        if apayload.len() % 4 != 0 {
            let pad = 4 - (apayload.len() % 4);
            apayload.resize(apayload.len() + pad, 0);
        }
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(akey);
        extra.extend_from_slice(&(apayload.len() as u32).to_be_bytes());
        extra.extend_from_slice(&apayload);
    }
    if let Some(ref vm) = layer.vector_mask {
        let vpayload = encode_vmsk_block(vm);
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(b"vmsk");
        extra.extend_from_slice(&(vpayload.len() as u32).to_be_bytes());
        extra.extend_from_slice(&vpayload);
    }
    if (layer.fill_opacity - 1.0).abs() > 1e-4 {
        let fop_u8 = (layer.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(b"iOpa");
        extra.extend_from_slice(&4_u32.to_be_bytes());
        extra.extend_from_slice(&[fop_u8, 0, 0, 0]);
    }
    if !layer.styles.is_empty() {
        let payload = encode_lfx2_payload(&layer.styles);
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(b"lfx2");
        extra.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        extra.extend_from_slice(&payload);
    }
    if let Some(ref meta) = layer.psd_meta {
        if let Some(lyid) = meta.layer_id {
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(b"lyid");
            extra.extend_from_slice(&4_u32.to_be_bytes());
            extra.extend_from_slice(&lyid.to_be_bytes());
        }
        if meta.color_tag != 0 {
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(b"lclr");
            extra.extend_from_slice(&8_u32.to_be_bytes());
            extra.extend_from_slice(&meta.color_tag.to_be_bytes());
            extra.extend_from_slice(&[0_u8; 6]);
        }
        if !meta.blend_clipped_as_group {
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(b"clbl");
            extra.extend_from_slice(&4_u32.to_be_bytes());
            extra.extend_from_slice(&[0_u8, 0, 0, 0]);
        }
        if meta.knockout != 0 {
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(b"knko");
            extra.extend_from_slice(&4_u32.to_be_bytes());
            extra.extend_from_slice(&[meta.knockout, 0, 0, 0]);
        }
        if let Some(ref ti) = meta.text_info {
            let mut tp = encode_tysh_block(ti);
            if tp.len() % 4 != 0 {
                let pad = 4 - (tp.len() % 4);
                tp.resize(tp.len() + pad, 0);
            }
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(b"TySh");
            extra.extend_from_slice(&(tp.len() as u32).to_be_bytes());
            extra.extend_from_slice(&tp);
        }
        if let Some(ref so) = meta.smart_object {
            let mut sp = encode_sold_block(so);
            if sp.len() % 4 != 0 {
                let pad = 4 - (sp.len() % 4);
                sp.resize(sp.len() + pad, 0);
            }
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(b"SoLd");
            extra.extend_from_slice(&(sp.len() as u32).to_be_bytes());
            extra.extend_from_slice(&sp);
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

/// Encode a PackBits RLE-compressed multi-layer Adobe Photoshop `.psd` file (`8BPS` v1),
/// preserving nested `lsct` layer groups, `luni` UTF-16BE Unicode names, `iOpa` Fill Opacity,
/// `lfx2` ActionDescriptor Layer Styles, Global Lighting (`1037`/`1049`), and clipping flags!
pub fn encode_psd_bytes(scene: &CanvasScene) -> Vec<u8> {
    let st = &scene.current;
    let cw = st.width;
    let ch = st.height;
    let mut entries = Vec::new();
    collect_psd_entries(&st.layers, 0, 0, &mut entries);

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1_u16.to_be_bytes());
    out.extend_from_slice(&[0_u8; 6]);
    out.extend_from_slice(&4_u16.to_be_bytes());
    out.extend_from_slice(&ch.to_be_bytes());
    out.extend_from_slice(&cw.to_be_bytes());
    out.extend_from_slice(&8_u16.to_be_bytes());
    out.extend_from_slice(&3_u16.to_be_bytes());

    out.extend_from_slice(&0_u32.to_be_bytes()); // Color Mode Data

    // Section 3: Image Resources (`1005` Resolution, `1032` Guides, `1037`/`1049`/`1042` Global Light, `1025`/`2000+` Paths)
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

    let mut layer_info = Vec::new();
    let layer_count = entries.len() as i16;
    layer_info.extend_from_slice(&(-layer_count).to_be_bytes());

    let mut channel_blobs: Vec<Vec<Vec<u8>>> = Vec::with_capacity(entries.len());

    for entry in &entries {
        match entry {
            PsdExportEntry::GroupEndMarker => {
                let empty_ch = encode_psd_rle_channel(&[], 0, 0);
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&4_u16.to_be_bytes());
                for ch_id in [0_i16, 1, 2, -1] {
                    layer_info.extend_from_slice(&ch_id.to_be_bytes());
                    layer_info.extend_from_slice(&(empty_ch.len() as u32).to_be_bytes());
                }
                layer_info.extend_from_slice(b"8BIM");
                layer_info.extend_from_slice(b"norm");
                layer_info.push(255);
                layer_info.push(0);
                layer_info.push(0x18); // pixel data irrelevant flag (`psd-export.c`)
                layer_info.push(0);

                let mut extra = Vec::new();
                extra.extend_from_slice(&0_u32.to_be_bytes());
                extra.extend_from_slice(&0_u32.to_be_bytes());
                append_pascal_name_padded4(&mut extra, "</Layer group>");
                append_luni_tagged_block(&mut extra, "</Layer group>");
                append_lsct_tagged_block(&mut extra, 3, None);

                layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                layer_info.extend_from_slice(&extra);
                channel_blobs.push(vec![empty_ch.clone(), empty_ch.clone(), empty_ch.clone(), empty_ch]);
            }
            PsdExportEntry::GroupStartHeader { layer, isolated } => {
                let empty_ch = encode_psd_rle_channel(&[], 0, 0);
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&0_i32.to_be_bytes());
                layer_info.extend_from_slice(&4_u16.to_be_bytes());
                for ch_id in [0_i16, 1, 2, -1] {
                    layer_info.extend_from_slice(&ch_id.to_be_bytes());
                    layer_info.extend_from_slice(&(empty_ch.len() as u32).to_be_bytes());
                }
                let is_pass_through = !*isolated
                    && matches!(layer.blend_mode, crate::color::BlendMode::Normal)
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
                append_luni_tagged_block(&mut extra, &layer.name);
                append_lsct_tagged_block(&mut extra, 1, Some(section_key));
                append_iopa_and_lfx2_blocks(&mut extra, layer);

                layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                layer_info.extend_from_slice(&extra);
                channel_blobs.push(vec![empty_ch.clone(), empty_ch.clone(), empty_ch.clone(), empty_ch]);
            }
            PsdExportEntry::Leaf { layer, ox, oy } => {
                if matches!(layer.kind, LayerKind::Adjustment { .. }) {
                    // Adjustment layers have 0x0 pixel rect in PSD; optional `-2` user mask channel if `layer.surface` has tiles!
                    let empty_ch = encode_psd_rle_channel(&[], 0, 0);
                    let has_mask = layer.surface.allocated_tile_count() > 0;
                    let mask_rle = if has_mask {
                        let mw = cw as usize;
                        let mh = ch as usize;
                        let mut m_raw = Vec::with_capacity(mw * mh);
                        for gy in 0..ch as i32 {
                            for gx in 0..cw as i32 {
                                let a = layer.surface.get(gx - (layer.x + *ox), gy - (layer.y + *oy)).0[3];
                                m_raw.push((a.clamp(0.0, 1.0) * 255.0).round() as u8);
                            }
                        }
                        Some(encode_psd_rle_channel(&m_raw, mw, mh))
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
                        layer_info.extend_from_slice(&(empty_ch.len() as u32).to_be_bytes());
                    }
                    if let Some(ref mrle) = mask_rle {
                        layer_info.extend_from_slice(&(-2_i16).to_be_bytes());
                        layer_info.extend_from_slice(&(mrle.len() as u32).to_be_bytes());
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
                    append_luni_tagged_block(&mut extra, &layer.name);
                    append_iopa_and_lfx2_blocks(&mut extra, layer);

                    layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
                    layer_info.extend_from_slice(&extra);

                    let mut planes = vec![empty_ch.clone(), empty_ch.clone(), empty_ch.clone(), empty_ch];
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

                    let r_rle = encode_psd_rle_channel(&r_raw, lw, lh);
                    let g_rle = encode_psd_rle_channel(&g_raw, lw, lh);
                    let b_rle = encode_psd_rle_channel(&b_raw, lw, lh);
                    let a_rle = encode_psd_rle_channel(&a_raw, lw, lh);

                    layer_info.extend_from_slice(&y0.to_be_bytes());
                    layer_info.extend_from_slice(&x0.to_be_bytes());
                    layer_info.extend_from_slice(&y1.to_be_bytes());
                    layer_info.extend_from_slice(&x1.to_be_bytes());

                    layer_info.extend_from_slice(&4_u16.to_be_bytes());
                    for (ch_id, blob) in [(0_i16, &r_rle), (1, &g_rle), (2, &b_rle), (-1, &a_rle)] {
                        layer_info.extend_from_slice(&ch_id.to_be_bytes());
                        layer_info.extend_from_slice(&(blob.len() as u32).to_be_bytes());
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
                    append_luni_tagged_block(&mut extra, &layer.name);
                    append_iopa_and_lfx2_blocks(&mut extra, layer);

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

    let mut lmi_section = Vec::new();
    if !entries.is_empty() {
        lmi_section.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
        lmi_section.extend_from_slice(&layer_info);
        lmi_section.extend_from_slice(&0_u32.to_be_bytes());
    }
    out.extend_from_slice(&(lmi_section.len() as u32).to_be_bytes());
    out.extend_from_slice(&lmi_section);

    // 5. Merged Image Data Section — PackBits RLE (`compression = 1`) across all 4 channels!
    let flat = scene.flatten();
    let w_usize = cw as usize;
    let h_usize = ch as usize;
    let npix = w_usize * h_usize;
    let mut r_all = Vec::with_capacity(npix);
    let mut g_all = Vec::with_capacity(npix);
    let mut b_all = Vec::with_capacity(npix);
    let mut a_all = Vec::with_capacity(npix);
    for y in 0..h_usize {
        for x in 0..w_usize {
            let c = flat.get(x as i32, y as i32).to_srgb8_dithered(x, y);
            let a = u32::from(c.0[3]);
            // GIMP `psd-export.c` line 2359: blend merged RGB against white (`layer_count < 0`)!
            let blend_white = |ch_v: u8| -> u8 {
                if a == 255 {
                    ch_v
                } else {
                    (((u32::from(ch_v) * a + 128) / 255) + (255 - a)).min(255) as u8
                }
            };
            r_all.push(blend_white(c.0[0]));
            g_all.push(blend_white(c.0[1]));
            b_all.push(blend_white(c.0[2]));
            a_all.push(c.0[3]);
        }
    }

    out.extend_from_slice(&1_u16.to_be_bytes()); // Compression = 1 (PackBits RLE)
    let mut all_rle_rows: Vec<Vec<u8>> = Vec::with_capacity(h_usize * 4);
    for plane in [&r_all, &g_all, &b_all, &a_all] {
        for y in 0..h_usize {
            all_rle_rows.push(packbits_encode_row(&plane[y * w_usize..(y + 1) * w_usize]));
        }
    }
    for row in &all_rle_rows {
        out.extend_from_slice(&(row.len() as u16).to_be_bytes());
    }
    for row in &all_rle_rows {
        out.extend_from_slice(row);
    }
    out
}

/// Export a clean vector SVG layout / technical spec blueprint of the scene.
pub fn encode_svg_blueprint(scene: &CanvasScene) -> String {
    let st = &scene.current;
    let bg = st.bg_color.to_srgb8_dithered(0, 0).0;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\">\n",
        st.width, st.height, st.width, st.height
    );
    svg.push_str(&format!(
        "  <rect width=\"{}\" height=\"{}\" fill=\"#{:02x}{:02x}{:02x}\"/>\n",
        st.width, st.height, bg[0], bg[1], bg[2]
    ));
    let safe = st.safe_margin;
    svg.push_str(&format!(
        "  <rect x=\"{safe}\" y=\"{safe}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#38bdf8\" stroke-opacity=\"0.35\" stroke-dasharray=\"6 4\"/>\n",
        (st.width as i32 - safe * 2).max(0),
        (st.height as i32 - safe * 2).max(0)
    ));
    for l in &st.layers {
        if !l.visible || l.is_helper {
            continue;
        }
        let [bx, by, bw, bh] = l.canvas_bbox();
        svg.push_str(&format!(
            "  <g id=\"{}\">\n    <rect x=\"{bx}\" y=\"{by}\" width=\"{bw}\" height=\"{bh}\" fill=\"none\" stroke=\"#fbbf24\" stroke-opacity=\"0.6\"/>\n",
            xml_escape(&l.name)
        ));
        if let LayerKind::Text { ref text, font_size, .. } = l.kind {
            let first_line = text.lines().next().unwrap_or("");
            svg.push_str(&format!(
                "    <text x=\"{}\" y=\"{}\" font-size=\"{font_size}\" fill=\"#f8fafc\">{}</text>\n",
                bx,
                by + font_size as i32,
                xml_escape(first_line)
            ));
        }
        svg.push_str("  </g>\n");
    }
    svg.push_str("</svg>\n");
    svg
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Export scene in memory by format extension (`png`, `jpg`/`jpeg`, `webp`, `psd`, `svg`, `gbr`).
pub fn encode_scene_by_ext(
    scene: &CanvasScene,
    ext: &str,
    annotate: bool,
    jpeg_quality: u8,
) -> Result<(Vec<u8>, Option<&'static str>), String> {
    let low = ext.trim_start_matches('.').to_ascii_lowercase();
    match low.as_str() {
        "png" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_png_bytes(&surf)?, Some("image/png")))
        }
        "jpg" | "jpeg" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_jpeg_bytes(&surf, jpeg_quality)?, Some("image/jpeg")))
        }
        "webp" => {
            let surf = if annotate {
                crate::lint::render_annotated_preview(scene)
            } else {
                scene.flatten()
            };
            Ok((encode_webp_bytes(&surf)?, Some("image/webp")))
        }
        "psd" => Ok((encode_psd_bytes(scene), None)),
        "svg" => Ok((encode_svg_blueprint(scene).into_bytes(), None)),
        "gbr" => Ok((encode_gbr_v2_bytes(&scene.flatten(), "StrataBrush", 15), None)),
        _ => Err(format!(
            "Unsupported export extension '.{low}'. Supported: .png, .jpg/.jpeg, .webp, .psd, .svg, .gbr"
        )),
    }
}

/// Export scene to disk by extension (`.png`, `.jpg`/`.jpeg`, `.webp`, `.psd`, `.svg`, `.gbr`).
pub fn write_export_path(
    scene: &CanvasScene,
    path: &Path,
    annotate: bool,
    jpeg_quality: u8,
) -> Result<(usize, Option<ExportBlob>), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create parent dir '{}': {e}", parent.display()))?;
        }
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let (bytes, opt_mime) = encode_scene_by_ext(scene, ext, annotate, jpeg_quality)?;
    let len = bytes.len();
    std::fs::write(path, &bytes)
        .map_err(|e| format!("Failed writing '{}': {e}", path.display()))?;
    let blob = opt_mime.map(|mime| ExportBlob { mime, bytes });
    Ok((len, blob))
}
