//! PSD Type Tool Layers (`TySh` / `tySh` + `Txt2` + PostScript/PDF `EngineData` `tdta` parser),
//! Smart Objects & Linked Layers (`plLd` / `SoLd` / `SoLE` + `lnkD` / `lnk2` / `lnk3` / `lnkE`),
//! and Extended Document Resources (Resolution `1005`, DisplayInfo `1007`/`1077`, Guides `1032`,
//! Thumbnails `1033`/`1036`, Saved/Working/Clipping Paths `1025`/`2000..2999`, Layer Comps `1065`).
//!
//! Clean-room Rust implementation modeled 1-to-1 on GNOME GIMP's `plug-ins/file-psd/`
//! (`parse_tdta` in `psd-util.c`, `load_resource_ltyp`/`load_resource_ltxt`/`load_resource_lpla`/`load_resource_llnk`
//! in `psd-layer-res-load.c`, `get_text_layer`/`get_linked_layer` in `psd-load.c`, and `psd-image-res-load.c`).

use crate::color::{cielab_to_linear_rgb, BlendMode, PremulRgba, Srgb8};
use crate::psd_adj_vec::{parse_raw_path_records_endian, PsdBezierSubpath};
use crate::psd_fx::{
    decode_action_descriptor_endian, encode_action_descriptor, ActionDescriptor, DescValue,
};
use crate::text::{render_text_block, TextAlign};
use crate::tile::TileSurface;
use crate::vfs::read_asset_bytes;
use crate::warp::{perspective_warp, resize_lanczos3};
use std::path::{Path, PathBuf};

// ============================================================================
// Endianness Helpers (`8BIM` Big-Endian vs `MIB8` Little-Endian `ibm_pc_format`)
// ============================================================================

#[inline]
pub(crate) fn read_u16_end(b: &[u8], ibm_pc: bool) -> u16 {
    if ibm_pc {
        u16::from_le_bytes([b[0], b[1]])
    } else {
        u16::from_be_bytes([b[0], b[1]])
    }
}

#[inline]
pub(crate) fn read_i16_end(b: &[u8], ibm_pc: bool) -> i16 {
    if ibm_pc {
        i16::from_le_bytes([b[0], b[1]])
    } else {
        i16::from_be_bytes([b[0], b[1]])
    }
}

#[inline]
pub(crate) fn read_u32_end(b: &[u8], ibm_pc: bool) -> u32 {
    if ibm_pc {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    } else {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    }
}

#[inline]
pub(crate) fn read_i32_end(b: &[u8], ibm_pc: bool) -> i32 {
    if ibm_pc {
        i32::from_le_bytes([b[0], b[1], b[2], b[3]])
    } else {
        i32::from_be_bytes([b[0], b[1], b[2], b[3]])
    }
}

#[inline]
pub(crate) fn read_u64_end(b: &[u8], ibm_pc: bool) -> u64 {
    if ibm_pc {
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    } else {
        u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }
}

#[inline]
pub(crate) fn read_f64_end(b: &[u8], ibm_pc: bool) -> f64 {
    if ibm_pc {
        f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    } else {
        f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }
}

#[inline]
pub(crate) fn read_fourcc_end(b: &[u8], ibm_pc: bool) -> [u8; 4] {
    if ibm_pc {
        [b[3], b[2], b[1], b[0]]
    } else {
        [b[0], b[1], b[2], b[3]]
    }
}

