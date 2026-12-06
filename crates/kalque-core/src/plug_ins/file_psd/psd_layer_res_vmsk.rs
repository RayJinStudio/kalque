//! 1:1 port of GIMP `load_resource_vmsk` (`psd-layer-res-load.c`) + `"vscg"` / `"vstk"` vector fill & stroke blocks:
//! 26-byte 8.24 fixed-point Bezier path record codec (`parse_raw_path_records_endian` / `encode_raw_path_records`).

use super::psd_layer_res_load::{read_i16_end_at, read_u16_end_at, read_u32_end_at};
use super::psd_layer_res_lrfx::{
    parse_desc_blend_mode, parse_desc_color, parse_desc_grad_kind, parse_desc_gradient_stops,
    StrokePosition, StrokeStyle, StyleFill,
};
use super::psd_layer_res_patt::parse_pattern_fill_desc;
use super::psd_util::decode_action_descriptor_endian;
use crate::app::core::gimpbezierdesc::{BezierKnot, BezierSubpath, PsdVectorMask, VectorPathOp};
use crate::app::operations::layer_modes::Srgb8;

const FIXED_24_SCALE: f64 = 16_777_216.0; // 2^24

#[inline]
fn f64_to_fixed_8_24(v: f64) -> i32 {
    (v.clamp(-127.0, 127.0) * FIXED_24_SCALE).round() as i32
}

/// Parse raw 26-byte Photoshop path records (`1025` Working Path, `2000..=2998` Saved Paths, or tail of `vmsk`/`vsms`).
/// Returns `(subpaths, even_odd_fill_rule)`.
pub fn parse_raw_path_records_endian(
    data: &[u8],
    ibm_pc: bool,
) -> Result<(Vec<BezierSubpath>, bool), String> {
    let mut even_odd = false;
    let mut subpaths = Vec::new();
    let total_recs = data.len() / 26;
    let mut r_idx = 0_usize;

    while r_idx < total_recs {
        let rec = &data[r_idx * 26..(r_idx + 1) * 26];
        let selector = read_u16_end_at(rec, 0, ibm_pc)?;
        r_idx += 1;

        match selector {
            6 => {
                let rule = read_u16_end_at(rec, 2, ibm_pc)?;
                even_odd = rule != 0;
            }
            0 | 3 => {
                let closed = selector == 0;
                let num_knots = read_u16_end_at(rec, 2, ibm_pc)? as usize;
                let op_raw = read_i16_end_at(rec, 4, ibm_pc)?;
                let op = VectorPathOp::from_i16(op_raw);
                let avail = total_recs.saturating_sub(r_idx);
                let take_knots = num_knots.min(avail);
                let mut knots = Vec::with_capacity(take_knots);

                for _ in 0..take_knots {
                    let krec = &data[r_idx * 26..(r_idx + 1) * 26];
                    r_idx += 1;
                    let ksel = read_u16_end_at(krec, 0, ibm_pc)?;
                    if matches!(ksel, 1 | 2 | 4 | 5) {
                        let linked = ksel == 1 || ksel == 4;
                        let mut coords = [0.0_f64; 6];
                        for (c_i, slot) in coords.iter_mut().enumerate() {
                            let off = 2 + c_i * 4;
                            let raw_i32 = if ibm_pc {
                                i32::from_le_bytes([
                                    krec[off],
                                    krec[off + 1],
                                    krec[off + 2],
                                    krec[off + 3],
                                ])
                            } else {
                                i32::from_be_bytes([
                                    krec[off],
                                    krec[off + 1],
                                    krec[off + 2],
                                    krec[off + 3],
                                ])
                            };
                            *slot = (raw_i32 as f64) / FIXED_24_SCALE;
                        }
                        knots.push(BezierKnot {
                            in_ctrl: (coords[1], coords[0]),
                            anchor: (coords[3], coords[2]),
                            out_ctrl: (coords[5], coords[4]),
                            linked,
                        });
                    }
                }
                if !knots.is_empty() {
                    subpaths.push(BezierSubpath { closed, op, knots });
                }
            }
            _ => {}
        }
    }
    Ok((subpaths, even_odd))
}

/// Encode raw 26-byte Photoshop path records (`selector 6` + subpaths/knots) for Image Resources `1025` / `2000..=2998`.
pub fn encode_raw_path_records(subpaths: &[BezierSubpath]) -> Vec<u8> {
    let dummy = PsdVectorMask {
        subpaths: subpaths.to_vec(),
        ..Default::default()
    };
    let vmsk = encode_vmsk_block(&dummy);
    let recs_bytes = (2 + subpaths.len() + subpaths.iter().map(|s| s.knots.len()).sum::<usize>()) * 26;
    vmsk[8..8 + recs_bytes.min(vmsk.len().saturating_sub(8))].to_vec()
}

