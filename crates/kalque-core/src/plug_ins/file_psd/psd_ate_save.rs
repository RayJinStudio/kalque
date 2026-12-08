//! Canonical Adobe Text Engine (`ATE`) `EngineData` (`tdta`) + `TxLr` + `warp` encoder (`TySh`).

use super::psd_util::{encode_action_descriptor, encode_tdta, ActionDescriptor, DescValue, TdtaNode};
use crate::app::operations::layer_modes::Srgb8;
use crate::app::text::gimptextlayer::{PsdTextLayerInfo, PsdTextStyleRun};
use crate::app::text::gimptextlayout::TextAlign;

fn build_ate_stylesheet_data(font_idx: usize, r: &PsdTextStyleRun, line_height_mult: f32) -> TdtaNode {
    let srgb = r.fill_color.to_srgb8_dithered(0, 0).0;
    let fill_vals = TdtaNode::Array(vec![
        TdtaNode::Number(f64::from(srgb[3]) / 255.0),
        TdtaNode::Number(f64::from(srgb[0]) / 255.0),
        TdtaNode::Number(f64::from(srgb[1]) / 255.0),
        TdtaNode::Number(f64::from(srgb[2]) / 255.0),
    ]);
    let stroke_vals = TdtaNode::Array(vec![
        TdtaNode::Number(1.0),
        TdtaNode::Number(0.0),
        TdtaNode::Number(0.0),
        TdtaNode::Number(0.0),
    ]);
    let auto_leading = (line_height_mult - 1.22).abs() <= 0.025;
    let leading_pt = f64::from(r.font_size) * f64::from(line_height_mult.clamp(0.8, 4.0));
    // Note: if font PostScript name already specifies Bold/Black, avoid double-thickening with FauxBold in Photoshop!
    let fn_low = r.font_name.to_ascii_lowercase();
    let faux_bold = r.bold && !fn_low.contains("bold") && !fn_low.contains("black") && !fn_low.contains("heavy");
    TdtaNode::Dict(vec![
        ("Font".to_string(), TdtaNode::Int(font_idx as i64)),
        ("FontSize".to_string(), TdtaNode::Number(f64::from(r.font_size))),
        ("FauxBold".to_string(), TdtaNode::Bool(faux_bold)),
        ("FauxItalic".to_string(), TdtaNode::Bool(r.italic)),
        ("AutoLeading".to_string(), TdtaNode::Bool(auto_leading)),
        ("Leading".to_string(), TdtaNode::Number(leading_pt)),
        ("HorizontalScale".to_string(), TdtaNode::Number(1.0)),
        ("VerticalScale".to_string(), TdtaNode::Number(1.0)),
        ("Tracking".to_string(), TdtaNode::Int(i64::from(r.tracking))),
        ("AutoKerning".to_string(), TdtaNode::Bool(true)),
        ("Kerning".to_string(), TdtaNode::Int(0)),
        ("BaselineShift".to_string(), TdtaNode::Number(0.0)),
        ("FontCaps".to_string(), TdtaNode::Int(0)),
        ("FontBaseline".to_string(), TdtaNode::Int(0)),
        ("Underline".to_string(), TdtaNode::Bool(r.underline)),
        ("Strikethrough".to_string(), TdtaNode::Bool(r.strikethrough)),
        ("Ligatures".to_string(), TdtaNode::Bool(true)),
        ("DLigatures".to_string(), TdtaNode::Bool(false)),
        ("BaselineDirection".to_string(), TdtaNode::Int(2)),
        ("Tsume".to_string(), TdtaNode::Number(0.0)),
        ("StyleRunAlignment".to_string(), TdtaNode::Int(2)),
        ("Language".to_string(), TdtaNode::Int(0)),
        ("NoBreak".to_string(), TdtaNode::Bool(false)),
        (
            "FillColor".to_string(),
            TdtaNode::Dict(vec![
                ("Type".to_string(), TdtaNode::Int(1)),
                ("Values".to_string(), fill_vals),
            ]),
        ),
        (
            "StrokeColor".to_string(),
            TdtaNode::Dict(vec![
                ("Type".to_string(), TdtaNode::Int(1)),
                ("Values".to_string(), stroke_vals),
            ]),
        ),
        ("FillFlag".to_string(), TdtaNode::Bool(true)),
        ("StrokeFlag".to_string(), TdtaNode::Bool(false)),
        ("FillFirst".to_string(), TdtaNode::Bool(true)),
        ("YUnderline".to_string(), TdtaNode::Int(1)),
        ("OutlineWidth".to_string(), TdtaNode::Number(1.0)),
        ("CharacterDirection".to_string(), TdtaNode::Int(0)),
        ("HindiNumbers".to_string(), TdtaNode::Bool(false)),
        ("Kashida".to_string(), TdtaNode::Int(0)),
        ("DiacriticPos".to_string(), TdtaNode::Int(2)),
    ])
}

