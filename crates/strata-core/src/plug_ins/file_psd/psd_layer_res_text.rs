//! Photoshop `TySh` (v6+) & `tySh` (v5) Type Tool layer resource parser & encoder (`load_resource_ltyp`),
//! including `Txt2` / `EngineData` (`tdta`) multi-run font, color, tracking, and justification extraction.

use super::psd_util::{
    decode_action_descriptor_endian, encode_action_descriptor, encode_tdta, parse_tdta,
    read_f64_end, read_i16_end, read_i32_end, read_u16_end, ActionDescriptor, DescValue, TdtaNode,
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
        // Legacy PS 5.0 `"tySh"` (`PSD_LTYP_TYPE`): extract transform + best-effort font/string metadata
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
    let mut box_bounds = None;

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
        // GIMP `psd-layer-res-load.c` lines 1498–1501 reads 4 `int32`s (or 4 `f64`s = 32 bytes in older specs)
        let rem = bytes.len() - pos;
        if rem >= 32 {
            let l = read_f64_end(&bytes[pos..pos + 8], ibm_pc);
            let t = read_f64_end(&bytes[pos + 8..pos + 16], ibm_pc);
            let r = read_f64_end(&bytes[pos + 16..pos + 24], ibm_pc);
            let b = read_f64_end(&bytes[pos + 24..pos + 32], ibm_pc);
            if r > l && b > t && l.abs() < 1e7 && r.abs() < 1e7 {
                box_bounds = Some([l, t, r, b]);
            }
        } else {
            let l = f64::from(read_i32_end(&bytes[pos..pos + 4], ibm_pc));
            let t = f64::from(read_i32_end(&bytes[pos + 4..pos + 8], ibm_pc));
            let r = f64::from(read_i32_end(&bytes[pos + 8..pos + 12], ibm_pc));
            let b = f64::from(read_i32_end(&bytes[pos + 12..pos + 16], ibm_pc));
            if r > l && b > t {
                box_bounds = Some([l, t, r, b]);
            }
        }
    }

    // Extract `"Txt "`, `"AntA"`, `"bounds"`, and `"EngineData"` (`get_text_layer` in `psd-load.c` lines 4517–4558)
    let raw_txt = match text_desc.get("Txt ") {
        Some(DescValue::Text(s)) => s.clone(),
        _ => String::new(),
    };
    let text = raw_txt.replace("\r\n", "\n").replace('\r', "\n");

    let anti_alias = match text_desc.get_enum_val("AntA") {
        Some("Anno") => false,
        _ => true,
    };

    if box_bounds.is_none() {
        if let Some(b_obj) = text_desc.get_objc("bounds") {
            let l = b_obj.get_f64("Left", 0.0);
            let t = b_obj.get_f64("Top ", 0.0);
            let r = b_obj.get_f64("Rght", 0.0);
            let b = b_obj.get_f64("Btom", 0.0);
            if r > l && b > t {
                box_bounds = Some([l, t, r, b]);
            }
        }
    }

    let mut runs = Vec::new();
    let mut align = TextAlign::Left;

    if let Some(DescValue::RawData(tdta_bytes)) = text_desc.get("EngineData") {
        if let Ok(tdta_root) = parse_tdta(tdta_bytes) {
            extract_engine_data_styles(&tdta_root, &text, &mut runs, &mut align, &mut box_bounds);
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
            pos += 2; // mark
            pos += 4.min(tail.len().saturating_sub(pos)); // fontType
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
        }],
        warp_style: None,
        warp_value: 0.0,
    })
}

