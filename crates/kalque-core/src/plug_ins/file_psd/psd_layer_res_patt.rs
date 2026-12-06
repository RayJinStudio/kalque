//! Photoshop `Patt` / `Pat2` / `Pat3` (`VirtualMemoryArrayList`) & `PtFl` Pattern Fill tagged block codec
//! (1/8/16/32-bit across Bitmap/Grayscale/Indexed/RGB/CMYK/Lab/Multichannel, Raw/PackBits-RLE/ZIP/ZIP-Prediction).

use super::psd::PsdColorMode;
use super::psd_channel_load::{assemble_channels_to_surface, decode_channel_slice_endian, PaletteContext};
use super::psd_util::{
    decode_action_descriptor_endian, encode_action_descriptor, packbits_encode_row, read_i16_end,
    read_i32_end, read_u16_end, read_u32_end, ActionDescriptor, DescValue,
};
use crate::app::core::gimppattern::{PsdPattern, PsdPatternFillSpec};

/// Parse a Photoshop `Patt` / `Pat2` / `Pat3` pattern list block (Big-Endian).
pub fn parse_patt_block(buf: &[u8]) -> Result<Vec<PsdPattern>, String> {
    parse_patt_block_endian(buf, false)
}

/// Parse a Photoshop `Patt` / `Pat2` / `Pat3` pattern list block (`ibm_pc = true` for `MIB8` little-endian streams).
pub fn parse_patt_block_endian(buf: &[u8], ibm_pc: bool) -> Result<Vec<PsdPattern>, String> {
    let mut out = Vec::new();
    let mut pos = 0_usize;
    while pos + 4 <= buf.len() {
        let pat_len = read_u32_end(&buf[pos..pos + 4], ibm_pc) as usize;
        pos += 4;
        if pat_len == 0 {
            continue;
        }
        let Some(pat_end) = pos.checked_add(pat_len) else {
            return Err("Patt pattern record length overflow".to_string());
        };
        if pat_end > buf.len() {
            return Err(format!(
                "Truncated Patt record: need {pat_len} bytes at {pos}, len={}",
                buf.len()
            ));
        }
        if let Ok(pat) = parse_single_pattern(&buf[pos..pat_end], ibm_pc) {
            out.push(pat);
        }
        let pad = (4 - (pat_len % 4)) % 4;
        pos = (pat_end + pad).min(buf.len());
    }
    Ok(out)
}

struct VmaChannel {
    cols: usize,
    rows: usize,
    bps: u16,
    samples: Vec<f32>,
}