/// Parse `"vmsk"` or `"vsms"` Bezier Vector Mask block (`version: u32 = 3`, `flags: u32`, `N * 26`-byte path records).
pub fn parse_vmsk_block(buf: &[u8]) -> Result<PsdVectorMask, String> {
    parse_vmsk_block_endian(buf, false)
}

pub fn parse_vmsk_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdVectorMask, String> {
    if buf.len() < 8 {
        return Err("vmsk/vsms block shorter than 8-byte header".to_string());
    }
    let _version = read_u32_end_at(buf, 0, ibm_pc)?;
    let flags = read_u32_end_at(buf, 4, ibm_pc)?;
    let data = &buf[8..];
    let (subpaths, even_odd) = parse_raw_path_records_endian(data, ibm_pc)?;
    let mut initial_fill_all = false;
    let total_recs = data.len() / 26;
    for r_idx in 0..total_recs {
        let rec = &data[r_idx * 26..(r_idx + 1) * 26];
        if read_u16_end_at(rec, 0, ibm_pc)? == 8 {
            initial_fill_all = read_u16_end_at(rec, 2, ibm_pc)? != 0;
            break;
        }
    }
    Ok(PsdVectorMask {
        invert: (flags & 1) != 0,
        not_linked: (flags & 2) != 0,
        disabled: (flags & 4) != 0,
        initial_fill_all,
        even_odd,
        subpaths,
    })
}

/// Encode `PsdVectorMask` back into canonical Photoshop `"vmsk"` binary bytes (`version = 3`, `flags`, `26`-byte path records).
pub fn encode_vmsk_block(vmask: &PsdVectorMask) -> Vec<u8> {
    let total_knots: usize = vmask.subpaths.iter().map(|s| s.knots.len()).sum();
    let total_recs = 2 + vmask.subpaths.len() + total_knots;
    let mut out = Vec::with_capacity(8 + total_recs * 26);

    out.extend_from_slice(&3_u32.to_be_bytes()); // version = 3
    let mut flags = 0_u32;
    if vmask.invert {
        flags |= 1;
    }
    if vmask.not_linked {
        flags |= 2;
    }
    if vmask.disabled {
        flags |= 4;
    }
    out.extend_from_slice(&flags.to_be_bytes());

    // Record 0: `PSD_PATH_FILL_RULE` (`selector = 6`) — GIMP `get_layer_path` line 4813 requires record 0 to be `6`!
    let mut rec6 = [0_u8; 26];
    rec6[0..2].copy_from_slice(&6_u16.to_be_bytes());
    rec6[2..4].copy_from_slice(&u16::from(vmask.even_odd).to_be_bytes());
    out.extend_from_slice(&rec6);

    // Record 1: `PSD_PATH_FILL_INIT` (`selector = 8`)
    let mut rec8 = [0_u8; 26];
    rec8[0..2].copy_from_slice(&8_u16.to_be_bytes());
    rec8[2..4].copy_from_slice(&u16::from(vmask.initial_fill_all).to_be_bytes());
    out.extend_from_slice(&rec8);

    // Subpaths & Knots
    for sp in &vmask.subpaths {
        let mut hdr = [0_u8; 26];
        let len_sel: u16 = if sp.closed { 0 } else { 3 };
        hdr[0..2].copy_from_slice(&len_sel.to_be_bytes());
        hdr[2..4].copy_from_slice(&(sp.knots.len() as u16).to_be_bytes());
        hdr[4..6].copy_from_slice(&(sp.op as i16).to_be_bytes());
        out.extend_from_slice(&hdr);

        for k in &sp.knots {
            let mut krec = [0_u8; 26];
            let ksel: u16 = match (sp.closed, k.linked) {
                (true, true) => 1,
                (true, false) => 2,
                (false, true) => 4,
                (false, false) => 5,
            };
            krec[0..2].copy_from_slice(&ksel.to_be_bytes());
            let yx = [
                f64_to_fixed_8_24(k.in_ctrl.1),
                f64_to_fixed_8_24(k.in_ctrl.0),
                f64_to_fixed_8_24(k.anchor.1),
                f64_to_fixed_8_24(k.anchor.0),
                f64_to_fixed_8_24(k.out_ctrl.1),
                f64_to_fixed_8_24(k.out_ctrl.0),
            ];
            for (ci, val) in yx.iter().enumerate() {
                let off = 2 + ci * 4;
                krec[off..off + 4].copy_from_slice(&val.to_be_bytes());
            }
            out.extend_from_slice(&krec);
        }
    }

    if out.len() % 4 != 0 {
        let pad = 4 - (out.len() % 4);
        out.resize(out.len() + pad, 0);
    }
    out
}