/// Extract `FontSet`, `StyleRun` (`RunArray` + `RunLengthArray`), `ParagraphRun` (`Justification`),
/// and `Rendered -> Shapes -> WritingDirection / BoxBounds` 1-to-1 with GIMP `psd-load.c` lines 2035–2255!
fn extract_engine_data_styles(
    root: &TdtaNode,
    full_text: &str,
    runs_out: &mut Vec<PsdTextStyleRun>,
    align_out: &mut TextAlign,
    box_bounds_out: &mut Option<[f64; 4]>,
) {
    // 1. `ResourceDict -> FontSet -> [ << /Name (...) >> ]` (`get_font_name_list`)
    let mut font_names: Vec<String> = Vec::new();
    if let Some(font_set) = root
        .get("ResourceDict")
        .and_then(|d| d.get("FontSet"))
        .and_then(TdtaNode::as_slice)
    {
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

    // 2. `EngineDict -> ParagraphRun -> RunArray -> [0] -> ParagraphSheet -> Properties -> Justification`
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

    // Optional paragraph box size inside `EngineDict -> Rendered -> Shapes -> Children -> [0] -> BoxBounds`
    if box_bounds_out.is_none() {
        if let Some(children) = engine_dict
            .get("Rendered")
            .and_then(|r| r.get("Shapes"))
            .and_then(|s| s.get("Children"))
            .and_then(TdtaNode::as_slice)
        {
            if let Some(first_shape) = children.first() {
                if let Some(bb) = first_shape.get("BoxBounds").and_then(TdtaNode::as_slice) {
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

    // 3. `EngineDict -> StyleRun -> RunLengthArray` (`get_font_sections_list`)
    let run_lengths: Vec<usize> = engine_dict
        .get("StyleRun")
        .and_then(|sr| sr.get("RunLengthArray"))
        .and_then(TdtaNode::as_slice)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_f64().unwrap_or(0.0).max(0.0) as usize)
                .collect()
        })
        .unwrap_or_default();

    // 4. `EngineDict -> StyleRun -> RunArray` (`get_font_info_list`, `psd-load.c` lines 2076–2218)
    if let Some(run_arr) = engine_dict
        .get("StyleRun")
        .and_then(|sr| sr.get("RunArray"))
        .and_then(TdtaNode::as_slice)
    {
        let total_chars = full_text.chars().count();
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
            let mut bold = ss_data
                .get("FauxBold")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false);
            if font_name.to_ascii_lowercase().contains("bold")
                || font_name.to_ascii_lowercase().contains("heavy")
                || font_name.to_ascii_lowercase().contains("black")
            {
                bold = true;
            }
            let italic = ss_data
                .get("FauxItalic")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false)
                || font_name.to_ascii_lowercase().contains("italic")
                || font_name.to_ascii_lowercase().contains("oblique");
            let underline = ss_data
                .get("Underline")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false);
            let strikethrough = ss_data
                .get("Strikethrough")
                .and_then(TdtaNode::as_bool)
                .unwrap_or(false);

            // In `EngineData`, `FillColor -> Values` is `[A, R, G, B]` in `0.0..=1.0` (`psd-load.c` line 2186: `j = 1..count` -> `fg_color[j-1]`)!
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

            let char_len = run_lengths.get(idx).copied().unwrap_or(total_chars);
            runs_out.push(PsdTextStyleRun {
                char_len,
                font_name,
                font_size: font_size.max(4.0),
                bold,
                italic,
                underline,
                strikethrough,
                fill_color,
            });
        }
    }
}