fn read_unicode_str_at(buf: &[u8], pos: &mut usize, ibm_pc: bool) -> Result<String, String> {
    if *pos + 4 > buf.len() {
        return Err("PSD UnicodeString unexpected EOF".to_string());
    }
    let count = read_u32_end(&buf[*pos..*pos + 4], ibm_pc) as usize;
    *pos += 4;
    if count > 1_000_000 || *pos + count * 2 > buf.len() {
        return Err(format!("PSD UnicodeString invalid count {count}"));
    }
    let mut units = Vec::with_capacity(count);
    for _ in 0..count {
        let u = read_u16_end(&buf[*pos..*pos + 2], ibm_pc);
        *pos += 2;
        if u != 0 {
            units.push(u);
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

// ============================================================================
// 1. PostScript/PDF-Style `EngineData` (`tdta`) Parser & Serializer (`parse_tdta`)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub enum TdtaNode {
    Dict(Vec<(String, TdtaNode)>),
    Array(Vec<TdtaNode>),
    String(String),
    Number(f64),
    Bool(bool),
    Name(String),
}

impl TdtaNode {
    pub fn get(&self, key: &str) -> Option<&TdtaNode> {
        match self {
            TdtaNode::Dict(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_slice(&self) -> Option<&[TdtaNode]> {
        match self {
            TdtaNode::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            TdtaNode::String(s) | TdtaNode::Name(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            TdtaNode::Number(v) => Some(*v),
            TdtaNode::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            TdtaNode::Bool(b) => Some(*b),
            TdtaNode::Number(n) => Some(*n != 0.0),
            TdtaNode::String(s) => match s.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Parse Photoshop's `EngineData` / `Txt2` byte stream (`parse_tdta` in GIMP `psd-util.c` lines 1332–1788).
pub fn parse_tdta(bytes: &[u8]) -> Result<TdtaNode, String> {
    let mut pos = 0;
    skip_tdta_ws(bytes, &mut pos);
    if pos + 2 <= bytes.len() && &bytes[pos..pos + 2] == b"<<" {
        parse_tdta_dict(bytes, &mut pos, 0)
    } else {
        // Top-level implicit dictionary (some `Txt2` streams start directly with `/EngineDict << ... >>`)
        let mut entries = Vec::new();
        while pos < bytes.len() {
            skip_tdta_ws(bytes, &mut pos);
            if pos >= bytes.len() {
                break;
            }
            if bytes[pos] == b'/' {
                let key = parse_tdta_name(bytes, &mut pos);
                skip_tdta_ws(bytes, &mut pos);
                if pos < bytes.len() {
                    let val = parse_tdta_value(bytes, &mut pos, 0)?;
                    entries.push((key, val));
                }
            } else {
                pos += 1;
            }
        }
        Ok(TdtaNode::Dict(entries))
    }
}

fn skip_tdta_ws(b: &[u8], pos: &mut usize) {
    while *pos < b.len() {
        let c = b[*pos];
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x00) {
            *pos += 1;
        } else if *pos + 1 < b.len() && c == 0xFE && b[*pos + 1] == 0xFF {
            *pos += 2;
        } else {
            break;
        }
    }
}

fn is_tdta_delim(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'<' | b'>' | b'[' | b']' | b'(' | b')'
    )
}

fn parse_tdta_name(b: &[u8], pos: &mut usize) -> String {
    if *pos < b.len() && b[*pos] == b'/' {
        *pos += 1;
    }
    let start = *pos;
    while *pos < b.len() && !is_tdta_delim(b[*pos]) {
        *pos += 1;
    }
    String::from_utf8_lossy(&b[start..*pos]).into_owned()
}

fn parse_tdta_dict(b: &[u8], pos: &mut usize, depth: usize) -> Result<TdtaNode, String> {
    if depth > 48 {
        return Err("EngineData dictionary nesting > 48".to_string());
    }
    if *pos + 2 <= b.len() && &b[*pos..*pos + 2] == b"<<" {
        *pos += 2;
    }
    let mut entries = Vec::new();
    while *pos < b.len() {
        skip_tdta_ws(b, pos);
        if *pos >= b.len() {
            break;
        }
        if *pos + 2 <= b.len() && &b[*pos..*pos + 2] == b">>" {
            *pos += 2;
            break;
        }
        if b[*pos] == b'/' {
            let key = parse_tdta_name(b, pos);
            skip_tdta_ws(b, pos);
            if *pos + 2 <= b.len() && &b[*pos..*pos + 2] == b">>" {
                entries.push((key, TdtaNode::String(String::new())));
                *pos += 2;
                break;
            }
            if *pos < b.len() && b[*pos] == b'/' {
                // Key followed immediately by another `/Name` value or empty command
                entries.push((key, TdtaNode::String(String::new())));
                continue;
            }
            let val = parse_tdta_value(b, pos, depth + 1)?;
            entries.push((key, val));
        } else {
            *pos += 1;
        }
    }
    Ok(TdtaNode::Dict(entries))
}

fn parse_tdta_array(b: &[u8], pos: &mut usize, depth: usize) -> Result<TdtaNode, String> {
    if depth > 48 {
        return Err("EngineData array nesting > 48".to_string());
    }
    if *pos < b.len() && b[*pos] == b'[' {
        *pos += 1;
    }
    let mut items = Vec::new();
    while *pos < b.len() {
        skip_tdta_ws(b, pos);
        if *pos >= b.len() {
            break;
        }
        if b[*pos] == b']' {
            *pos += 1;
            break;
        }
        items.push(parse_tdta_value(b, pos, depth + 1)?);
    }
    Ok(TdtaNode::Array(items))
}

/// Parse `(...)` literal string in `EngineData` (handles UTF-16BE `\xFE\xFF` with both PostScript
/// `\(`, `\)`, `\\` escapes AND GIMP's unescaped UTF-16BE boundary rule, plus plain UTF-8/ASCII).
fn parse_tdta_string(b: &[u8], pos: &mut usize) -> Result<TdtaNode, String> {
    if *pos < b.len() && b[*pos] == b'(' {
        *pos += 1;
    }
    let is_utf16 = *pos + 2 <= b.len() && b[*pos] == 0xFE && b[*pos + 1] == 0xFF;
    let mut raw = Vec::new();
    let mut paren_depth = 1_i32;

    while *pos < b.len() {
        let c = b[*pos];
        if c == b'\\' && *pos + 1 < b.len() {
            let next = b[*pos + 1];
            match next {
                b'(' | b')' | b'\\' => {
                    raw.push(next);
                    *pos += 2;
                    continue;
                }
                b'n' if !is_utf16 => {
                    raw.push(b'\n');
                    *pos += 2;
                    continue;
                }
                b'r' if !is_utf16 => {
                    raw.push(b'\r');
                    *pos += 2;
                    continue;
                }
                b't' if !is_utf16 => {
                    raw.push(b'\t');
                    *pos += 2;
                    continue;
                }
                _ => {}
            }
        }

        if c == b')' {
            if is_utf16 {
                // In GIMP `psd-util.c` lines 1454–1461: if UTF-16BE wasn't backslash-escaped, a high byte `0x29`
                // sits at an odd offset in `raw`, whereas the closing `)` sits at an even offset followed by delimiter/EOF!
                let even_len = raw.len() % 2 == 0;
                let next_ok = *pos + 1 >= b.len()
                    || matches!(
                        b[*pos + 1],
                        b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>' | b']' | b'<' | b'['
                    );
                if even_len && next_ok {
                    *pos += 1;
                    break;
                }
            } else {
                paren_depth -= 1;
                if paren_depth <= 0 {
                    *pos += 1;
                    break;
                }
            }
        } else if c == b'(' && !is_utf16 {
            paren_depth += 1;
        }

        raw.push(c);
        *pos += 1;
    }

    let decoded = if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let mut units = Vec::with_capacity((raw.len() - 2) / 2);
        for pair in raw[2..].chunks_exact(2) {
            let u = u16::from_be_bytes([pair[0], pair[1]]);
            if u != 0 {
                units.push(u);
            }
        }
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&raw).into_owned()
    };

    Ok(TdtaNode::String(decoded))
}

fn parse_tdta_value(b: &[u8], pos: &mut usize, depth: usize) -> Result<TdtaNode, String> {
    skip_tdta_ws(b, pos);
    if *pos >= b.len() {
        return Ok(TdtaNode::String(String::new()));
    }
    if *pos + 2 <= b.len() && &b[*pos..*pos + 2] == b"<<" {
        parse_tdta_dict(b, pos, depth)
    } else if b[*pos] == b'[' {
        parse_tdta_array(b, pos, depth)
    } else if b[*pos] == b'(' {
        parse_tdta_string(b, pos)
    } else if b[*pos] == b'/' {
        Ok(TdtaNode::Name(parse_tdta_name(b, pos)))
    } else {
        let start = *pos;
        while *pos < b.len() && !is_tdta_delim(b[*pos]) {
            *pos += 1;
        }
        let tok = std::str::from_utf8(&b[start..*pos]).unwrap_or("").trim();
        match tok {
            "true" => Ok(TdtaNode::Bool(true)),
            "false" => Ok(TdtaNode::Bool(false)),
            _ => {
                if let Ok(n) = tok.parse::<f64>() {
                    Ok(TdtaNode::Number(n))
                } else {
                    Ok(TdtaNode::String(tok.to_string()))
                }
            }
        }
    }
}

/// Serialize a `TdtaNode` back into Photoshop's UTF-16BE PostScript `EngineData` byte stream.
pub fn encode_tdta(node: &TdtaNode) -> Vec<u8> {
    let mut out = Vec::new();
    write_tdta_node(&mut out, node, 0);
    out
}

fn write_tdta_node(out: &mut Vec<u8>, node: &TdtaNode, indent: usize) {
    let pad = "  ".repeat(indent);
    match node {
        TdtaNode::Dict(entries) => {
            out.extend_from_slice(b"<<\n");
            for (k, v) in entries {
                out.extend_from_slice(pad.as_bytes());
                out.extend_from_slice(b"  /");
                out.extend_from_slice(k.as_bytes());
                out.push(b' ');
                write_tdta_node(out, v, indent + 1);
                out.push(b'\n');
            }
            out.extend_from_slice(pad.as_bytes());
            out.extend_from_slice(b">>");
        }
        TdtaNode::Array(items) => {
            out.extend_from_slice(b"[ ");
            for it in items {
                write_tdta_node(out, it, indent + 1);
                out.push(b' ');
            }
            out.push(b']');
        }
        TdtaNode::String(s) => {
            out.push(b'(');
            out.extend_from_slice(&[0xFE, 0xFF]);
            for u in s.encode_utf16() {
                for b in u.to_be_bytes() {
                    if matches!(b, b'(' | b')' | b'\\') {
                        out.push(b'\\');
                    }
                    out.push(b);
                }
            }
            out.push(b')');
        }
        TdtaNode::Number(n) => {
            if (n.fract()).abs() < 1e-9 && n.abs() < 1e15 {
                out.extend_from_slice(format!("{}", *n as i64).as_bytes());
            } else {
                out.extend_from_slice(format!("{n:.5}").as_bytes());
            }
        }
        TdtaNode::Bool(b) => {
            out.extend_from_slice(if *b { b"true" } else { b"false" });
        }
        TdtaNode::Name(n) => {
            out.push(b'/');
            out.extend_from_slice(n.as_bytes());
        }
    }
}

// ============================================================================
// 2. PSD Type Tool Layer (`TySh` / `tySh` + `get_text_layer` in `psd-load.c`)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct PsdTextStyleRun {
    pub char_len: usize,
    pub font_name: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub fill_color: PremulRgba,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsdTextLayerInfo {
    /// 6-element 2D affine matrix `[xx, xy, yx, yy, tx, ty]` (`x' = xx*x + yx*y + tx`, `y' = xy*x + yy*y + ty`).
    pub transform: [f64; 6],
    /// Decoded text string (`\r` normalized to `\n`).
    pub text: String,
    /// `true` unless `AntA == "Anno"` (`psd-load.c` line 4526).
    pub anti_alias: bool,
    /// Paragraph alignment (`0` = Left, `1` = Right, `2` = Center in `ParagraphSheet`).
    pub align: TextAlign,
    /// Unwrapped (`false`) point text vs box (`true`) paragraph text + box `[left, top, right, bottom]`.
    pub box_bounds: Option<[f64; 4]>,
    /// Multi-style runs extracted 1-to-1 with GIMP's `get_font_name_list` + `get_font_info_list` + `get_font_sections_list`.
    pub runs: Vec<PsdTextStyleRun>,
    /// Optional warp style (`"warpNone"`, `"warpArc"`, etc.) & bend percentage.
    pub warp_style: Option<String>,
    pub warp_value: f64,
}

impl Default for PsdTextLayerInfo {
    fn default() -> Self {
        Self {
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            text: String::new(),
            anti_alias: true,
            align: TextAlign::Left,
            box_bounds: None,
            runs: Vec::new(),
            warp_style: None,
            warp_value: 0.0,
        }
    }
}

impl PsdTextLayerInfo {
    pub fn primary_font_size_px(&self) -> f32 {
        let base = self.runs.first().map_or(24.0, |r| r.font_size);
        let sy = self.transform[1].hypot(self.transform[3]) as f32;
        (base * if sy > 1e-4 { sy } else { 1.0 }).max(6.0)
    }
}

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

/// Reconstruct a crisp rasterized `TileSurface` + canvas `(x, y)` from `PsdTextLayerInfo`
/// (honoring multi-style runs, underline/strikethrough, paragraph justification, and full 2x3 `[xx, xy, yx, yy, tx, ty]` affine transform!).
pub fn render_psd_text_layer(info: &PsdTextLayerInfo) -> (TileSurface, i32, i32, usize) {
    if info.text.trim().is_empty() {
        return (
            TileSurface::new(1, 1),
            info.transform[4].round() as i32,
            info.transform[5].round() as i32,
            0,
        );
    }

    let [xx, xy, yx, yy, tx, ty] = info.transform;
    // Extract uniform/vertical scale so we rasterize glyphs natively at target pixel density before applying rotation/shear!
    let sx = xx.hypot(xy).max(1e-4);
    let sy = yx.hypot(yy).max(1e-4);
    let pre_scale = sx.max(sy);

    let max_box_w = info
        .box_bounds
        .map(|[l, _, r, _]| ((r - l) * sx) as f32)
        .filter(|&w| w > 12.0);

    // Split `info.text` across style runs (`create_text_markup` in GIMP `psd-load.c` lines 2283–2403)
    let chars: Vec<char> = info.text.chars().collect();
    let local_surface = if info.runs.len() <= 1 {
        let r = info.runs.first().cloned().unwrap_or(PsdTextStyleRun {
            char_len: chars.len(),
            font_name: String::new(),
            font_size: 24.0,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            fill_color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
        });
        let px_sz = (r.font_size * pre_scale as f32).clamp(6.0, 512.0);
        let weight = if r.bold { 700 } else { 400 };
        let mut out = render_text_block(
            &info.text,
            &r.font_name,
            px_sz,
            weight,
            r.fill_color,
            max_box_w,
            1.25,
            info.align,
        );
        decorate_text_run(&mut out.surface, px_sz, r.underline, r.strikethrough, r.fill_color);
        (out.surface, out.line_count)
    } else {
        // Multi-run horizontal/multiline composition
        let mut cursor_char = 0_usize;
        let mut pieces: Vec<(TileSurface, f32)> = Vec::new();
        for r in &info.runs {
            if cursor_char >= chars.len() {
                break;
            }
            let take = r.char_len.min(chars.len() - cursor_char);
            if take == 0 {
                continue;
            }
            let sub_text: String = chars[cursor_char..cursor_char + take].iter().collect();
            cursor_char += take;
            if sub_text.is_empty() {
                continue;
            }
            let px_sz = (r.font_size * pre_scale as f32).clamp(6.0, 512.0);
            let weight = if r.bold { 700 } else { 400 };
            let mut piece = render_text_block(
                &sub_text,
                &r.font_name,
                px_sz,
                weight,
                r.fill_color,
                None,
                1.25,
                TextAlign::Left,
            );
            decorate_text_run(&mut piece.surface, px_sz, r.underline, r.strikethrough, r.fill_color);
            pieces.push((piece.surface, px_sz));
        }
        if cursor_char < chars.len() {
            let tail: String = chars[cursor_char..].iter().collect();
            let r = info.runs.last().unwrap();
            let px_sz = (r.font_size * pre_scale as f32).clamp(6.0, 512.0);
            let piece = render_text_block(
                &tail,
                &r.font_name,
                px_sz,
                if r.bold { 700 } else { 400 },
                r.fill_color,
                None,
                1.25,
                TextAlign::Left,
            );
            pieces.push((piece.surface, px_sz));
        }
        let max_h = pieces.iter().map(|(s, _)| s.height).max().unwrap_or(1).max(1);
        let total_w: u32 = pieces.iter().map(|(s, _)| s.width + 2).sum::<u32>().max(1);
        let mut row_surf = TileSurface::new(total_w, max_h);
        let mut x_off = 0_i32;
        for (ps, _) in pieces {
            let y_off = (max_h as i32 - ps.height as i32).max(0);
            row_surf.composite_from(&ps, x_off, y_off, BlendMode::Normal, 1.0);
            x_off += ps.width as i32 + 1;
        }
        (row_surf, info.text.lines().count().max(1))
    };

    let (base_surf, lines) = local_surface;
    // In Photoshop `TySh`, `(tx, ty)` for point text is the first-line baseline origin `(0, ascent)`!
    let primary_ascent = f64::from(info.runs.first().map_or(24.0, |r| r.font_size)) * 0.82;
    let origin_y_local = if info.box_bounds.is_some() {
        0.0
    } else {
        -primary_ascent
    };

    // Residual affine matrix from `pre_scale`-rasterized coordinates `(u_px, v_px)` -> canvas `(X, Y)`:
    // `x_local = u_px / pre_scale`, `y_local = origin_y_local + v_px / pre_scale`
    let m00 = xx / pre_scale;
    let m01 = yx / pre_scale;
    let m10 = xy / pre_scale;
    let m11 = yy / pre_scale;
    let m_tx = tx + yx * origin_y_local;
    let m_ty = ty + yy * origin_y_local;

    let is_axis_translation = (m00 - 1.0).abs() < 1e-3
        && m01.abs() < 1e-3
        && m10.abs() < 1e-3
        && (m11 - 1.0).abs() < 1e-3;
    if is_axis_translation {
        return (base_surf, m_tx.round() as i32, m_ty.round() as i32, lines);
    }

    let w = base_surf.width as f64;
    let h = base_surf.height as f64;
    let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
    let dst_quad: [(f32, f32); 4] = corners.map(|(u, v)| {
        let gx = (m00 * u + m01 * v + m_tx) as f32;
        let gy = (m10 * u + m11 * v + m_ty) as f32;
        (gx, gy)
    });

    if let Ok((warped, wx, wy)) = perspective_warp(&base_surf, dst_quad) {
        (warped, wx, wy, lines)
    } else {
        (base_surf, m_tx.round() as i32, m_ty.round() as i32, lines)
    }
}

fn decorate_text_run(
    surf: &mut TileSurface,
    px_size: f32,
    underline: bool,
    strikethrough: bool,
    color: PremulRgba,
) {
    if !underline && !strikethrough {
        return;
    }
    let Some([bx, by, bw, bh]) = surf.content_bbox(0.05) else {
        return;
    };
    let thickness = (px_size * 0.065).round().clamp(1.0, 6.0) as i32;
    if underline {
        let uy = (by + bh - thickness).clamp(0, surf.height as i32 - 1);
        for dy in 0..thickness {
            let y = (uy + dy).min(surf.height as i32 - 1);
            for x in bx..(bx + bw).min(surf.width as i32) {
                surf.blend_pixel(x, y, color, BlendMode::Normal);
            }
        }
    }
    if strikethrough {
        let sy = (by + bh / 2).clamp(0, surf.height as i32 - 1);
        for dy in 0..thickness {
            let y = (sy + dy).min(surf.height as i32 - 1);
            for x in bx..(bx + bw).min(surf.width as i32) {
                surf.blend_pixel(x, y, color, BlendMode::Normal);
            }
        }
    }
}

// ============================================================================
// 3. Smart Objects & Linked Layers (`plLd` / `SoLd` / `SoLE` + `lnkD` / `lnk2` / `lnk3` / `lnkE`)
// ============================================================================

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
        let doc = crate::psd::decode_psd_bytes_with_depth(bytes, hint_path, recursion_depth).ok()?;
        return Some(doc.composite_surface());
    }
    let synthetic = PathBuf::from(format!("embedded_smart_object.{ext}"));
    crate::shapes::load_image_bytes_sized(bytes, &synthetic, None, None).ok()
}

// ============================================================================
// 4. Document-Level GIMP Image Resource Data Structures & Parsers (`psd-image-res-load.c`)
// ============================================================================

/// Image Resource `1005` (`PSD_RESN_INFO`, 16 bytes, `load_resource_1005`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdResolutionInfo {
    /// Horizontal resolution in pixels/inch (`Fixed16_16` `hRes / 65536.0`).
    pub h_res_ppi: f32,
    /// `1` = pixels/inch, `2` = pixels/cm.
    pub h_res_unit: u16,
    /// `1` = inches, `2` = cm, `3` = pt, `4` = picas, `5` = columns.
    pub width_unit: u16,
    /// Vertical resolution in pixels/inch (`Fixed16_16` `vRes / 65536.0`).
    pub v_res_ppi: f32,
    pub v_res_unit: u16,
    pub height_unit: u16,
}

impl Default for PsdResolutionInfo {
    fn default() -> Self {
        Self {
            h_res_ppi: 72.0,
            h_res_unit: 1,
            width_unit: 1,
            v_res_ppi: 72.0,
            v_res_unit: 1,
            height_unit: 1,
        }
    }
}

/// Image Resource `1007` (`DisplayInfo`, 14-byte records) & `1077` (`DisplayInfoNew`, 4-byte ver + 13-byte records).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdAlphaDisplayInfo {
    pub color: PremulRgba,
    pub opacity: u8,
    /// `0` = selected areas, `1` = masked areas, `2` = spot color channel (`PSDChannelKind`).
    pub kind: u8,
    pub color_space: i16,
}

/// Image Resource `1032` (`PSD_GRID_GUIDE`, `load_resource_1032`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdGuide {
    /// Guide coordinate in canvas pixels (`fLocation / 32.0` in PSD `1032`).
    pub position_px: f32,
    /// `true` = Vertical guide (`fDirection == 0`), `false` = Horizontal guide (`fDirection == 1`).
    pub vertical: bool,
}

