//! 1:1 port of GIMP `plug-ins/file-psd/psd-util.h` & `psd-util.c`:
//! Bounds-checked `PsdCursor` (Big-Endian `8BIM`/`8B64` & Little-Endian `MIB8`), PSB 64-bit resource key table,
//! blend-mode key mapping, PackBits RLE codec, and `EngineData` (`tdta` `parse_tdta`) parser/serializer.

use crate::app::operations::layer_modes::BlendMode;
pub(crate) use super::psd_descriptor::DescCursor;
pub use super::psd_descriptor::{
    decode_action_descriptor, decode_action_descriptor_endian, encode_action_descriptor,
    ActionDescriptor, DescRefItem, DescValue,
};

pub(crate) struct PsdCursor<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> PsdCursor<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    pub(crate) fn seek(&mut self, target: usize) -> Result<(), String> {
        if target > self.buf.len() {
            return Err(format!(
                "PSD unexpected EOF seeking to {target} (len {})",
                self.buf.len()
            ));
        }
        self.pos = target;
        Ok(())
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<(), String> {
        let next = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "PSD offset overflow".to_string())?;
        self.seek(next)
    }

    pub(crate) fn read_slice(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "PSD slice overflow".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "PSD unexpected EOF reading {n} bytes at offset {} (total {})",
                self.pos,
                self.buf.len()
            ));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    pub(crate) fn read_fourcc(&mut self) -> Result<[u8; 4], String> {
        let s = self.read_slice(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }

    pub(crate) fn read_fourcc_end(&mut self, ibm_pc: bool) -> Result<[u8; 4], String> {
        let s = self.read_slice(4)?;
        Ok(read_fourcc_end(s, ibm_pc))
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_slice(1)?[0])
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    pub(crate) fn read_u16_end(&mut self, ibm_pc: bool) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(read_u16_end(s, ibm_pc))
    }

    pub(crate) fn read_i16_end(&mut self, ibm_pc: bool) -> Result<i16, String> {
        let s = self.read_slice(2)?;
        Ok(read_i16_end(s, ibm_pc))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_u32_end(&mut self, ibm_pc: bool) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(read_u32_end(s, ibm_pc))
    }

    pub(crate) fn read_i32_end(&mut self, ibm_pc: bool) -> Result<i32, String> {
        let s = self.read_slice(4)?;
        Ok(read_i32_end(s, ibm_pc))
    }

    pub(crate) fn read_u64_end(&mut self, ibm_pc: bool) -> Result<u64, String> {
        let s = self.read_slice(8)?;
        Ok(read_u64_end(s, ibm_pc))
    }

    /// `psd_read_len`: 4-byte `u32` in PSD (`version == 1`), 8-byte `u64` in PSB (`version == 2`).
    pub(crate) fn read_psd_len_end(&mut self, version: u16, ibm_pc: bool) -> Result<usize, String> {
        if version == 2 {
            let v = self.read_u64_end(ibm_pc)?;
            usize::try_from(v).map_err(|_| format!("PSB 64-bit block size {v} overflows usize"))
        } else {
            Ok(self.read_u32_end(ibm_pc)? as usize)
        }
    }
}

/// Exact PSB 8-byte resource length table from GIMP `psd-layer-res-load.c` lines 294–310 & Adobe / `psd-tools` `_BIG_KEYS`!
pub(crate) fn is_psb_8byte_resource_key(version: u16, sig: &[u8; 4], key: &[u8; 4]) -> bool {
    if sig == b"8B64" {
        return true;
    }
    if version < 2 {
        return false;
    }
    matches!(
        key,
        b"LMsk"
            | b"Lr16"
            | b"Lr32"
            | b"Layr"
            | b"Mt16"
            | b"Mt32"
            | b"Mtrn"
            | b"Alph"
            | b"FMsk"
            | b"lnk2"
            | b"lnk3"
            | b"lnkE"
            | b"FEid"
            | b"FXid"
            | b"FVid"
            | b"PxSD"
            | b"pths"
            | b"extd"
            | b"exte"
            | b"cinf"
            | b"artd"
    )
}