/// Parse `"vscg"` Vector Stroke Content Data block (`4-char key` `"SoCo"`/`"GdFl"` + `u32 version` + `ActionDescriptor`).
pub fn parse_vscg_block(buf: &[u8]) -> Result<StyleFill, String> {
    parse_vscg_block_endian(buf, false)
}

pub fn parse_vscg_block_endian(buf: &[u8], ibm_pc: bool) -> Result<StyleFill, String> {
    if buf.len() < 8 {
        return Err("vscg block < 8 bytes".to_string());
    }
    let key = if ibm_pc {
        [buf[3], buf[2], buf[1], buf[0]]
    } else {
        [buf[0], buf[1], buf[2], buf[3]]
    };
    let (desc, _) = decode_action_descriptor_endian(&buf[8..], ibm_pc)?;
    if &key == b"PtFl" {
        Ok(StyleFill::Pattern(parse_pattern_fill_desc(&desc, &[])))
    } else if &key == b"GdFl" {
        let stops = desc
            .get_objc("Grad")
            .map(parse_desc_gradient_stops)
            .unwrap_or_else(|| {
                vec![
                    (0.0, Srgb8::BLACK.to_premul_linear()),
                    (1.0, Srgb8::WHITE.to_premul_linear()),
                ]
            });
        Ok(StyleFill::Gradient {
            stops,
            kind: parse_desc_grad_kind(desc.get_enum_val("Type")),
            angle_deg: desc.get_f64("Angl", 90.0) as f32,
            scale_pct: (desc.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
            reverse: desc.get_bool("Rvrs", false),
            offset_pct: (0.0, 0.0),
        })
    } else {
        let col = desc
            .get_objc("Clr ")
            .map(parse_desc_color)
            .unwrap_or_else(|| parse_desc_color(&desc));
        Ok(StyleFill::Solid(col))
    }
}

#[derive(Debug, Clone)]
pub struct PsdVectorStrokeSettings {
    pub fill_enabled: bool,
    pub stroke: Option<StrokeStyle>,
}

/// Parse `"vstk"` Vector Stroke Data block (`u32 version = 16` + `ActionDescriptor`).
pub fn parse_vstk_block(buf: &[u8]) -> Result<PsdVectorStrokeSettings, String> {
    parse_vstk_block_endian(buf, false)
}

pub fn parse_vstk_block_endian(
    buf: &[u8],
    ibm_pc: bool,
) -> Result<PsdVectorStrokeSettings, String> {
    if buf.len() < 4 {
        return Err("vstk block < 4 bytes".to_string());
    }
    let (d, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    let fill_enabled = d.get_bool("fillEnabled", true);
    let stroke_enabled = d.get_bool("strokeEnabled", false);
    let size = (d.get_f64("strokeStyleLineWidth", 0.0) as f32).max(0.0);
    if !stroke_enabled || size <= 0.0 {
        return Ok(PsdVectorStrokeSettings {
            fill_enabled,
            stroke: None,
        });
    }
    let opacity = (d.get_f64("strokeStyleOpacity", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let blend_mode = d
        .get_enum_val("strokeStyleBlendMode")
        .map(parse_desc_blend_mode)
        .unwrap_or(crate::app::operations::layer_modes::BlendMode::Normal);
    let position = match d.get_enum_val("strokeStyleLineAlignment") {
        Some("strokeStyleAlignOutside") => StrokePosition::Outside,
        Some("strokeStyleAlignCenter") => StrokePosition::Center,
        _ => StrokePosition::Inside,
    };
    let fill = if let Some(content) = d.get_objc("strokeStyleContent") {
        if let Some(grad) = content.get_objc("Grad") {
            StyleFill::Gradient {
                stops: parse_desc_gradient_stops(grad),
                kind: parse_desc_grad_kind(content.get_enum_val("Type")),
                angle_deg: content.get_f64("Angl", 90.0) as f32,
                scale_pct: (content.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
                reverse: content.get_bool("Rvrs", false),
                offset_pct: (0.0, 0.0),
            }
        } else {
            let col = content
                .get_objc("Clr ")
                .map(parse_desc_color)
                .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
            StyleFill::Solid(col)
        }
    } else {
        StyleFill::Solid(Srgb8::BLACK.to_premul_linear())
    };

    Ok(PsdVectorStrokeSettings {
        fill_enabled,
        stroke: Some(StrokeStyle {
            enabled: true,
            position,
            blend_mode,
            opacity,
            size,
            fill,
        }),
    })
}