/// Image Resource `1025` (`Working Path`) & `2000..=2998` (`Saved Paths`, `load_resource_2000`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdDocumentPath {
    pub resource_id: u16,
    pub name: String,
    pub is_working_path: bool,
    pub is_clipping_path: bool,
    pub subpaths: Vec<PsdBezierSubpath>,
}

/// Image Resource `2999` (`PSD_CLIPPING_PATH`, `load_resource_2999`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdClippingPathInfo {
    pub path_name: String,
    pub flatness: f32,
}

/// Image Resource `1065` (`PSD_LAYER_COMPS`, `load_resource_1065`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdLayerComp {
    pub name: String,
    pub comp_id: i32,
    pub captured_info: i32,
    pub comment: String,
}

/// Per-layer non-destructive PSD metadata (`lyid`, `lclr`, `clbl`, `infx`, `knko`, `lspf`, `fxrp`, `TySh`, `SoLd`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdLayerMeta {
    /// `lyid`: Unique layer tattoo ID (`load_resource_lyid`).
    pub layer_id: Option<u32>,
    /// `lclr`: Sheet color tag (`0` = None, `1` = Red, `2` = Orange, `3` = Yellow, `4` = Green, `5` = Blue, `6` = Violet, `7` = Gray).
    pub color_tag: u16,
    /// `clbl`: Blend Clipped Elements as Group (`true` default; when `false`, clipped children blend independently onto backdrop!).
    pub blend_clipped_as_group: bool,
    /// `infx`: Blend Interior Effects as Group (`false` default).
    pub blend_interior_effects: bool,
    /// `knko`: Knockout (`0` = None, `1` = Shallow, `2` = Deep).
    pub knockout: u8,
    /// `lspf`: Protection flags (`bit 0` = transparency, `bit 1` = composite/pixels, `bit 2` = position).
    pub protection_flags: u32,
    /// `fxrp`: Transform reference point `(x, y)` in canvas coordinates.
    pub reference_point: Option<(f64, f64)>,
    /// `TySh` / `tySh`: Editable Type Tool metadata + `EngineData` style runs + affine matrix.
    pub text_info: Option<PsdTextLayerInfo>,
    /// `plLd` / `SoLd` / `SoLE`: Smart Object / Placed Layer link ID + 4-corner perspective quad.
    pub smart_object: Option<PsdSmartObjectInfo>,
}