/// Map PSD 4-char blend mode key to `(BlendMode, is_pass_through)` (`psd-util.c` `psd_to_gimp_blend_mode`).
pub fn parse_psd_blend_key(key: &[u8; 4]) -> (BlendMode, bool) {
    match key {
        b"pass" => (BlendMode::Normal, true),
        b"norm" | b"diss" => (BlendMode::Normal, false),
        b"mul " => (BlendMode::Multiply, false),
        b"scrn" => (BlendMode::Screen, false),
        b"over" => (BlendMode::Overlay, false),
        b"sLit" => (BlendMode::SoftLight, false),
        b"hLit" => (BlendMode::HardLight, false),
        b"div " => (BlendMode::Dodge, false),
        b"idiv" => (BlendMode::Burn, false),
        b"fdiv" => (BlendMode::Divide, false),
        b"lddg" => (BlendMode::Addition, false),
        b"fsub" => (BlendMode::Subtract, false),
        b"diff" => (BlendMode::Difference, false),
        b"smud" => (BlendMode::Exclusion, false),
        b"vLit" => (BlendMode::VividLight, false),
        b"pLit" => (BlendMode::PinLight, false),
        b"lLit" => (BlendMode::LinearLight, false),
        b"lbrn" => (BlendMode::LinearBurn, false),
        b"hMix" => (BlendMode::HardMix, false),
        b"dark" | b"dkCl" => (BlendMode::Darken, false),
        b"lite" | b"lgCl" => (BlendMode::Lighten, false),
        b"hue " => (BlendMode::LchHue, false),
        b"sat " => (BlendMode::LchChroma, false),
        b"colr" => (BlendMode::LchColor, false),
        b"lum " => (BlendMode::LchLightness, false),
        _ => (BlendMode::Normal, false),
    }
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

pub(crate) fn read_unicode_str_at(buf: &[u8], pos: &mut usize, ibm_pc: bool) -> Result<String, String> {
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
    Int(i64),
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
            TdtaNode::Int(i) => Some(*i as f64),
            TdtaNode::Number(v) => Some(*v),
            TdtaNode::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            TdtaNode::Bool(b) => Some(*b),
            TdtaNode::Int(i) => Some(*i != 0),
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
                if !tok.contains('.') && !tok.contains('e') && !tok.contains('E') {
                    if let Ok(i) = tok.parse::<i64>() {
                        return Ok(TdtaNode::Int(i));
                    }
                }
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
    out.extend_from_slice(b"\n\n");
    write_tdta_node(&mut out, node, 0);
    out
}

fn format_tdta_float(n: f64) -> String {
    if !n.is_finite() {
        return "0.0".to_string();
    }
    let clean = if n.abs() < 1e-12 { 0.0 } else { n };
    if (clean.fract()).abs() < 1e-9 && clean.abs() < 1e15 {
        return format!("{:.1}", clean);
    }
    let s = format!("{clean:.5}");
    let trimmed = s.trim_end_matches('0');
    if trimmed.ends_with('.') {
        format!("{trimmed}0")
    } else {
        trimmed.to_string()
    }
}

fn write_tdta_node(out: &mut Vec<u8>, node: &TdtaNode, indent: usize) {
    let pad = "\t".repeat(indent);
    match node {
        TdtaNode::Dict(entries) => {
            out.extend_from_slice(b"<<\n");
            for (k, v) in entries {
                out.extend_from_slice(pad.as_bytes());
                out.extend_from_slice(b"\t/");
                out.extend_from_slice(k.as_bytes());
                if matches!(v, TdtaNode::Dict(_)) {
                    out.push(b'\n');
                    out.extend_from_slice(pad.as_bytes());
                    out.push(b'\t');
                    write_tdta_node(out, v, indent + 1);
                } else {
                    out.push(b' ');
                    write_tdta_node(out, v, indent + 1);
                }
                out.push(b'\n');
            }
            out.extend_from_slice(pad.as_bytes());
            out.extend_from_slice(b">>");
        }
        TdtaNode::Array(items) => {
            let has_dict = items.iter().any(|it| matches!(it, TdtaNode::Dict(_)));
            if has_dict {
                out.extend_from_slice(b"[\n");
                for it in items {
                    out.extend_from_slice(pad.as_bytes());
                    out.push(b'\t');
                    write_tdta_node(out, it, indent + 1);
                    out.push(b'\n');
                }
                out.extend_from_slice(pad.as_bytes());
                out.push(b']');
            } else {
                out.extend_from_slice(b"[ ");
                for it in items {
                    write_tdta_node(out, it, indent + 1);
                    out.push(b' ');
                }
                out.push(b']');
            }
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
        TdtaNode::Int(i) => {
            out.extend_from_slice(format!("{i}").as_bytes());
        }
        TdtaNode::Number(n) => {
            out.extend_from_slice(format_tdta_float(*n).as_bytes());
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