fn parse_single_pattern(pbuf: &[u8], ibm_pc: bool) -> Result<PsdPattern, String> {
    if pbuf.len() < 16 {
        return Err("Pattern record shorter than 16 bytes".to_string());
    }
    let version = read_u32_end(&pbuf[0..4], ibm_pc);
    if version != 1 {
        return Err(format!("Unsupported Patt record version {version}"));
    }
    let mode_u32 = read_u32_end(&pbuf[4..8], ibm_pc);
    let image_mode = PsdColorMode::from_u16(mode_u32 as u16)?;
    let pt_v = read_i16_end(&pbuf[8..10], ibm_pc);
    let pt_h = read_i16_end(&pbuf[10..12], ibm_pc);

    let mut cur = 12_usize;
    if cur + 4 > pbuf.len() {
        return Err("Truncated Patt Unicode name length".to_string());
    }
    let u16_count = read_u32_end(&pbuf[cur..cur + 4], ibm_pc) as usize;
    cur += 4;
    let byte_len = u16_count
        .checked_mul(2)
        .ok_or_else(|| "Patt Unicode name overflow".to_string())?;
    if cur + byte_len > pbuf.len() {
        return Err("Truncated Patt Unicode name bytes".to_string());
    }
    let mut u16_units = Vec::with_capacity(u16_count);
    for i in 0..u16_count {
        let off = cur + i * 2;
        u16_units.push(read_u16_end(&pbuf[off..off + 2], ibm_pc));
    }
    cur += byte_len;
    let name = String::from_utf16_lossy(&u16_units)
        .trim_end_matches('\0')
        .to_string();

    // `pattern_id`: Pascal string with `padding = 1` (no alignment pad!)
    if cur >= pbuf.len() {
        return Err("Truncated Patt Pascal pattern_id".to_string());
    }
    let id_len = pbuf[cur] as usize;
    cur += 1;
    if cur + id_len > pbuf.len() {
        return Err("Truncated Patt pattern_id characters".to_string());
    }
    let pattern_id = String::from_utf8_lossy(&pbuf[cur..cur + id_len])
        .trim_end_matches('\0')
        .to_string();
    cur += id_len;

    // Optional Indexed Color Table (`256 * 3 = 768` RGB bytes + optional `4` bytes `(color_count, trans_idx)`)
    let mut color_table = [[0_u8; 3]; 256];
    let mut indexed_count: Option<u16> = None;
    let mut indexed_trans: Option<u16> = None;
    if image_mode == PsdColorMode::Indexed {
        if cur + 768 > pbuf.len() {
            return Err("Truncated Indexed Patt 768-byte color table".to_string());
        }
        for (i, entry) in color_table.iter_mut().enumerate() {
            let off = cur + i * 3;
            *entry = [pbuf[off], pbuf[off + 1], pbuf[off + 2]];
        }
        cur += 768;
        // Distinguish 768-byte table (VMAL `version == 3` immediately next) vs 772-byte table (`4` extra bytes before VMAL `version == 3`)
        if cur + 12 <= pbuf.len() {
            let next_u32 = read_u32_end(&pbuf[cur..cur + 4], ibm_pc);
            let after_u32 = read_u32_end(&pbuf[cur + 4..cur + 8], ibm_pc);
            if next_u32 != 3 && after_u32 == 3 {
                let c_cnt = read_u16_end(&pbuf[cur..cur + 2], ibm_pc);
                let t_idx = read_i16_end(&pbuf[cur + 2..cur + 4], ibm_pc);
                if (1..=256).contains(&c_cnt) {
                    indexed_count = Some(c_cnt);
                }
                if (0..256).contains(&t_idx) {
                    indexed_trans = Some(t_idx as u16);
                }
                cur += 4;
            } else if next_u32 == 3 && cur + 8 + (after_u32 as usize) != pbuf.len() && after_u32 == 3 {
                cur += 4;
            }
        }
    }

    // VirtualMemoryArrayList (`version == 3`, `u32 vmal_len`, `rect[4]`, `max_channels`, `(max_channels + 2) * VirtualMemoryArray`)
    if cur + 8 > pbuf.len() {
        return Err("Truncated VirtualMemoryArrayList header".to_string());
    }
    let vmal_ver = read_u32_end(&pbuf[cur..cur + 4], ibm_pc);
    if vmal_ver != 3 {
        return Err(format!("Unsupported VirtualMemoryArrayList version {vmal_ver}"));
    }
    let vmal_len = read_u32_end(&pbuf[cur + 4..cur + 8], ibm_pc) as usize;
    cur += 8;
    let vmal_end = cur
        .checked_add(vmal_len)
        .ok_or_else(|| "VMAL length overflow".to_string())?
        .min(pbuf.len());
    let vbody = &pbuf[cur..vmal_end];
    if vbody.len() < 20 {
        return Err("VirtualMemoryArrayList body < 20 bytes".to_string());
    }

    let v_top = read_i32_end(&vbody[0..4], ibm_pc);
    let v_left = read_i32_end(&vbody[4..8], ibm_pc);
    let v_bottom = read_i32_end(&vbody[8..12], ibm_pc);
    let v_right = read_i32_end(&vbody[12..16], ibm_pc);
    let max_channels = read_u32_end(&vbody[16..20], ibm_pc) as usize;

    let pat_w = if v_right > v_left {
        (v_right - v_left) as usize
    } else {
        pt_h.max(1) as usize
    };
    let pat_h = if v_bottom > v_top {
        (v_bottom - v_top) as usize
    } else {
        pt_v.max(1) as usize
    };

    let mut vpos = 20_usize;
    let max_slots = max_channels.saturating_add(2).min(128);
    let mut slots: Vec<Option<VmaChannel>> = Vec::with_capacity(max_slots);

    while vpos + 4 <= vbody.len() && slots.len() < max_slots {
        let is_written = read_u32_end(&vbody[vpos..vpos + 4], ibm_pc);
        vpos += 4;
        if is_written == 0 {
            slots.push(None);
            continue;
        }
        if vpos + 4 > vbody.len() {
            break;
        }
        let c_len = read_u32_end(&vbody[vpos..vpos + 4], ibm_pc) as usize;
        vpos += 4;
        if c_len == 0 {
            slots.push(None);
            continue;
        }
        if c_len < 23 || vpos + c_len > vbody.len() {
            return Err(format!("Invalid VirtualMemoryArray channel length {c_len}"));
        }
        let c_slice = &vbody[vpos..vpos + c_len];
        vpos += c_len;

        let depth = read_u32_end(&c_slice[0..4], ibm_pc) as u16;
        let c_top = read_i32_end(&c_slice[4..8], ibm_pc);
        let c_left = read_i32_end(&c_slice[8..12], ibm_pc);
        let c_bottom = read_i32_end(&c_slice[12..16], ibm_pc);
        let c_right = read_i32_end(&c_slice[16..20], ibm_pc);
        let pixel_depth = read_u16_end(&c_slice[20..22], ibm_pc);
        let comp_u8 = c_slice[22];

        let cw = if c_right > c_left {
            (c_right - c_left) as usize
        } else {
            pat_w
        };
        let ch = if c_bottom > c_top {
            (c_bottom - c_top) as usize
        } else {
            pat_h
        };
        let eff_bps = if matches!(pixel_depth, 1 | 8 | 16 | 32) {
            pixel_depth
        } else {
            depth
        };

        // `VirtualMemoryArray` always uses PSD `version = 1` (2-byte RLE row counts) even inside PSB (`version == 2`)!
        let mut framed = Vec::with_capacity(2 + (c_len - 23));
        if ibm_pc {
            framed.extend_from_slice(&u16::from(comp_u8).to_le_bytes());
        } else {
            framed.extend_from_slice(&u16::from(comp_u8).to_be_bytes());
        }
        framed.extend_from_slice(&c_slice[23..]);
        let decoded = decode_channel_slice_endian(&framed, 1, cw, ch, eff_bps, ibm_pc)?;
        let normalized = if cw == pat_w && ch == pat_h {
            decoded
        } else {
            let mut tmp = vec![0.0_f32; pat_w * pat_h];
            for ry in 0..ch.min(pat_h) {
                for rx in 0..cw.min(pat_w) {
                    tmp[ry * pat_w + rx] = decoded[ry * cw + rx];
                }
            }
            tmp
        };
        slots.push(Some(VmaChannel {
            cols: pat_w,
            rows: pat_h,
            bps: eff_bps,
            samples: normalized,
        }));
    }

    // Separate color slots (`0..color_slot_bound`) from trailing mask/transparency slots (`[user_mask, sheet_mask]`)
    let color_slot_bound = if slots.len() >= max_channels + 2 {
        max_channels
    } else {
        slots.len()
    };

    let mut written_color: Vec<&VmaChannel> = slots[..color_slot_bound]
        .iter()
        .filter_map(Option::as_ref)
        .collect();
    let mut alpha_chan: Option<&VmaChannel> = if slots.len() > color_slot_bound {
        slots[color_slot_bound..]
            .iter()
            .rev()
            .find_map(Option::as_ref)
    } else {
        None
    };

    // Fallback when a writer placed RGBA directly in 4 slots without `+ 2` trailing mask slots
    let expected_color = image_mode.expected_color_channels();
    if alpha_chan.is_none() && written_color.len() > expected_color && expected_color > 0 {
        alpha_chan = written_color.pop();
    }
    if written_color.is_empty() {
        written_color = slots.iter().filter_map(Option::as_ref).collect();
        alpha_chan = None;
    }

    let eff_bps = written_color.first().map_or(8, |c| c.bps);
    let color_refs: Vec<&[f32]> = written_color
        .iter()
        .map(|c| {
            debug_assert_eq!(c.cols * c.rows, pat_w * pat_h);
            c.samples.as_slice()
        })
        .collect();
    let alpha_ref = alpha_chan.map(|a| a.samples.as_slice());

    let pal_ctx = PaletteContext {
        table: &color_table,
        color_count: indexed_count,
        transparent_index: indexed_trans,
    };

    let surface = assemble_channels_to_surface(
        pat_w,
        pat_h,
        eff_bps,
        image_mode,
        &pal_ctx,
        &color_refs,
        alpha_ref,
        false,
    );

    Ok(PsdPattern {
        name,
        pattern_id,
        width: pat_w as u32,
        height: pat_h as u32,
        image_mode,
        surface,
    })
}