impl Default for PsdLayerMeta {
    fn default() -> Self {
        Self {
            layer_id: None,
            color_tag: 0,
            blend_clipped_as_group: true,
            blend_interior_effects: false,
            knockout: 0,
            protection_flags: 0,
            reference_point: None,
            text_info: None,
            smart_object: None,
        }
    }
}

/// Parse Image Resource `1005` (`ResolutionInfo`, 16 bytes, `load_resource_1005`).
pub fn parse_res_1005(slice: &[u8]) -> Option<PsdResolutionInfo> {
    if slice.len() < 16 {
        return None;
    }
    let h_fixed = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let h_res_unit = u16::from_be_bytes([slice[4], slice[5]]);
    let width_unit = u16::from_be_bytes([slice[6], slice[7]]);
    let v_fixed = i32::from_be_bytes([slice[8], slice[9], slice[10], slice[11]]);
    let v_res_unit = u16::from_be_bytes([slice[12], slice[13]]);
    let height_unit = u16::from_be_bytes([slice[14], slice[15]]);

    let h_ppi = (h_fixed as f32 / 65536.0).max(1.0);
    let v_ppi = (v_fixed as f32 / 65536.0).max(1.0);
    Some(PsdResolutionInfo {
        h_res_ppi: h_ppi,
        h_res_unit,
        width_unit,
        v_res_ppi: v_ppi,
        v_res_unit,
        height_unit,
    })
}