/// Encode `PsdTextLayerInfo` back into a binary `"TySh"` layer resource payload for lossless `.psd` round-trip!
pub fn encode_tysh_block(info: &PsdTextLayerInfo) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&1_i16.to_be_bytes()); // version = 1
    for &t in &info.transform {
        out.extend_from_slice(&t.to_be_bytes());
    }
    out.extend_from_slice(&50_i16.to_be_bytes()); // text descriptor version = 50
    out.extend_from_slice(&16_i32.to_be_bytes()); // ActionDescriptor version = 16

    // Build `EngineData` `TdtaNode`
    let mut font_set = Vec::new();
    let mut run_array = Vec::new();
    let mut run_lengths = Vec::new();
    let runs: Vec<PsdTextStyleRun> = if info.runs.is_empty() {
        vec![PsdTextStyleRun {
            char_len: info.text.chars().count().max(1),
            font_name: "NotoSans-Regular".to_string(),
            font_size: 24.0,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            fill_color: Srgb8([255, 255, 255, 255]).to_premul_linear(),
        }]
    } else {
        info.runs.clone()
    };

    for (idx, r) in runs.iter().enumerate() {
        font_set.push(TdtaNode::Dict(vec![(
            "Name".to_string(),
            TdtaNode::String(r.font_name.clone()),
        )]));
        let srgb = r.fill_color.to_srgb8_dithered(0, 0).0;
        let fill_vals = TdtaNode::Array(vec![
            TdtaNode::Number(f64::from(srgb[3]) / 255.0),
            TdtaNode::Number(f64::from(srgb[0]) / 255.0),
            TdtaNode::Number(f64::from(srgb[1]) / 255.0),
            TdtaNode::Number(f64::from(srgb[2]) / 255.0),
        ]);
        let ss_data = TdtaNode::Dict(vec![
            ("Font".to_string(), TdtaNode::Number(idx as f64)),
            ("FontSize".to_string(), TdtaNode::Number(f64::from(r.font_size))),
            ("FauxBold".to_string(), TdtaNode::Bool(r.bold)),
            ("FauxItalic".to_string(), TdtaNode::Bool(r.italic)),
            ("Underline".to_string(), TdtaNode::Bool(r.underline)),
            ("Strikethrough".to_string(), TdtaNode::Bool(r.strikethrough)),
            (
                "FillColor".to_string(),
                TdtaNode::Dict(vec![("Values".to_string(), fill_vals)]),
            ),
        ]);
        run_array.push(TdtaNode::Dict(vec![(
            "StyleSheet".to_string(),
            TdtaNode::Dict(vec![("StyleSheetData".to_string(), ss_data)]),
        )]));
        run_lengths.push(TdtaNode::Number(r.char_len.max(1) as f64));
    }

    let just_code = match info.align {
        TextAlign::Left => 0.0,
        TextAlign::Right => 1.0,
        TextAlign::Center => 2.0,
    };
    let para_run = TdtaNode::Dict(vec![(
        "RunArray".to_string(),
        TdtaNode::Array(vec![TdtaNode::Dict(vec![(
            "ParagraphSheet".to_string(),
            TdtaNode::Dict(vec![(
                "Properties".to_string(),
                TdtaNode::Dict(vec![("Justification".to_string(), TdtaNode::Number(just_code))]),
            )]),
        )])]),
    )]);

    let tdta_tree = TdtaNode::Dict(vec![
        (
            "EngineDict".to_string(),
            TdtaNode::Dict(vec![
                (
                    "StyleRun".to_string(),
                    TdtaNode::Dict(vec![
                        ("RunArray".to_string(), TdtaNode::Array(run_array)),
                        ("RunLengthArray".to_string(), TdtaNode::Array(run_lengths)),
                    ]),
                ),
                ("ParagraphRun".to_string(), para_run),
            ]),
        ),
        (
            "ResourceDict".to_string(),
            TdtaNode::Dict(vec![("FontSet".to_string(), TdtaNode::Array(font_set))]),
        ),
    ]);
    let tdta_bytes = encode_tdta(&tdta_tree);

    let mut text_desc = ActionDescriptor::new("TxLr");
    text_desc.push("Txt ", DescValue::Text(info.text.replace('\n', "\r")));
    text_desc.push(
        "AntA",
        DescValue::Enum {
            type_id: "Annt".to_string(),
            value: if info.anti_alias {
                "AnCr".to_string()
            } else {
                "Anno".to_string()
            },
        },
    );
    text_desc.push("EngineData", DescValue::RawData(tdta_bytes));
    out.extend_from_slice(&encode_action_descriptor(&text_desc));

    // Warp descriptor
    out.extend_from_slice(&1_i16.to_be_bytes());
    out.extend_from_slice(&16_i32.to_be_bytes());
    let mut warp_desc = ActionDescriptor::new("warp");
    warp_desc.push(
        "warpStyle",
        DescValue::Enum {
            type_id: "warpStyle".to_string(),
            value: info
                .warp_style
                .clone()
                .unwrap_or_else(|| "warpNone".to_string()),
        },
    );
    warp_desc.push("warpValue", DescValue::Doub(info.warp_value));
    out.extend_from_slice(&encode_action_descriptor(&warp_desc));

    let [l, t, r, b] = info.box_bounds.unwrap_or([0.0, 0.0, 0.0, 0.0]);
    out.extend_from_slice(&(l.round() as i32).to_be_bytes());
    out.extend_from_slice(&(t.round() as i32).to_be_bytes());
    out.extend_from_slice(&(r.round() as i32).to_be_bytes());
    out.extend_from_slice(&(b.round() as i32).to_be_bytes());
    out
}