fn encode_vma_rle_plane(plane: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut rows = Vec::with_capacity(height);
    let mut payload_bytes = 0_usize;
    for y in 0..height {
        let rle = packbits_encode_row(&plane[y * width..(y + 1) * width]);
        payload_bytes += rle.len();
        rows.push(rle);
    }
    let vma_body_len = 23 + height * 2 + payload_bytes;
    let mut out = Vec::with_capacity(8 + vma_body_len);
    out.extend_from_slice(&1_u32.to_be_bytes()); // is_written = 1
    out.extend_from_slice(&(vma_body_len as u32).to_be_bytes());
    out.extend_from_slice(&8_u32.to_be_bytes()); // depth = 8
    out.extend_from_slice(&0_i32.to_be_bytes()); // top
    out.extend_from_slice(&0_i32.to_be_bytes()); // left
    out.extend_from_slice(&(height as i32).to_be_bytes()); // bottom
    out.extend_from_slice(&(width as i32).to_be_bytes()); // right
    out.extend_from_slice(&8_u16.to_be_bytes()); // pixel_depth = 8
    out.push(1_u8); // compression = 1 (PackBits RLE, 2-byte u16 scanline counts)
    for r in &rows {
        out.extend_from_slice(&(r.len() as u16).to_be_bytes());
    }
    for r in &rows {
        out.extend_from_slice(r);
    }
    out
}