fn build_ate_paragraph_properties(just_code: i64, line_height_mult: f32) -> TdtaNode {
    TdtaNode::Dict(vec![
        ("Justification".to_string(), TdtaNode::Int(just_code)),
        ("FirstLineIndent".to_string(), TdtaNode::Number(0.0)),
        ("StartIndent".to_string(), TdtaNode::Number(0.0)),
        ("EndIndent".to_string(), TdtaNode::Number(0.0)),
        ("SpaceBefore".to_string(), TdtaNode::Number(0.0)),
        ("SpaceAfter".to_string(), TdtaNode::Number(0.0)),
        ("AutoHyphenate".to_string(), TdtaNode::Bool(true)),
        ("HyphenatedWordSize".to_string(), TdtaNode::Int(6)),
        ("PreHyphen".to_string(), TdtaNode::Int(2)),
        ("PostHyphen".to_string(), TdtaNode::Int(2)),
        ("ConsecutiveHyphens".to_string(), TdtaNode::Int(8)),
        ("Zone".to_string(), TdtaNode::Number(36.0)),
        (
            "WordSpacing".to_string(),
            TdtaNode::Array(vec![
                TdtaNode::Number(0.8),
                TdtaNode::Number(1.0),
                TdtaNode::Number(1.33),
            ]),
        ),
        (
            "LetterSpacing".to_string(),
            TdtaNode::Array(vec![
                TdtaNode::Number(0.0),
                TdtaNode::Number(0.0),
                TdtaNode::Number(0.0),
            ]),
        ),
        (
            "GlyphSpacing".to_string(),
            TdtaNode::Array(vec![
                TdtaNode::Number(1.0),
                TdtaNode::Number(1.0),
                TdtaNode::Number(1.0),
            ]),
        ),
        (
            "AutoLeading".to_string(),
            TdtaNode::Number(f64::from(line_height_mult.clamp(0.8, 4.0))),
        ),
        ("LeadingType".to_string(), TdtaNode::Int(0)),
        ("Hanging".to_string(), TdtaNode::Bool(false)),
        ("Burasagari".to_string(), TdtaNode::Bool(false)),
        ("KinsokuOrder".to_string(), TdtaNode::Int(0)),
        ("EveryLineComposer".to_string(), TdtaNode::Bool(false)),
    ])
}

