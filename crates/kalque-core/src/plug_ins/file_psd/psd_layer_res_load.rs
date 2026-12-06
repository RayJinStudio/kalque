//! 1:1 port of GIMP `plug-ins/file-psd/psd-layer-res-load.c`:
//! Per-layer & global Additional Layer Information tagged block codecs:
//! - Adjustment blocks (`levl`, `curv`, `hue2`/`hue `, `blnc`, `mixr`, `expA`, `phfl`, `blwh`)
//! - Solid Color & Gradient Fill layer blocks (`SoCo`, `GdFl`)
//! - Re-exports vector mask & stroke codecs (`vmsk`/`vsms`, `vscg`, `vstk`) from `psd_layer_res_vmsk`.

use super::psd_layer_res_lrfx::{
    parse_desc_color, parse_desc_grad_kind, parse_desc_gradient_stops, GradientOverlayStyle,
};
use super::psd_lfx2_load::parse_offset_pnt;
use super::psd_util::{decode_action_descriptor_endian, encode_action_descriptor, ActionDescriptor, DescValue};
use crate::app::operations::layer_modes::{BlendMode, PremulRgba, Srgb8};
use crate::app::operations::{
    AdjustmentSpec, LevelsChannel, PsdBlackWhiteSpec, PsdChannelMixerSpec, PsdColorBalanceSpec,
    PsdCurvesSpec, PsdExposureSpec, PsdHueSatSpec, PsdLevelsSpec, PsdPhotoFilterSpec,
    DEFAULT_HUE_RAMPS,
};
pub use super::psd_layer_res_vmsk::*;

pub(crate) fn read_i16_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<i16, String> {
    if off + 2 > buf.len() {
        return Err("Unexpected EOF reading i16 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        i16::from_le_bytes([buf[off], buf[off + 1]])
    } else {
        i16::from_be_bytes([buf[off], buf[off + 1]])
    })
}

pub(crate) fn read_u16_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<u16, String> {
    if off + 2 > buf.len() {
        return Err("Unexpected EOF reading u16 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        u16::from_le_bytes([buf[off], buf[off + 1]])
    } else {
        u16::from_be_bytes([buf[off], buf[off + 1]])
    })
}

pub(crate) fn read_u32_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<u32, String> {
    if off + 4 > buf.len() {
        return Err("Unexpected EOF reading u32 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    } else {
        u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    })
}

pub(crate) fn read_f32_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<f32, String> {
    if off + 4 > buf.len() {
        return Err("Unexpected EOF reading f32 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        f32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    } else {
        f32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    })
}

/// Parse `"levl"` Adjustment Layer block (`version: i16 = 2` + `4 * 10` bytes `[in_floor, in_ceil, out_floor, out_ceil, gamma_x100]`).
pub fn parse_levl_block(buf: &[u8]) -> Result<PsdLevelsSpec, String> {
    parse_levl_block_endian(buf, false)
}

pub fn parse_levl_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdLevelsSpec, String> {
    if buf.len() < 42 {
        return Err(format!("PSD levl block shorter than 42 bytes ({})", buf.len()));
    }
    let _version = read_i16_end_at(buf, 0, ibm_pc)?;
    let mut channels = [LevelsChannel::default(); 4];
    for (i, ch) in channels.iter_mut().enumerate() {
        let base = 2 + i * 10;
        let in_floor = read_i16_end_at(buf, base, ibm_pc)?.clamp(0, 253) as f32;
        let in_ceil = read_i16_end_at(buf, base + 2, ibm_pc)?.clamp(2, 255) as f32;
        let out_floor = read_i16_end_at(buf, base + 4, ibm_pc)?.clamp(0, 255) as f32;
        let out_ceil = read_i16_end_at(buf, base + 6, ibm_pc)?.clamp(0, 255) as f32;
        let gamma_raw = read_u16_end_at(buf, base + 8, ibm_pc)?;
        let gamma = (f32::from(gamma_raw) / 100.0).clamp(0.10, 9.99);
        *ch = LevelsChannel {
            in_floor,
            in_ceil: in_ceil.max(in_floor + 2.0),
            out_floor,
            out_ceil,
            gamma,
        };
    }
    Ok(PsdLevelsSpec { channels })
}