/// Encode a slice of `PsdPattern`s into a canonical Photoshop `"Patt"` binary payload.
pub fn encode_patt_block(patterns: &[PsdPattern]) -> Vec<u8> {
    let mut out = Vec::new();
    for pat in patterns {
        let w = pat.surface.width.max(1) as usize;
        let h = pat.surface.height.max(1) as usize;
        let npix = w * h;
        let mut r_plane = Vec::with_capacity(npix);
        let mut g_plane = Vec::with_capacity(npix);
        let mut b_plane = Vec::with_capacity(npix);
        let mut a_plane = Vec::with_capacity(npix);
        let mut has_transparency = false;

        for y in 0..h {
            for x in 0..w {
                let srgb = pat
                    .surface
                    .get(x as i32, y as i32)
                    .to_srgb8_dithered(x, y)
                    .0;
                r_plane.push(srgb[0]);
                g_plane.push(srgb[1]);
                b_plane.push(srgb[2]);
                a_plane.push(srgb[3]);
                if srgb[3] < 255 {
                    has_transparency = true;
                }
            }
        }

        // VirtualMemoryArrayList body: `rect[4]`, `max_channels = 24`, + `26` slots (`0..3` RGB, `3..25` 0, `25` sheet alpha)
        let mut vmal_body = Vec::new();
        vmal_body.extend_from_slice(&0_i32.to_be_bytes());
        vmal_body.extend_from_slice(&0_i32.to_be_bytes());
        vmal_body.extend_from_slice(&(h as i32).to_be_bytes());
        vmal_body.extend_from_slice(&(w as i32).to_be_bytes());
        vmal_body.extend_from_slice(&24_u32.to_be_bytes()); // max_channels = 24 (`len(channels) - 2`)

        vmal_body.extend_from_slice(&encode_vma_rle_plane(&r_plane, w, h));
        vmal_body.extend_from_slice(&encode_vma_rle_plane(&g_plane, w, h));
        vmal_body.extend_from_slice(&encode_vma_rle_plane(&b_plane, w, h));
        // Slots `3..24` (unused color channels) + Slot `24` (unused user mask) = 22 empty slots
        for _ in 3..25 {
            vmal_body.extend_from_slice(&0_u32.to_be_bytes());
        }
        // Slot `25` (`max_channels + 1`): transparency sheet mask
        if has_transparency {
            vmal_body.extend_from_slice(&encode_vma_rle_plane(&a_plane, w, h));
        } else {
            vmal_body.extend_from_slice(&0_u32.to_be_bytes());
        }

        let mut pbody = Vec::with_capacity(64 + vmal_body.len());
        pbody.extend_from_slice(&1_u32.to_be_bytes()); // Pattern version = 1
        pbody.extend_from_slice(&3_u32.to_be_bytes()); // ColorMode::RGB = 3
        pbody.extend_from_slice(&(h.min(32767) as i16).to_be_bytes()); // point.vertical
        pbody.extend_from_slice(&(w.min(32767) as i16).to_be_bytes()); // point.horizontal

        // Unicode name (`padding = 1`)
        let utf16: Vec<u16> = pat.name.encode_utf16().collect();
        pbody.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
        for u in utf16 {
            pbody.extend_from_slice(&u.to_be_bytes());
        }

        // Pascal `pattern_id` (`padding = 1`, ASCII)
        let id_ascii: Vec<u8> = pat
            .pattern_id
            .bytes()
            .filter(|b| b.is_ascii() && *b != 0)
            .take(255)
            .collect();
        pbody.push(id_ascii.len() as u8);
        pbody.extend_from_slice(&id_ascii);

        // VirtualMemoryArrayList (`version = 3` + `u32 len` + `vmal_body`)
        pbody.extend_from_slice(&3_u32.to_be_bytes());
        pbody.extend_from_slice(&(vmal_body.len() as u32).to_be_bytes());
        pbody.extend_from_slice(&vmal_body);

        out.extend_from_slice(&(pbody.len() as u32).to_be_bytes());
        out.extend_from_slice(&pbody);
        let pad = (4 - (pbody.len() % 4)) % 4;
        if pad > 0 {
            out.resize(out.len() + pad, 0);
        }
    }
    out
}