fn build_ate_resource_dict(
    font_set: Vec<TdtaNode>,
    default_ss_data: TdtaNode,
    para_props: TdtaNode,
) -> TdtaNode {
    let kinsoku_set = TdtaNode::Array(vec![
        TdtaNode::Dict(vec![
            ("Name".to_string(), TdtaNode::String("None".to_string())),
            ("NoStart".to_string(), TdtaNode::String(String::new())),
            ("NoEnd".to_string(), TdtaNode::String(String::new())),
            ("Keep".to_string(), TdtaNode::String(String::new())),
            ("Hanging".to_string(), TdtaNode::String(String::new())),
        ]),
        TdtaNode::Dict(vec![
            (
                "Name".to_string(),
                TdtaNode::String("PhotoshopKinsokuHard".to_string()),
            ),
            (
                "NoStart".to_string(),
                TdtaNode::String("!),.:;?]}¢—’”•‥…℃℉、。々〉》」』】〕〗！），．：；？］｝｡｣､･".to_string()),
            ),
            (
                "NoEnd".to_string(),
                TdtaNode::String("$([{£¥‘“〈《「『【〔〖＄（［｛｢£¥".to_string()),
            ),
            ("Keep".to_string(), TdtaNode::String("—‥".to_string())),
            ("Hanging".to_string(), TdtaNode::String("、。.,".to_string())),
        ]),
    ]);
    let mojikumi_set = TdtaNode::Array(vec![
        TdtaNode::Dict(vec![(
            "InternalName".to_string(),
            TdtaNode::String("Photoshop6MojiKumiSet1".to_string()),
        )]),
        TdtaNode::Dict(vec![(
            "InternalName".to_string(),
            TdtaNode::String("Photoshop6MojiKumiSet2".to_string()),
        )]),
        TdtaNode::Dict(vec![(
            "InternalName".to_string(),
            TdtaNode::String("Photoshop6MojiKumiSet3".to_string()),
        )]),
        TdtaNode::Dict(vec![(
            "InternalName".to_string(),
            TdtaNode::String("Photoshop6MojiKumiSet4".to_string()),
        )]),
    ]);
    let para_sheet_set = TdtaNode::Array(vec![TdtaNode::Dict(vec![
        (
            "Name".to_string(),
            TdtaNode::String("Normal RGB".to_string()),
        ),
        ("DefaultStyleSheet".to_string(), TdtaNode::Int(0)),
        ("Properties".to_string(), para_props),
    ])]);
    let style_sheet_set = TdtaNode::Array(vec![TdtaNode::Dict(vec![
        (
            "Name".to_string(),
            TdtaNode::String("Normal RGB".to_string()),
        ),
        ("StyleSheetData".to_string(), default_ss_data),
    ])]);
    TdtaNode::Dict(vec![
        ("KinsokuSet".to_string(), kinsoku_set),
        ("MojiKumiSet".to_string(), mojikumi_set),
        ("TheNormalStyleSheet".to_string(), TdtaNode::Int(0)),
        ("TheNormalParagraphSheet".to_string(), TdtaNode::Int(0)),
        ("ParagraphSheetSet".to_string(), para_sheet_set),
        ("StyleSheetSet".to_string(), style_sheet_set),
        ("FontSet".to_string(), TdtaNode::Array(font_set)),
        ("SuperscriptSize".to_string(), TdtaNode::Number(0.583)),
        ("SuperscriptPosition".to_string(), TdtaNode::Number(0.333)),
        ("SubscriptSize".to_string(), TdtaNode::Number(0.583)),
        ("SubscriptPosition".to_string(), TdtaNode::Number(0.333)),
        ("SmallCapSize".to_string(), TdtaNode::Number(0.7)),
    ])
}

fn make_bounds_objc(class_id: &str, l: f64, t: f64, r: f64, b: f64) -> DescValue {
    let mut d = ActionDescriptor::new(class_id);
    d.push("Left", DescValue::UntF { unit: *b"#Pnt", val: l });
    d.push("Top ", DescValue::UntF { unit: *b"#Pnt", val: t });
    d.push("Rght", DescValue::UntF { unit: *b"#Pnt", val: r });
    d.push("Btom", DescValue::UntF { unit: *b"#Pnt", val: b });
    DescValue::Objc(d)
}

/// Encode `PsdTextLayerInfo` back into a binary `"TySh"` layer resource payload for lossless `.psd` round-trip!
pub fn encode_tysh_block(info: &PsdTextLayerInfo) -> Vec<u8> {
    encode_tysh_block_with_bounds(info, None, None)
}