/// Parse Image Resource `1007` (`DisplayInfo`, `N * 14` bytes) or `1077` (`DisplayInfoNew`, `4 + N * 13` bytes),
/// matching GIMP `load_resource_1007` & `load_resource_1077` (`psd-image-res-load.c` lines 675–803 & 1665–1790).
pub fn parse_res_display_info(slice: &[u8], is_1077: bool) -> Vec<PsdAlphaDisplayInfo> {
    let mut out = Vec::new();
    let (mut pos, stride) = if is_1077 {
        if slice.len() < 4 {
            return out;
        }
        (4_usize, 13_usize)
    } else {
        (0_usize, 14_usize)
    };

    while pos + stride <= slice.len() {
        let cspace = i16::from_be_bytes([slice[pos], slice[pos + 1]]);
        let c0 = u16::from_be_bytes([slice[pos + 2], slice[pos + 3]]);
        let c1 = u16::from_be_bytes([slice[pos + 4], slice[pos + 5]]);
        let c2 = u16::from_be_bytes([slice[pos + 6], slice[pos + 7]]);
        let c3 = u16::from_be_bytes([slice[pos + 8], slice[pos + 9]]);
        let opacity = i16::from_be_bytes([slice[pos + 10], slice[pos + 11]]).clamp(0, 100) as u8;
        let kind = slice[pos + 12];
        pos += stride;

        let color = convert_psd_display_color(cspace, [c0, c1, c2, c3]);
        out.push(PsdAlphaDisplayInfo {
            color,
            opacity,
            kind,
            color_space: cspace,
        });
    }
    out
}