// ============================================================================
// 2. `PtFl` & `Ptrn` ActionDescriptor Parser & Encoder
// ============================================================================

/// Extract `PsdPatternFillSpec` from any Photoshop `ActionDescriptor` containing `"Ptrn"`, `"Scl "`, `"Angl"`, `"Algn"`, `"Lnkd"`, `"phase"`.
pub fn parse_pattern_fill_desc(
    desc: &ActionDescriptor,
    patterns: &[PsdPattern],
) -> PsdPatternFillSpec {
    let (mut pattern_id, mut pattern_name) = (String::new(), String::new());
    if let Some(pdesc) = desc.get_objc("Ptrn") {
        if let Some(id_s) = pdesc.get_str("Idnt") {
            pattern_id = id_s.trim_end_matches('\0').to_string();
        }
        if let Some(nm_s) = pdesc.get_str("Nm  ") {
            pattern_name = nm_s.trim_end_matches('\0').to_string();
        }
    }
    let scale_pct = (desc.get_f64("Scl ", 100.0) as f32).clamp(1.0, 1000.0);
    let angle_deg = desc.get_f64("Angl", 0.0) as f32;
    let align_with_layer = desc.get_bool("Algn", true);
    let linked = desc.get_bool("Lnkd", true);
    let phase = if let Some(ph) = desc.get_objc("phase").or_else(|| desc.get_objc("Ofst")) {
        (
            ph.get_f64("Hrzn", 0.0) as f32,
            ph.get_f64("Vrtc", 0.0) as f32,
        )
    } else {
        (0.0, 0.0)
    };

    let mut spec = PsdPatternFillSpec {
        pattern_id,
        pattern_name,
        scale_pct,
        angle_deg,
        align_with_layer,
        linked,
        phase,
        bitmap: None,
    };
    spec.resolve_from_patterns(patterns);
    spec
}