/// Encode `"levl"` Adjustment Layer block (`292` bytes: `version = 2` + `29 * 10` channel records, matching GIMP's 292-byte expectation!).
pub fn encode_levl_block(spec: &PsdLevelsSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(292);
    out.extend_from_slice(&2_i16.to_be_bytes()); // version = 2
    for idx in 0..29 {
        let ch = if idx < 4 {
            spec.channels[idx]
        } else {
            LevelsChannel::default()
        };
        out.extend_from_slice(&(ch.in_floor.round().clamp(0.0, 253.0) as i16).to_be_bytes());
        out.extend_from_slice(&(ch.in_ceil.round().clamp(2.0, 255.0) as i16).to_be_bytes());
        out.extend_from_slice(&(ch.out_floor.round().clamp(0.0, 255.0) as i16).to_be_bytes());
        out.extend_from_slice(&(ch.out_ceil.round().clamp(0.0, 255.0) as i16).to_be_bytes());
        out.extend_from_slice(&((ch.gamma.clamp(0.10, 9.99) * 100.0).round() as u16).to_be_bytes());
    }
    out
}

/// Parse `"curv"` Adjustment Layer block (`tag: u8` `0`=knots / `1`=256-byte LUT, `version: u16`, `channel_bitmask: u32`).
/// Note GIMP `psd-layer-res-load.c` line 675: each knot stores `(output_u16, input_u16)`!
pub fn parse_curv_block(buf: &[u8]) -> Result<PsdCurvesSpec, String> {
    parse_curv_block_endian(buf, false)
}

pub fn parse_curv_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdCurvesSpec, String> {
    if buf.len() < 7 {
        return Err(format!("PSD curv block shorter than 7 bytes ({})", buf.len()));
    }
    let tag = buf[0];
    let _version = read_u16_end_at(buf, 1, ibm_pc)?;
    let count_bits = read_u32_end_at(buf, 3, ibm_pc)?;
    let mut pos = 7_usize;
    let mut spec = PsdCurvesSpec::default();

    for ch_idx in 0..17_usize {
        if (count_bits & (1_u32 << ch_idx)) == 0 {
            continue;
        }
        if tag == 1 {
            // 256-byte direct lookup table
            if pos + 256 > buf.len() {
                break;
            }
            if ch_idx < 4 {
                let mut knots = Vec::with_capacity(17);
                for step in (0..=255_usize).step_by(16) {
                    knots.push((step as f32, f32::from(buf[pos + step])));
                }
                knots.push((255.0, f32::from(buf[pos + 255])));
                spec.curves[ch_idx] = knots;
            }
            pos += 256;
        } else {
            // Knot points: `u16 count` + `count * (output_u16, input_u16)`
            if pos + 2 > buf.len() {
                break;
            }
            let pt_count = read_u16_end_at(buf, pos, ibm_pc)? as usize;
            pos += 2;
            if pt_count > 256 || pos + pt_count * 4 > buf.len() {
                return Err(format!("Corrupt PSD curv point count {pt_count}"));
            }
            let mut pts = Vec::with_capacity(pt_count);
            for _ in 0..pt_count {
                let out_v = f32::from(read_u16_end_at(buf, pos, ibm_pc)?).clamp(0.0, 255.0);
                let in_v = f32::from(read_u16_end_at(buf, pos + 2, ibm_pc)?).clamp(0.0, 255.0);
                pos += 4;
                pts.push((in_v, out_v));
            }
            pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            if ch_idx < 4 && !pts.is_empty() {
                spec.curves[ch_idx] = pts;
            }
        }
    }

    Ok(spec)
}