fn convert_psd_display_color(cspace: i16, c: [u16; 4]) -> PremulRgba {
    match cspace {
        0 => {
            // RGB (`0..65535`)
            PremulRgba::from_perceptual_srgba(
                f32::from(c[0]) / 65535.0,
                f32::from(c[1]) / 65535.0,
                f32::from(c[2]) / 65535.0,
                1.0,
            )
        }
        1 => {
            // HSB (`0..65535` -> H `0..360`, S `0..1`, V `0..1`)
            let h = (f32::from(c[0]) / 65535.0) * 6.0;
            let s = f32::from(c[1]) / 65535.0;
            let v = f32::from(c[2]) / 65535.0;
            let i = h.floor() as i32;
            let f = h - h.floor();
            let p = v * (1.0 - s);
            let q = v * (1.0 - s * f);
            let t = v * (1.0 - s * (1.0 - f));
            let (r, g, b) = match i.rem_euclid(6) {
                0 => (v, t, p),
                1 => (q, v, p),
                2 => (p, v, t),
                3 => (p, q, v),
                4 => (t, p, v),
                _ => (v, p, q),
            };
            PremulRgba::from_perceptual_srgba(r, g, b, 1.0)
        }
        2 => {
            // CMYK (`0` = 100% ink, `65535` = 0% ink in PSD DisplayInfo!)
            let cw = f32::from(c[0]) / 65535.0;
            let mw = f32::from(c[1]) / 65535.0;
            let yw = f32::from(c[2]) / 65535.0;
            let kw = f32::from(c[3]) / 65535.0;
            PremulRgba::from_perceptual_srgba(cw * kw, mw * kw, yw * kw, 1.0)
        }
        7 => {
            // Lab (`L`: `0..10000` -> `0..100`, `a`/`b`: `-12800..12700` -> `-128..127`)
            let l_star = (c[0] as i16 as f32 / 100.0).clamp(0.0, 100.0);
            let a_star = (c[1] as i16 as f32 / 100.0).clamp(-128.0, 127.0);
            let b_star = (c[2] as i16 as f32 / 100.0).clamp(-128.0, 127.0);
            let [rl, gl, bl] = cielab_to_linear_rgb([l_star, a_star, b_star]);
            PremulRgba::from_straight_linear(rl.clamp(0.0, 1.0), gl.clamp(0.0, 1.0), bl.clamp(0.0, 1.0), 1.0)
        }
        8 => {
            // Grayscale (`0..10000`, `0` = white, `10000` = 100% black ink in PSD!)
            let g = (1.0 - (f32::from(c[0]) / 10000.0)).clamp(0.0, 1.0);
            PremulRgba::from_perceptual_srgba(g, g, g, 1.0)
        }
        _ => Srgb8([255, 0, 0, 255]).to_premul_linear(),
    }
}