/// Parse `"PtFl"` Pattern Fill Layer tagged block (`u32 version = 16` + `ActionDescriptor`).
pub fn parse_ptfl_fill_block(
    buf: &[u8],
    patterns: &[PsdPattern],
) -> Result<PsdPatternFillSpec, String> {
    parse_ptfl_fill_block_endian(buf, false, patterns)
}

pub fn parse_ptfl_fill_block_endian(
    buf: &[u8],
    ibm_pc: bool,
    patterns: &[PsdPattern],
) -> Result<PsdPatternFillSpec, String> {
    if buf.len() < 4 {
        return Err("PtFl block < 4 bytes".to_string());
    }
    let (desc, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    Ok(parse_pattern_fill_desc(&desc, patterns))
}

/// Build nested `ActionDescriptor("Ptrn")` containing `"Nm  "` and `"Idnt"`.
pub fn encode_pattern_ref_desc(pattern_id: &str, pattern_name: &str) -> ActionDescriptor {
    let mut p = ActionDescriptor::new("Ptrn");
    let nm = if pattern_name.is_empty() {
        "Pattern"
    } else {
        pattern_name
    };
    p.push("Nm  ", DescValue::Text(nm.to_string()));
    p.push("Idnt", DescValue::Text(pattern_id.to_string()));
    p
}

/// Push `"Ptrn"`, `"Scl "`, `"Angl"`, `"Algn"`, `"Lnkd"`, and `"phase"` onto an `ActionDescriptor`.
pub fn push_pattern_fill_fields(d: &mut ActionDescriptor, spec: &PsdPatternFillSpec) {
    d.push(
        "Ptrn",
        DescValue::Objc(encode_pattern_ref_desc(&spec.pattern_id, &spec.pattern_name)),
    );
    d.push(
        "Scl ",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(spec.scale_pct),
        },
    );
    if spec.angle_deg.abs() > 1e-5 {
        d.push(
            "Angl",
            DescValue::UntF {
                unit: *b"#Ang",
                val: f64::from(spec.angle_deg),
            },
        );
    }
    d.push("Algn", DescValue::Bool(spec.align_with_layer));
    d.push("Lnkd", DescValue::Bool(spec.linked));
    let mut ph = ActionDescriptor::new("Pnt ");
    ph.push("Hrzn", DescValue::Doub(f64::from(spec.phase.0)));
    ph.push("Vrtc", DescValue::Doub(f64::from(spec.phase.1)));
    d.push("phase", DescValue::Objc(ph));
}

/// Encode `"PtFl"` Pattern Fill Layer tagged block (`u32 version = 16` + `ActionDescriptor("patternLayer")`).
pub fn encode_ptfl_fill_block(spec: &PsdPatternFillSpec) -> Vec<u8> {
    let mut desc = ActionDescriptor::new("patternLayer");
    push_pattern_fill_fields(&mut desc, spec);
    let mut out = Vec::new();
    out.extend_from_slice(&16_u32.to_be_bytes());
    out.extend_from_slice(&encode_action_descriptor(&desc));
    out
}