/// Encode `PsdTextLayerInfo` with optional canvas pixel `[left, top, right, bottom]` and local rendered `(w, h)`.
pub fn encode_tysh_block_with_bounds(
    info: &PsdTextLayerInfo,
    pixel_rect: Option<[i32; 4]>,
    rendered_wh: Option<(f64, f64)>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&1_i16.to_be_bytes()); // version = 1
    for &t in &info.transform {
        out.extend_from_slice(&t.to_be_bytes());
    }
    out.extend_from_slice(&50_i16.to_be_bytes()); // text descriptor version = 50
    out.extend_from_slice(&16_i32.to_be_bytes()); // ActionDescriptor version = 16

    // Normalize line breaks to `\r`; `Editor.Text` in Adobe ATE MUST end with a trailing `\r`!
    let normalized_cr = info.text.replace("\r\n", "\r").replace('\n', "\r");
    let editor_text = format!("{normalized_cr}\r");
    let total_editor_u16 = editor_text.encode_utf16().count().max(1);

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
            tracking: 0,
        }]
    } else {
        info.runs.clone()
    };

    let has_cjk = info.text.chars().any(|c| !c.is_ascii());
    let norm_chars: Vec<char> = normalized_cr.chars().collect();
    let mut char_pos = 0_usize;
    let mut u16_consumed = 0_usize;

    let mut font_set = Vec::with_capacity(runs.len());
    let mut run_array = Vec::with_capacity(runs.len());
    let mut run_lengths = Vec::with_capacity(runs.len());

    for (idx, r) in runs.iter().enumerate() {
        let script_code = if has_cjk || r.font_name.to_ascii_lowercase().contains("cjk") {
            3_i64
        } else {
            0_i64
        };
        font_set.push(TdtaNode::Dict(vec![
            ("Name".to_string(), TdtaNode::String(r.font_name.clone())),
            ("Script".to_string(), TdtaNode::Int(script_code)),
            ("FontType".to_string(), TdtaNode::Int(1)),
            ("Synthetic".to_string(), TdtaNode::Int(0)),
        ]));

        let ss_data = build_ate_stylesheet_data(idx, r, info.line_height_mult);
        run_array.push(TdtaNode::Dict(vec![(
            "StyleSheet".to_string(),
            TdtaNode::Dict(vec![("StyleSheetData".to_string(), ss_data)]),
        )]));

        let u16_len = if idx + 1 == runs.len() {
            total_editor_u16.saturating_sub(u16_consumed).max(1)
        } else {
            let take = r.char_len.min(norm_chars.len().saturating_sub(char_pos));
            let slice_u16: usize = norm_chars[char_pos..char_pos + take]
                .iter()
                .map(|c| c.len_utf16())
                .sum();
            char_pos += take;
            let clamped = slice_u16
                .max(1)
                .min(total_editor_u16.saturating_sub(u16_consumed + 1).max(1));
            u16_consumed += clamped;
            clamped
        };
        run_lengths.push(TdtaNode::Int(u16_len as i64));
    }

    let default_ss_data = build_ate_stylesheet_data(0, &runs[0], info.line_height_mult);
    let just_code: i64 = match info.align {
        TextAlign::Left => 0,
        TextAlign::Right => 1,
        TextAlign::Center => 2,
    };
    let para_props = build_ate_paragraph_properties(just_code, info.line_height_mult);

    let para_sheet_entry = TdtaNode::Dict(vec![
        (
            "ParagraphSheet".to_string(),
            TdtaNode::Dict(vec![
                ("DefaultStyleSheet".to_string(), TdtaNode::Int(0)),
                ("Properties".to_string(), para_props.clone()),
            ]),
        ),
        (
            "Adjustments".to_string(),
            TdtaNode::Dict(vec![
                (
                    "Axis".to_string(),
                    TdtaNode::Array(vec![
                        TdtaNode::Number(1.0),
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(1.0),
                    ]),
                ),
                (
                    "XY".to_string(),
                    TdtaNode::Array(vec![TdtaNode::Number(0.0), TdtaNode::Number(0.0)]),
                ),
            ]),
        ),
    ]);

    let para_run = TdtaNode::Dict(vec![
        ("DefaultRunData".to_string(), para_sheet_entry.clone()),
        ("RunArray".to_string(), TdtaNode::Array(vec![para_sheet_entry])),
        (
            "RunLengthArray".to_string(),
            TdtaNode::Array(vec![TdtaNode::Int(total_editor_u16 as i64)]),
        ),
        ("IsJoinable".to_string(), TdtaNode::Int(2)),
    ]);

    let style_run = TdtaNode::Dict(vec![
        (
            "DefaultRunData".to_string(),
            TdtaNode::Dict(vec![(
                "StyleSheet".to_string(),
                TdtaNode::Dict(vec![("StyleSheetData".to_string(), default_ss_data.clone())]),
            )]),
        ),
        ("RunArray".to_string(), TdtaNode::Array(run_array)),
        ("RunLengthArray".to_string(), TdtaNode::Array(run_lengths)),
        ("IsJoinable".to_string(), TdtaNode::Int(1)),
    ]);

    // `Rendered -> Shapes`: `ShapeType = 0` (`PointBase`) vs `ShapeType = 1` (`BoxBounds`)
    let (shape_type, cookie_geom_key, cookie_geom_val) = if let Some([bl, bt, br, bb]) = info.box_bounds {
        (
            1_i64,
            "BoxBounds".to_string(),
            TdtaNode::Array(vec![
                TdtaNode::Number(bl),
                TdtaNode::Number(bt),
                TdtaNode::Number(br),
                TdtaNode::Number(bb),
            ]),
        )
    } else {
        (
            0_i64,
            "PointBase".to_string(),
            TdtaNode::Array(vec![TdtaNode::Number(0.0), TdtaNode::Number(0.0)]),
        )
    };

    let writing_dir: i64 = if info.vertical { 2 } else { 0 };
    let procession: i64 = if info.vertical { 1 } else { 0 };
    let mut shape_dict_entries = vec![
        ("ShapeType".to_string(), TdtaNode::Int(shape_type)),
        ("Procession".to_string(), TdtaNode::Int(procession)),
        (
            "Lines".to_string(),
            TdtaNode::Dict(vec![
                ("WritingDirection".to_string(), TdtaNode::Int(writing_dir)),
                ("Children".to_string(), TdtaNode::Array(Vec::new())),
            ]),
        ),
        (
            "Cookie".to_string(),
            TdtaNode::Dict(vec![(
                "Photoshop".to_string(),
                TdtaNode::Dict(vec![
                    ("ShapeType".to_string(), TdtaNode::Int(shape_type)),
                    (cookie_geom_key, cookie_geom_val.clone()),
                    (
                        "Base".to_string(),
                        TdtaNode::Dict(vec![
                            ("ShapeType".to_string(), TdtaNode::Int(shape_type)),
                            (
                                "TransformPoint0".to_string(),
                                TdtaNode::Array(vec![TdtaNode::Number(1.0), TdtaNode::Number(0.0)]),
                            ),
                            (
                                "TransformPoint1".to_string(),
                                TdtaNode::Array(vec![TdtaNode::Number(0.0), TdtaNode::Number(1.0)]),
                            ),
                            (
                                "TransformPoint2".to_string(),
                                TdtaNode::Array(vec![TdtaNode::Number(0.0), TdtaNode::Number(0.0)]),
                            ),
                        ]),
                    ),
                ]),
            )]),
        ),
    ];
    if shape_type == 1 {
        shape_dict_entries.push(("BoxBounds".to_string(), cookie_geom_val));
    }

    let rendered_dict = TdtaNode::Dict(vec![
        ("Version".to_string(), TdtaNode::Int(1)),
        (
            "Shapes".to_string(),
            TdtaNode::Dict(vec![
                ("WritingDirection".to_string(), TdtaNode::Int(writing_dir)),
                (
                    "Children".to_string(),
                    TdtaNode::Array(vec![TdtaNode::Dict(shape_dict_entries)]),
                ),
            ]),
        ),
    ]);

    let grid_info = TdtaNode::Dict(vec![
        ("GridIsOn".to_string(), TdtaNode::Bool(false)),
        ("ShowGrid".to_string(), TdtaNode::Bool(false)),
        ("GridSize".to_string(), TdtaNode::Number(18.0)),
        ("GridLeading".to_string(), TdtaNode::Number(22.0)),
        (
            "GridColor".to_string(),
            TdtaNode::Dict(vec![
                ("Type".to_string(), TdtaNode::Int(1)),
                (
                    "Values".to_string(),
                    TdtaNode::Array(vec![
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(1.0),
                    ]),
                ),
            ]),
        ),
        (
            "GridLeadingFillColor".to_string(),
            TdtaNode::Dict(vec![
                ("Type".to_string(), TdtaNode::Int(1)),
                (
                    "Values".to_string(),
                    TdtaNode::Array(vec![
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(0.0),
                        TdtaNode::Number(1.0),
                    ]),
                ),
            ]),
        ),
        ("AlignLineHeightToGridFlags".to_string(), TdtaNode::Bool(false)),
    ]);

    let res_dict = build_ate_resource_dict(font_set, default_ss_data, para_props);

    let tdta_tree = TdtaNode::Dict(vec![
        (
            "EngineDict".to_string(),
            TdtaNode::Dict(vec![
                (
                    "Editor".to_string(),
                    TdtaNode::Dict(vec![("Text".to_string(), TdtaNode::String(editor_text))]),
                ),
                ("ParagraphRun".to_string(), para_run),
                ("StyleRun".to_string(), style_run),
                ("GridInfo".to_string(), grid_info),
                (
                    "AntiAlias".to_string(),
                    TdtaNode::Int(if info.anti_alias { 4 } else { 0 }),
                ),
                ("UseFractionalGlyphWidths".to_string(), TdtaNode::Bool(true)),
                ("Rendered".to_string(), rendered_dict),
            ]),
        ),
        ("ResourceDict".to_string(), res_dict.clone()),
        ("DocumentResources".to_string(), res_dict),
    ]);
    let tdta_bytes = encode_tdta(&tdta_tree);

    let primary_sz = f64::from(runs[0].font_size).max(4.0);
    let ascent = primary_sz * 0.82;
    let est_w = f64::from(info.text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as u32)
        * primary_sz
        * 0.65;
    let est_h = f64::from(info.text.lines().count().max(1) as u32)
        * primary_sz
        * f64::from(info.line_height_mult.max(1.0));
    let (rw, rh) = rendered_wh.unwrap_or((est_w.max(8.0), est_h.max(primary_sz)));

    let (b_l, b_t, b_r, b_b, bb_l, bb_t, bb_r, bb_b) = if let Some([bl, bt, br, bb]) = info.box_bounds {
        (bl, bt, br, bb, bl, bt, bl + rw.max(1.0), bt + rh.max(1.0))
    } else {
        let local_l = match info.align {
            TextAlign::Left => 0.0,
            TextAlign::Center => -rw * 0.5,
            TextAlign::Right => -rw,
        };
        let local_r = local_l + rw.max(1.0);
        let local_t = -ascent;
        let local_b = (rh - ascent).max(primary_sz * 0.2);
        (local_l, local_t, local_r, local_b, local_l, local_t, local_r, local_b)
    };

    let mut text_desc = ActionDescriptor::new("TxLr");
    text_desc.push("Txt ", DescValue::Text(normalized_cr));
    text_desc.push(
        "textGridding",
        DescValue::Enum {
            type_id: "textGridding".to_string(),
            value: "None".to_string(),
        },
    );
    let ornt_val = if info.vertical { "Vrtc" } else { "Hrzn" };
    text_desc.push(
        "Ornt",
        DescValue::Enum {
            type_id: "Ornt".to_string(),
            value: ornt_val.to_string(),
        },
    );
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
    text_desc.push("bounds", make_bounds_objc("bounds", b_l, b_t, b_r, b_b));
    text_desc.push(
        "boundingBox",
        make_bounds_objc("boundingBox", bb_l, bb_t, bb_r, bb_b),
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
    warp_desc.push("warpPerspective", DescValue::Doub(0.0));
    warp_desc.push("warpPerspectiveOther", DescValue::Doub(0.0));
    warp_desc.push(
        "warpRotate",
        DescValue::Enum {
            type_id: "Ornt".to_string(),
            value: "Hrzn".to_string(),
        },
    );
    out.extend_from_slice(&encode_action_descriptor(&warp_desc));

    let [px_l, px_t, px_r, px_b] = pixel_rect.unwrap_or_else(|| {
        let tx = info.transform[4];
        let ty = info.transform[5];
        [
            (tx + bb_l).floor() as i32,
            (ty + bb_t).floor() as i32,
            (tx + bb_r).ceil() as i32,
            (ty + bb_b).ceil() as i32,
        ]
    });
    out.extend_from_slice(&px_l.to_be_bytes());
    out.extend_from_slice(&px_t.to_be_bytes());
    out.extend_from_slice(&px_r.to_be_bytes());
    out.extend_from_slice(&px_b.to_be_bytes());
    out
}