/// Parse Image Resource `1032` (`Grid & Guides`, `load_resource_1032` in `psd-image-res-load.c` lines 948–1010).
pub fn parse_res_1032_guides(slice: &[u8]) -> Vec<PsdGuide> {
    if slice.len() < 16 {
        return Vec::new();
    }
    let _version = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let count = u32::from_be_bytes([slice[12], slice[13], slice[14], slice[15]]) as usize;
    let mut guides = Vec::with_capacity(count.min(4096));
    let mut pos = 16_usize;
    for _ in 0..count {
        if pos + 5 > slice.len() {
            break;
        }
        let loc_fixed = i32::from_be_bytes([slice[pos], slice[pos + 1], slice[pos + 2], slice[pos + 3]]);
        let dir = slice[pos + 4];
        pos += 5;
        let position_px = (loc_fixed as f32) / 32.0;
        if position_px.is_finite() && position_px.abs() <= 300_000.0 {
            guides.push(PsdGuide {
                position_px,
                vertical: dir == 0, // `PSD_VERTICAL == 0`
            });
        }
    }
    guides
}

/// Parse Image Resource `1033` (BGR-swapped JPEG thumbnail!) or `1036` (RGB JPEG thumbnail),
/// matching GIMP `load_resource_1033` (`psd-image-res-load.c` lines 1013–1207).
pub fn parse_res_thumbnail(slice: &[u8], is_bgr_1033: bool) -> Option<TileSurface> {
    if slice.len() <= 28 {
        return None;
    }
    let format = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let width = i32::from_be_bytes([slice[4], slice[5], slice[6], slice[7]]);
    let height = i32::from_be_bytes([slice[8], slice[9], slice[10], slice[11]]);
    if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
        return None;
    }

    if format == 1 {
        // `kJpegRGB = 1`: JPEG bitstream starts at byte 28
        let jpeg_data = &slice[28..];
        let mut surf = crate::shapes::decode_jpeg_bytes(jpeg_data, Path::new("psd_thumbnail.jpg")).ok()?;
        if is_bgr_1033 {
            // GIMP `psd-image-res-load.c` line 1147: Resource `1033` stores BGR channel order inside JPEG!
            for y in 0..surf.height as i32 {
                for x in 0..surf.width as i32 {
                    let [r, g, b, a] = surf.get(x, y).to_straight_linear();
                    surf.set(x, y, PremulRgba::from_straight_linear(b, g, r, a));
                }
            }
        }
        Some(surf)
    } else if format == 0 {
        // `kRawRGB = 0`: uncompressed 24-bit RGB rows (`widthbytes` stride)
        let widthbytes = i32::from_be_bytes([slice[12], slice[13], slice[14], slice[15]]).max(width * 3) as usize;
        let raw = &slice[28..];
        let w = width as usize;
        let h = height as usize;
        if raw.len() < widthbytes * h {
            return None;
        }
        let mut surf = TileSurface::new(width as u32, height as u32);
        for y in 0..h {
            let row = &raw[y * widthbytes..];
            for x in 0..w {
                let o = x * 3;
                if o + 2 < row.len() {
                    let (r, g, b) = if is_bgr_1033 {
                        (row[o + 2], row[o + 1], row[o])
                    } else {
                        (row[o], row[o + 1], row[o + 2])
                    };
                    surf.set(x as i32, y as i32, Srgb8([r, g, b, 255]).to_premul_linear());
                }
            }
        }
        Some(surf)
    } else {
        None
    }
}

