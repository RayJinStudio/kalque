//! Photoshop `TySh` (v6+) & `tySh` (v5) Type Tool layer resource parser & encoder (`load_resource_ltyp`),
//! emitting full canonical Adobe Text Engine (`ATE`) `EngineData` (`tdta`) + `TxLr` + `warp` descriptors
//! so exported text layers are 100% live-editable with the Type Tool in Photoshop, Photopea, and GIMP.

use super::psd_util::{
    decode_action_descriptor_endian, parse_tdta, read_f64_end, read_i16_end, read_i32_end,
    read_u16_end, DescValue, TdtaNode,
};
use crate::app::operations::layer_modes::{PremulRgba, Srgb8};
use crate::app::text::gimptextlayer::{PsdTextLayerInfo, PsdTextStyleRun};
use crate::app::text::gimptextlayout::TextAlign;

/// Parse Photoshop 6+ `"TySh"` or Photoshop 5 `"tySh"` Type Tool block (`load_resource_ltyp` + `get_text_layer`).
pub fn parse_tysh_block(bytes: &[u8], is_modern_tysh: bool, ibm_pc: bool) -> Result<PsdTextLayerInfo, String> {
    if bytes.len() < 50 {
        return Err("TySh/tySh block shorter than 50-byte transform header".to_string());
    }
    let version = read_i16_end(&bytes[0..2], ibm_pc);
    if version != 1 {
        return Err(format!("Unsupported TySh version {version}"));
    }
    let mut transform = [0.0_f64; 6];
    for i in 0..6 {
        let off = 2 + i * 8;
        transform[i] = read_f64_end(&bytes[off..off + 8], ibm_pc);
    }

    if !is_modern_tysh {
        return parse_legacy_tysh5(&bytes[50..], transform, ibm_pc);
    }

    if bytes.len() < 56 {
        return Err("Truncated TySh descriptor header".to_string());
    }
    let _text_desc_vers = read_i16_end(&bytes[50..52], ibm_pc);
    let _desc_version = read_i32_end(&bytes[52..56], ibm_pc);

    let (text_desc, consumed_td) = decode_action_descriptor_endian(&bytes[56..], ibm_pc)?;
    let mut pos = 56 + consumed_td;

    let mut warp_style = None;
    let mut warp_value = 0.0;
    let mut fallback_rect_bounds = None;

    if pos + 6 <= bytes.len() {
        let _warp_ver = read_i16_end(&bytes[pos..pos + 2], ibm_pc);
        let _warp_desc_ver = read_i32_end(&bytes[pos + 2..pos + 6], ibm_pc);
        pos += 6;
        if let Ok((warp_desc, consumed_wd)) = decode_action_descriptor_endian(&bytes[pos..], ibm_pc) {
            pos += consumed_wd;
            warp_style = warp_desc.get_enum_val("warpStyle").map(str::to_string);
            warp_value = warp_desc.get_f64("warpValue", 0.0);
        }
    }

    if pos + 16 <= bytes.len() {
        let rem = bytes.len() - pos;
        if rem >= 32 {
            let l = read_f64_end(&bytes[pos..pos + 8], ibm_pc);
            let t = read_f64_end(&bytes[pos + 8..pos + 16], ibm_pc);
            let r = read_f64_end(&bytes[pos + 16..pos + 24], ibm_pc);
            let b = read_f64_end(&bytes[pos + 24..pos + 32], ibm_pc);
            if r > l && b > t && l.abs() < 1e7 && r.abs() < 1e7 {
                fallback_rect_bounds = Some([l, t, r, b]);
            }
        } else {
            let l = f64::from(read_i32_end(&bytes[pos..pos + 4], ibm_pc));
            let t = f64::from(read_i32_end(&bytes[pos + 4..pos + 8], ibm_pc));
            let r = f64::from(read_i32_end(&bytes[pos + 8..pos + 12], ibm_pc));
            let b = f64::from(read_i32_end(&bytes[pos + 12..pos + 16], ibm_pc));
            if r > l && b > t && l == 0.0 && t == 0.0 {
                fallback_rect_bounds = Some([l, t, r, b]);
            }
        }
    }

    let raw_txt = match text_desc.get("Txt ") {
        Some(DescValue::Text(s)) => s.clone(),
        _ => String::new(),
    };
    let text = raw_txt.replace("\r\n", "\n").replace('\r', "\n");

    let anti_alias = !matches!(text_desc.get_enum_val("AntA"), Some("Anno"));
    let mut vertical = matches!(text_desc.get_enum_val("Ornt"), Some("Vrtc"));

    let mut runs = Vec::new();
    let mut align = TextAlign::Left;
    let mut box_bounds = None;
    let mut explicit_shape_type: Option<i32> = None;
    let mut line_height_mult = 1.22_f32;

    if let Some(DescValue::RawData(tdta_bytes)) = text_desc.get("EngineData") {
        if let Ok(tdta_root) = parse_tdta(tdta_bytes) {
            extract_engine_data_styles(
                &tdta_root,
                &text,
                &mut runs,
                &mut align,
                &mut box_bounds,
                &mut explicit_shape_type,
                &mut line_height_mult,
                &mut vertical,
            );
        }
    }

    // Only fall back to `bounds` or trailing rect if `EngineData` did not explicitly declare `ShapeType == 0` (Point Text)!
    if box_bounds.is_none() && explicit_shape_type != Some(0) {
        if let Some(b_obj) = text_desc.get_objc("bounds") {
            let l = b_obj.get_f64("Left", 0.0);
            let t = b_obj.get_f64("Top ", 0.0);
            let r = b_obj.get_f64("Rght", 0.0);
            let b = b_obj.get_f64("Btom", 0.0);
            if r > l && b > t && t >= 0.0 {
                box_bounds = Some([l, t, r, b]);
            }
        }
        if box_bounds.is_none() {
            box_bounds = fallback_rect_bounds;
        }
    }

    if runs.is_empty() && !text.is_empty() {
        runs.push(PsdTextStyleRun {
            char_len: text.chars().count(),
            font_name: "NotoSans-Regular".to_string(),
            font_size: 24.0,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            fill_color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
            tracking: 0,
        });
    }

    Ok(PsdTextLayerInfo {
        transform,
        text,
        anti_alias,
        align,
        box_bounds,
        runs,
        warp_style,
        warp_value,
        line_height_mult,
        vertical,
    })
}