/// Encode `"curv"` Adjustment Layer block (`tag = 0`, `version = 1`, `count_bits`, `[pt_count, (out_u16, in_u16)*]`).
pub fn encode_curv_block(spec: &PsdCurvesSpec) -> Vec<u8> {
    let mut mask = 0_u32;
    for i in 0..4 {
        let is_default = spec.curves[i].len() == 2
            && spec.curves[i][0].0.abs() < 1e-3
            && spec.curves[i][0].1.abs() < 1e-3
            && (spec.curves[i][1].0 - 255.0).abs() < 1e-3
            && (spec.curves[i][1].1 - 255.0).abs() < 1e-3;
        if !is_default || i == 0 {
            mask |= 1_u32 << i;
        }
    }

    let mut out = Vec::new();
    out.push(0_u8); // tag = 0 (curve knots)
    out.extend_from_slice(&1_u16.to_be_bytes()); // version = 1
    out.extend_from_slice(&mask.to_be_bytes());

    for i in 0..4 {
        if (mask & (1_u32 << i)) == 0 {
            continue;
        }
        let pts = &spec.curves[i];
        out.extend_from_slice(&(pts.len() as u16).to_be_bytes());
        for &(in_v, out_v) in pts {
            let o_u16 = out_v.round().clamp(0.0, 255.0) as u16;
            let i_u16 = in_v.round().clamp(0.0, 255.0) as u16;
            out.extend_from_slice(&o_u16.to_be_bytes());
            out.extend_from_slice(&i_u16.to_be_bytes());
        }
    }
    // Photoshop CS3+ `Crv ` v4 CurvesExtraMarker for full compatibility with Photoshop & psd-tools
    let active_cnt = mask.count_ones();
    out.extend_from_slice(b"Crv ");
    out.extend_from_slice(&4_u16.to_be_bytes());
    out.extend_from_slice(&active_cnt.to_be_bytes());
    for i in 0..4 {
        if (mask & (1_u32 << i)) == 0 {
            continue;
        }
        let pts = &spec.curves[i];
        out.extend_from_slice(&(i as u16).to_be_bytes());
        out.extend_from_slice(&(pts.len() as u16).to_be_bytes());
        for &(in_v, out_v) in pts {
            let o_u16 = out_v.round().clamp(0.0, 255.0) as u16;
            let i_u16 = in_v.round().clamp(0.0, 255.0) as u16;
            out.extend_from_slice(&o_u16.to_be_bytes());
            out.extend_from_slice(&i_u16.to_be_bytes());
        }
    }
    if out.len() % 4 != 0 {
        let pad = 4 - (out.len() % 4);
        out.resize(out.len() + pad, 0);
    }
    out
}

/// Parse `"blnc"` Color Balance Adjustment Layer block (`20` bytes: `9 * i16` in `-100..=100` + `u16 preserve_luminosity`).
pub fn parse_blnc_block(buf: &[u8]) -> Result<PsdColorBalanceSpec, String> {
    parse_blnc_block_endian(buf, false)
}

pub fn parse_blnc_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdColorBalanceSpec, String> {
    if buf.len() < 20 {
        return Err(format!("PSD blnc block shorter than 20 bytes ({})", buf.len()));
    }
    let rd = |idx: usize| -> Result<f32, String> {
        Ok((f32::from(read_i16_end_at(buf, idx * 2, ibm_pc)?) / 100.0).clamp(-1.0, 1.0))
    };
    let shadows = [rd(0)?, rd(1)?, rd(2)?];
    let midtones = [rd(3)?, rd(4)?, rd(5)?];
    let highlights = [rd(6)?, rd(7)?, rd(8)?];
    let preserve_luminosity = read_u16_end_at(buf, 18, ibm_pc)? != 0;
    Ok(PsdColorBalanceSpec {
        shadows,
        midtones,
        highlights,
        preserve_luminosity,
    })
}

pub fn encode_blnc_block(spec: &PsdColorBalanceSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    for group in [spec.shadows, spec.midtones, spec.highlights] {
        for v in group {
            let q = (v.clamp(-1.0, 1.0) * 100.0).round() as i16;
            out.extend_from_slice(&q.to_be_bytes());
        }
    }
    out.extend_from_slice(&u16::from(spec.preserve_luminosity).to_be_bytes());
    out
}