/// Parse Image Resource `1025` (`Working Path`) or `2000..=2998` (`Saved Paths`, `load_resource_2000`).
/// Unlike layer `vmsk`, document path resources have NO 8-byte header — they start directly with 26-byte path records!
pub fn parse_res_document_path(res_id: u16, res_name: &str, slice: &[u8]) -> Option<PsdDocumentPath> {
    if slice.len() < 26 {
        return None;
    }
    let (subpaths, _) = parse_raw_path_records_endian(slice, false).ok()?;
    let is_working_path = res_id == 1025;
    let name = if is_working_path {
        "Working Path".to_string()
    } else if !res_name.is_empty() {
        res_name.to_string()
    } else {
        format!("Path {}", res_id.saturating_sub(1999))
    };
    Some(PsdDocumentPath {
        resource_id: res_id,
        name,
        is_working_path,
        is_clipping_path: false,
        subpaths,
    })
}

/// Parse Image Resource `2999` (`Clipping Path Name`, `load_resource_2999` lines 1891–1949).
pub fn parse_res_2999_clipping_path(slice: &[u8]) -> Option<PsdClippingPathInfo> {
    if slice.is_empty() {
        return None;
    }
    let nlen = slice[0] as usize;
    if 1 + nlen > slice.len() {
        return None;
    }
    let path_name = String::from_utf8_lossy(&slice[1..1 + nlen]).into_owned();
    let mut pos = 1 + nlen;
    if pos % 2 != 0 && pos < slice.len() {
        pos += 1;
    }
    let mut flatness = 0.2_f32;
    if pos + 4 <= slice.len() {
        let flat_int = i16::from_be_bytes([slice[pos], slice[pos + 1]]);
        let flat_frac = u16::from_be_bytes([slice[pos + 2], slice[pos + 3]]);
        flatness = (f32::from(flat_int) + (f32::from(flat_frac) - 0.5) / 65536.0).clamp(0.2, 100.0);
    }
    Some(PsdClippingPathInfo {
        path_name,
        flatness,
    })
}

/// Parse Image Resource `1065` (`Layer Comps`, `load_resource_1065`).
pub fn parse_res_1065_layer_comps(slice: &[u8]) -> Vec<PsdLayerComp> {
    if slice.len() < 8 {
        return Vec::new();
    }
    let _desc_ver = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let Ok((desc, _)) = decode_action_descriptor_endian(&slice[4..], false) else {
        return Vec::new();
    };
    let mut comps = Vec::new();
    if let Some(list) = desc.get_list("list") {
        for item in list {
            if let DescValue::Objc(c) = item {
                let name = match c.get("Nm  ") {
                    Some(DescValue::Text(s)) => s.clone(),
                    _ => String::new(),
                };
                let comp_id = c.get_f64("compID", 0.0) as i32;
                let captured_info = c.get_f64("capturedInfo", 0.0) as i32;
                let comment = match c.get("comment") {
                    Some(DescValue::Text(s)) => s.clone(),
                    _ => String::new(),
                };
                comps.push(PsdLayerComp {
                    name,
                    comp_id,
                    captured_info,
                    comment,
                });
            }
        }
    }
    comps
}