fn parse_legacy_tysh5(
    tail: &[u8],
    transform: [f64; 6],
    ibm_pc: bool,
) -> Result<PsdTextLayerInfo, String> {
    let mut pos = 0_usize;
    let mut font_name = "NotoSans-Regular".to_string();
    let mut font_size = 24.0_f32;
    if pos + 4 <= tail.len() {
        let _font_ver = read_u16_end(&tail[pos..pos + 2], ibm_pc);
        let face_count = read_u16_end(&tail[pos + 2..pos + 4], ibm_pc) as usize;
        pos += 4;
        for f_idx in 0..face_count {
            if pos + 3 > tail.len() {
                break;
            }
            pos += 2;
            pos += 4.min(tail.len().saturating_sub(pos));
            for s_idx in 0..4 {
                if pos >= tail.len() {
                    break;
                }
                let slen = tail[pos] as usize;
                pos += 1;
                let end = (pos + slen).min(tail.len());
                if f_idx == 0 && s_idx == 0 && end > pos {
                    font_name = String::from_utf8_lossy(&tail[pos..end]).into_owned();
                }
                pos = end;
                if (1 + slen) % 2 != 0 && pos < tail.len() {
                    pos += 1;
                }
            }
            pos = (pos + 2).min(tail.len());
        }
        if pos + 2 <= tail.len() {
            let style_count = read_u16_end(&tail[pos..pos + 2], ibm_pc) as usize;
            pos += 2;
            for s_idx in 0..style_count {
                if pos + 26 > tail.len() {
                    break;
                }
                let sz_fixed = read_i32_end(&tail[pos + 6..pos + 10], ibm_pc);
                if s_idx == 0 && sz_fixed > 0 {
                    font_size = (sz_fixed as f32 / 65536.0).clamp(6.0, 512.0);
                }
                pos += 26;
            }
        }
    }
    Ok(PsdTextLayerInfo {
        transform,
        text: String::new(),
        anti_alias: true,
        align: TextAlign::Left,
        box_bounds: None,
        runs: vec![PsdTextStyleRun {
            char_len: 0,
            font_name,
            font_size,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            fill_color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
            tracking: 0,
        }],
        warp_style: None,
        warp_value: 0.0,
        line_height_mult: 1.22,
        vertical: false,
    })
}