/// Parse `"hue2"` (PS5+, 100 bytes) or `"hue "` (PS4) Hue/Saturation Adjustment Layer block.
pub fn parse_hue_block(buf: &[u8], is_hue2: bool) -> Result<PsdHueSatSpec, String> {
    parse_hue_block_endian(buf, is_hue2, false)
}

pub fn parse_hue_block_endian(
    buf: &[u8],
    is_hue2: bool,
    ibm_pc: bool,
) -> Result<PsdHueSatSpec, String> {
    if buf.len() < 16 {
        return Err(format!("PSD hue/hue2 block too short ({})", buf.len()));
    }
    let _version = read_i16_end_at(buf, 0, ibm_pc)?;
    let is_colorize = buf[2] != 0;
    let c_h_raw = f32::from(read_i16_end_at(buf, 4, ibm_pc)?);
    let c_s_raw = f32::from(read_i16_end_at(buf, 6, ibm_pc)?);
    let c_l_raw = f32::from(read_i16_end_at(buf, 8, ibm_pc)?);

    let colorize = if is_hue2 {
        // In PS5+ `hue2`, Colorize Hue is `0..360` (or signed `-180..180`), Sat is `0..100`, Lightness is `-100..100`
        let h_deg = c_h_raw.rem_euclid(360.0);
        [
            h_deg,
            (c_s_raw / 100.0).clamp(0.0, 1.0),
            (c_l_raw / 100.0).clamp(-1.0, 1.0),
        ]
    } else {
        let h_deg = ((c_h_raw / 100.0) * 180.0).rem_euclid(360.0);
        [
            h_deg,
            (c_s_raw / 100.0).clamp(0.0, 1.0),
            (c_l_raw / 100.0).clamp(-1.0, 1.0),
        ]
    };

    let master = [
        f32::from(read_i16_end_at(buf, 10, ibm_pc)?).clamp(-180.0, 180.0),
        (f32::from(read_i16_end_at(buf, 12, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
        (f32::from(read_i16_end_at(buf, 14, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
    ];

    let mut ranges = [[0.0_f32; 3]; 6];
    let mut ramps = DEFAULT_HUE_RAMPS;
    if buf.len() >= 100 {
        for r in 0..6 {
            let base = 16 + r * 14;
            let a0 = f32::from(read_i16_end_at(buf, base, ibm_pc)?).rem_euclid(360.0);
            let a1 = f32::from(read_i16_end_at(buf, base + 2, ibm_pc)?).rem_euclid(360.0);
            let a2 = f32::from(read_i16_end_at(buf, base + 4, ibm_pc)?).rem_euclid(360.0);
            let a3 = f32::from(read_i16_end_at(buf, base + 6, ibm_pc)?).rem_euclid(360.0);
            if a0 != 0.0 || a1 != 0.0 || a2 != 0.0 || a3 != 0.0 {
                ramps[r] = [a0, a1, a2, a3];
            }
            ranges[r] = [
                f32::from(read_i16_end_at(buf, base + 8, ibm_pc)?).clamp(-180.0, 180.0),
                (f32::from(read_i16_end_at(buf, base + 10, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
                (f32::from(read_i16_end_at(buf, base + 12, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
            ];
        }
    }

    Ok(PsdHueSatSpec {
        is_colorize,
        colorize,
        master,
        ranges,
        ramps,
    })
}

pub fn encode_hue2_block(spec: &PsdHueSatSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(100);
    out.extend_from_slice(&2_i16.to_be_bytes()); // version = 2
    out.push(u8::from(spec.is_colorize));
    out.push(0); // padding

    // Colorization: hue (0..360), sat (0..100), lightness (-100..100)
    out.extend_from_slice(&(spec.colorize[0].rem_euclid(360.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.colorize[1].clamp(0.0, 1.0) * 100.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.colorize[2].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());

    // Master: hue (-180..180), sat (-100..100), lightness (-100..100)
    out.extend_from_slice(&(spec.master[0].clamp(-180.0, 180.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.master[1].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.master[2].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());

    // 6 Local Ranges (`4 * i16` ramp + `3 * i16` HSL)
    for r in 0..6 {
        for deg in spec.ramps[r] {
            out.extend_from_slice(&(deg.rem_euclid(360.0).round() as i16).to_be_bytes());
        }
        out.extend_from_slice(&(spec.ranges[r][0].clamp(-180.0, 180.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((spec.ranges[r][1].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((spec.ranges[r][2].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());
    }
    out
}

/// Parse `"mixr"` Channel Mixer / Monochrome Mixer (`44` bytes: `version: i16 = 1`, `is_mono: u16`, `4 * 5 * i16`).
/// Exact GIMP parity (`psd-layer-res-load.c` lines 828–876 + `psd-load.c` lines 3762–3795).
pub fn parse_mixr_block(buf: &[u8]) -> Result<PsdChannelMixerSpec, String> {
    parse_mixr_block_endian(buf, false)
}

pub fn parse_mixr_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdChannelMixerSpec, String> {
    if buf.len() < 44 {
        return Err(format!("PSD mixr block shorter than 44 bytes ({})", buf.len()));
    }
    let _version = read_i16_end_at(buf, 0, ibm_pc)?;
    let monochrome = read_u16_end_at(buf, 2, ibm_pc)? != 0;
    let read_row = |row_idx: usize| -> Result<[f32; 4], String> {
        let base = 4 + row_idx * 10;
        let r = (f32::from(read_i16_end_at(buf, base, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        let g = (f32::from(read_i16_end_at(buf, base + 2, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        let b = (f32::from(read_i16_end_at(buf, base + 4, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        let c = (f32::from(read_i16_end_at(buf, base + 8, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        Ok([r, g, b, c])
    };
    Ok(PsdChannelMixerSpec {
        monochrome,
        red: read_row(0)?,
        green: read_row(1)?,
        blue: read_row(2)?,
    })
}

pub fn encode_mixr_block(spec: &PsdChannelMixerSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(&1_i16.to_be_bytes());
    out.extend_from_slice(&u16::from(spec.monochrome).to_be_bytes());
    for row in [spec.red, spec.green, spec.blue, [0.0; 4]] {
        out.extend_from_slice(&((row[0].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((row[1].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((row[2].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&0_i16.to_be_bytes());
        out.extend_from_slice(&((row[3].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
    }
    out
}

/// Parse `"expA"` Exposure adjustment (`14` bytes: `version: u16 = 1`, `exposure: f32`, `offset: f32`, `gamma: f32`).
pub fn parse_expa_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdExposureSpec, String> {
    if buf.len() < 14 {
        return Err("PSD expA block < 14 bytes".to_string());
    }
    let _ver = read_u16_end_at(buf, 0, ibm_pc)?;
    let exposure = read_f32_end_at(buf, 2, ibm_pc)?.clamp(-20.0, 20.0);
    let offset = read_f32_end_at(buf, 6, ibm_pc)?.clamp(-0.5, 0.5);
    let gamma_correction = read_f32_end_at(buf, 10, ibm_pc)?.clamp(0.01, 9.99);
    Ok(PsdExposureSpec {
        exposure,
        offset,
        gamma_correction,
    })
}

pub fn encode_expa_block(spec: &PsdExposureSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&1_u16.to_be_bytes());
    out.extend_from_slice(&spec.exposure.to_be_bytes());
    out.extend_from_slice(&spec.offset.to_be_bytes());
    out.extend_from_slice(&spec.gamma_correction.to_be_bytes());
    out.extend_from_slice(&0_u16.to_be_bytes());
    out
}

/// Parse `"phfl"` Photo Filter (`version == 3`: 10-byte color + `i32 density` + `u8 preserve_lum`, or `version == 2` XYZ).
pub fn parse_phfl_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdPhotoFilterSpec, String> {
    if buf.len() < 12 {
        return Err("PSD phfl block < 12 bytes".to_string());
    }
    let ver = read_u16_end_at(buf, 0, ibm_pc)?;
    if ver == 3 && buf.len() >= 17 {
        let cspace = read_u16_end_at(buf, 2, ibm_pc)?;
        let c0 = read_u16_end_at(buf, 4, ibm_pc)?;
        let c1 = read_u16_end_at(buf, 6, ibm_pc)?;
        let c2 = read_u16_end_at(buf, 8, ibm_pc)?;
        let c3 = read_u16_end_at(buf, 10, ibm_pc)?;
        let col = super::psd_layer_res_lrfx::parse_legacy_psd_color(&[cspace, c0, c1, c2, c3]);
        let density_pct = read_u32_end_at(buf, 12, ibm_pc)? as f32;
        let preserve_luminosity = buf[16] != 0;
        Ok(PsdPhotoFilterSpec {
            color: col,
            density: (density_pct / 100.0).clamp(0.0, 1.0),
            preserve_luminosity,
        })
    } else if buf.len() >= 19 {
        // `ver == 2`: `3 * i32` XYZ fixed-point -> warm amber fallback or approximate XYZ->sRGB
        let x = (read_u32_end_at(buf, 2, ibm_pc)? as i32 as f32) / 65536.0;
        let y = (read_u32_end_at(buf, 6, ibm_pc)? as i32 as f32) / 65536.0;
        let z = (read_u32_end_at(buf, 10, ibm_pc)? as i32 as f32) / 65536.0;
        let rl = (3.2406 * x - 1.5372 * y - 0.4986 * z).clamp(0.0, 1.0);
        let gl = (-0.9689 * x + 1.8758 * y + 0.0415 * z).clamp(0.0, 1.0);
        let bl = (0.0557 * x - 0.2040 * y + 1.0570 * z).clamp(0.0, 1.0);
        let density_pct = read_u32_end_at(buf, 14, ibm_pc)? as f32;
        let preserve_luminosity = buf[18] != 0;
        Ok(PsdPhotoFilterSpec {
            color: PremulRgba::from_straight_linear(rl, gl, bl, 1.0),
            density: (density_pct / 100.0).clamp(0.0, 1.0),
            preserve_luminosity,
        })
    } else {
        Err("Unsupported phfl layout".to_string())
    }
}

/// Parse `"blwh"` Black & White (`u32 desc_version = 16` + `ActionDescriptor`).
pub fn parse_blwh_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdBlackWhiteSpec, String> {
    if buf.len() < 8 {
        return Err("PSD blwh block < 8 bytes".to_string());
    }
    let (d, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    let weights = [
        (d.get_f64("Rd  ", 40.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Yllw", 60.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Grn ", 40.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Cyn ", 60.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Bl  ", 20.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Mgnt", 80.0) as f32 / 100.0).clamp(-2.0, 3.0),
    ];
    let use_tint = d.get_bool("useTint", false);
    let tint_color = d
        .get_objc("tintColor")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8([225, 211, 179, 255]).to_premul_linear());
    Ok(PsdBlackWhiteSpec {
        weights,
        use_tint,
        tint_color,
    })
}

pub fn encode_adjustment_block(spec: &AdjustmentSpec) -> (&'static [u8; 4], Vec<u8>) {
    match spec {
        AdjustmentSpec::Levels(s) => (b"levl", encode_levl_block(s)),
        AdjustmentSpec::Curves(s) => (b"curv", encode_curv_block(s)),
        AdjustmentSpec::HueSaturation(s) => (b"hue2", encode_hue2_block(s)),
        AdjustmentSpec::ColorBalance(s) => (b"blnc", encode_blnc_block(s)),
        AdjustmentSpec::ChannelMixer(s) => (b"mixr", encode_mixr_block(s)),
        AdjustmentSpec::Exposure(s) => (b"expA", encode_expa_block(s)),
        AdjustmentSpec::PhotoFilter(s) => {
            let srgb = s.color.to_srgb8_dithered(0, 0).0;
            let mut b = Vec::with_capacity(20);
            b.extend_from_slice(&3_u16.to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes()); // RGB space
            b.extend_from_slice(&(u16::from(srgb[0]) * 257).to_be_bytes());
            b.extend_from_slice(&(u16::from(srgb[1]) * 257).to_be_bytes());
            b.extend_from_slice(&(u16::from(srgb[2]) * 257).to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes());
            b.extend_from_slice(&((s.density.clamp(0.0, 1.0) * 100.0).round() as u32).to_be_bytes());
            b.push(u8::from(s.preserve_luminosity));
            b.push(0);
            b.push(0);
            b.push(0);
            (b"phfl", b)
        }
        AdjustmentSpec::BlackWhite(s) => {
            let mut b = Vec::new();
            b.extend_from_slice(&16_u32.to_be_bytes());
            let mut d = ActionDescriptor::new("BanW");
            for (k, w) in [
                ("Rd  ", s.weights[0]),
                ("Yllw", s.weights[1]),
                ("Grn ", s.weights[2]),
                ("Cyn ", s.weights[3]),
                ("Bl  ", s.weights[4]),
                ("Mgnt", s.weights[5]),
            ] {
                d.push(k, DescValue::Long((w * 100.0).round() as i32));
            }
            d.push("useTint", DescValue::Bool(s.use_tint));
            b.extend_from_slice(&encode_action_descriptor(&d));
            (b"blwh", b)
        }
        AdjustmentSpec::BrightnessContrast { brightness, contrast } => {
            let mut b = Vec::with_capacity(10);
            b.extend_from_slice(&1_i16.to_be_bytes());
            b.extend_from_slice(&((brightness.clamp(-1.0, 1.0) * 127.0).round() as i16).to_be_bytes());
            b.extend_from_slice(&((contrast.clamp(-1.0, 1.0) * 127.0).round() as i16).to_be_bytes());
            b.extend_from_slice(&0_i32.to_be_bytes());
            (b"brit", b)
        }
        AdjustmentSpec::Invert => (b"nvrt", Vec::new()),
        AdjustmentSpec::Posterize { levels } => {
            let mut b = Vec::with_capacity(4);
            b.extend_from_slice(&(*levels).max(2).to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes());
            (b"post", b)
        }
        AdjustmentSpec::Threshold { level } => {
            let mut b = Vec::with_capacity(4);
            b.extend_from_slice(&u16::from(*level).to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes());
            (b"thrs", b)
        }
    }
}


/// Parse `"SoCo"` Solid Color Fill Layer tagged block (`u32 version = 16` + `ActionDescriptor`).
pub fn parse_soco_fill_block(buf: &[u8]) -> Result<PremulRgba, String> {
    parse_soco_fill_block_endian(buf, false)
}

pub fn parse_soco_fill_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PremulRgba, String> {
    if buf.len() < 4 {
        return Err("SoCo block < 4 bytes".to_string());
    }
    let (desc, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    if let Some(c) = desc.get_objc("Clr ") {
        Ok(parse_desc_color(c))
    } else {
        Ok(parse_desc_color(&desc))
    }
}

/// Parse `"GdFl"` Gradient Fill Layer tagged block (`u32 version = 16` + `ActionDescriptor`).
pub fn parse_gdfl_fill_block(buf: &[u8]) -> Result<GradientOverlayStyle, String> {
    parse_gdfl_fill_block_endian(buf, false)
}

pub fn parse_gdfl_fill_block_endian(
    buf: &[u8],
    ibm_pc: bool,
) -> Result<GradientOverlayStyle, String> {
    if buf.len() < 4 {
        return Err("GdFl block < 4 bytes".to_string());
    }
    let (desc, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    let stops = desc
        .get_objc("Grad")
        .map(parse_desc_gradient_stops)
        .unwrap_or_else(|| {
            vec![
                (0.0, Srgb8::BLACK.to_premul_linear()),
                (1.0, Srgb8::WHITE.to_premul_linear()),
            ]
        });
    Ok(GradientOverlayStyle {
        enabled: true,
        blend_mode: BlendMode::Normal,
        opacity: 1.0,
        stops,
        kind: parse_desc_grad_kind(desc.get_enum_val("Type")),
        angle_deg: desc.get_f64("Angl", 90.0) as f32,
        scale_pct: (desc.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
        reverse: desc.get_bool("Rvrs", false),
        offset_pct: parse_offset_pnt(&desc),
    })
}

