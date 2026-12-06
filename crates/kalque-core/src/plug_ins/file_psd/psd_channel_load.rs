//! 1:1 port of GIMP `plug-ins/file-psd/psd-load.c` channel & merged-image pixel decompression:
//! Supports 1/8/16/32-bit depths, Raw / PackBits RLE / zlib ZIP / 16-bit delta & 32-bit byte-shuffled float predictors,
//! across Bitmap, Grayscale, Duotone, Indexed, RGB, CMYK, CIE Lab, and Multichannel + Spot/Alpha channels.

use super::psd::{PsdColorMode, PsdExtraChannel};
use super::psd_image_res_load::PsdImageResources;
use super::psd_load::RawLayerRecord;
use super::psd_util::{packbits_decode_row, read_u16_end, read_u32_end, PsdCursor};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{cielab_to_linear_rgb, PremulRgba, Srgb8};
use flate2::read::ZlibDecoder;
use std::io::Read;

pub(crate) struct DecodedPlane {
    pub(crate) id: i16,
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    pub(crate) samples: Vec<f32>,
}

pub(crate) struct PaletteContext<'a> {
    pub(crate) table: &'a [[u8; 3]; 256],
    pub(crate) color_count: Option<u16>,
    pub(crate) transparent_index: Option<u16>,
}


pub(crate) fn decode_channel_slice_endian(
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

pub(crate) fn apply_user_layer_mask(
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

pub(crate) fn assemble_layer_surface(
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
pub(crate) fn assemble_channels_to_surface(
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
pub(crate) fn parse_merged_image_section(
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