/// Extract `FontSet`, `StyleRun`, `ParagraphRun`, and `Rendered -> Shapes -> ShapeType / BoxBounds`
/// 1-to-1 with GIMP `psd-load.c` lines 2035–2255 and Adobe ATE `EngineData`.
fn extract_engine_data_styles(
    root: &TdtaNode,
    full_text: &str,
    runs_out: &mut Vec<PsdTextStyleRun>,
    align_out: &mut TextAlign,
    box_bounds_out: &mut Option<[f64; 4]>,
    shape_type_out: &mut Option<i32>,
    line_height_mult_out: &mut f32,
    vertical_out: &mut bool,
) {
    let mut font_names: Vec<String> = Vec::new();
    let font_set_opt = root
        .get("ResourceDict")
        .and_then(|d| d.get("FontSet"))
        .or_else(|| root.get("DocumentResources").and_then(|d| d.get("FontSet")))
        .and_then(TdtaNode::as_slice);
    if let Some(font_set) = font_set_opt {
        for item in font_set {
            let name = item
                .get("Name")
                .and_then(TdtaNode::as_str)
                .unwrap_or("NotoSans-Regular")
                .to_string();
            font_names.push(name);
        }
    }

    let engine_dict = root.get("EngineDict").unwrap_or(root);

    if let Some(para_runs) = engine_dict
        .get("ParagraphRun")
        .and_then(|p| p.get("RunArray"))
        .and_then(TdtaNode::as_slice)
    {
        if let Some(first_para) = para_runs.first() {
            if let Some(just) = first_para
                .get("ParagraphSheet")
                .and_then(|ps| ps.get("Properties"))
                .and_then(|pr| pr.get("Justification"))
                .and_then(TdtaNode::as_f64)
            {
                *align_out = match just.round() as i32 {
                    1 | 4 => TextAlign::Right,
                    2 | 5 => TextAlign::Center,
                    _ => TextAlign::Left,
                };
            }
        }
    }

    if let Some(shapes) = engine_dict.get("Rendered").and_then(|r| r.get("Shapes")) {
        if shapes.get("WritingDirection").and_then(TdtaNode::as_f64).is_some_and(|w| w.round() as i32 == 2) {
            *vertical_out = true;
        }
    }
    if let Some(children) = engine_dict
        .get("Rendered")
        .and_then(|r| r.get("Shapes"))
        .and_then(|s| s.get("Children"))
        .and_then(TdtaNode::as_slice)
    {
        if let Some(first_shape) = children.first() {
            let ps_cookie = first_shape.get("Cookie").and_then(|c| c.get("Photoshop"));
            if let Some(st) = ps_cookie
                .and_then(|p| p.get("ShapeType"))
                .or_else(|| first_shape.get("ShapeType"))
                .and_then(TdtaNode::as_f64)
            {
                *shape_type_out = Some(st.round() as i32);
            }
            if *shape_type_out != Some(0) && box_bounds_out.is_none() {
                let bb_opt = ps_cookie
                    .and_then(|p| p.get("BoxBounds"))
                    .or_else(|| first_shape.get("BoxBounds"))
                    .and_then(TdtaNode::as_slice);
                if let Some(bb) = bb_opt {
                    if bb.len() >= 4 {
                        let l = bb[0].as_f64().unwrap_or(0.0);
                        let t = bb[1].as_f64().unwrap_or(0.0);
                        let r = bb[2].as_f64().unwrap_or(0.0);
                        let b = bb[3].as_f64().unwrap_or(0.0);
                        if r > l && b > t {
                            *box_bounds_out = Some([l, t, r, b]);
                        }
                    }
                }
            }
        }
    }

    let raw_run_lengths: Vec<usize> = engine_dict
        .get("StyleRun")
        .and_then(|sr| sr.get("RunLengthArray"))
        .and_then(TdtaNode::as_slice)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_f64().unwrap_or(0.0).max(0.0) as usize)
                .collect()
        })
        .unwrap_or_default();

    // Map UTF-16 code unit run lengths (which include trailing `\r` in `Editor.Text`) back to Unicode scalar `char_len`!
    let chars: Vec<char> = full_text.chars().collect();
    let total_chars = chars.len();
    let mut char_run_lengths = Vec::with_capacity(raw_run_lengths.len());
    let mut char_cursor = 0_usize;
    for (ri, &u16_target) in raw_run_lengths.iter().enumerate() {
        if ri + 1 == raw_run_lengths.len() {
            // Final run absorbs remaining chars (stripping ATE's trailing `\r` unit automatically)
            char_run_lengths.push(total_chars.saturating_sub(char_cursor));
            char_cursor = total_chars;
        } else {
            let mut u16_acc = 0_usize;
            let start_c = char_cursor;
            while char_cursor < total_chars && u16_acc < u16_target {
                u16_acc += chars[char_cursor].len_utf16();
                char_cursor += 1;
            }
            char_run_lengths.push(char_cursor - start_c);
        }
    }

    if let Some(run_arr) = engine_dict
        .get("StyleRun")
        .and_then(|sr| sr.get("RunArray"))
        .and_then(TdtaNode::as_slice)
    {
        for (idx, item) in run_arr.iter().enumerate() {
            let Some(ss_data) = item
                .get("StyleSheet")
                .and_then(|s| s.get("StyleSheetData"))
            else {
                continue;
            };
            let font_idx = ss_data
                .get("Font")
                .and_then(TdtaNode::as_f64)
                .unwrap_or(0.0)
                .max(0.0) as usize;
            let font_name = font_names
                .get(font_idx)
                .cloned()
                .unwrap_or_else(|| "NotoSans-Regular".to_string());
            let font_size = ss_data
                .get("FontSize")
                .and_then(TdtaNode::as_f64)
                .unwrap_or(24.0) as f32;

            if idx == 0 && font_size > 1.0 {
                let auto_lead = ss_data
                    .get("AutoLeading")
                    .and_then(TdtaNode::as_bool)
                    .unwrap_or(true);
                if !auto_lead {
                    if let Some(lead) = ss_data.get("Leading").and_then(TdtaNode::as_f64) {
                        if lead > 1.0 {
                            *line_height_mult_out = ((lead as f32) / font_size).clamp(0.8, 4.0);
                        }
                    }
                }
            }

            let mut bold = ss_data
                .get("FauxBold")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false);
            let fn_low = font_name.to_ascii_lowercase();
            if fn_low.contains("bold") || fn_low.contains("heavy") || fn_low.contains("black") {
                bold = true;
            }
            let italic = ss_data
                .get("FauxItalic")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false)
                || fn_low.contains("italic")
                || fn_low.contains("oblique");
            let underline = ss_data
                .get("Underline")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false);
            let strikethrough = ss_data
                .get("Strikethrough")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false);

            let mut fill_color = Srgb8([0, 0, 0, 255]).to_premul_linear();
            if let Some(vals) = ss_data
                .get("FillColor")
                .and_then(|fc| fc.get("Values"))
                .and_then(TdtaNode::as_slice)
            {
                if vals.len() >= 4 {
                    let a = (vals[0].as_f64().unwrap_or(1.0) as f32).clamp(0.0, 1.0);
                    let r = (vals[1].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 1.0);
                    let g = (vals[2].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 1.0);
                    let b = (vals[3].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 1.0);
                    fill_color = PremulRgba::from_perceptual_srgba(r, g, b, a);
                } else if vals.len() == 3 {
                    let r = (vals[0].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 1.0);
                    let g = (vals[1].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 1.0);
                    let b = (vals[2].as_f64().unwrap_or(0.0) as f32).clamp(0.0, 1.0);
                    fill_color = PremulRgba::from_perceptual_srgba(r, g, b, 1.0);
                }
            }

            let tracking = ss_data
                .get("Tracking")
                .and_then(TdtaNode::as_f64)
                .unwrap_or(0.0)
                .round() as i32;

            let char_len = char_run_lengths
                .get(idx)
                .copied()
                .filter(|&c| c > 0)
                .unwrap_or_else(|| total_chars.max(1));
            runs_out.push(PsdTextStyleRun {
                char_len,
                font_name,
                font_size: font_size.max(4.0),
                bold,
                italic,
                underline,
                strikethrough,
                fill_color,
                tracking,
            });
        }
    }
}


pub use super::psd_ate_save::{encode_tysh_block, encode_tysh_block_with_bounds};
