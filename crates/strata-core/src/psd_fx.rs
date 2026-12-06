//! Complete Adobe Photoshop `.psd` / `.psb` Layer Styles (`lrFX` legacy + `lfx2`/`lfxs` Action Descriptor + CC `*Multi`),
//! Fill Layers (`SoCo` Solid Color & `GdFl` Gradient Fill), `iOpa` Fill Opacity, and Non-Destructive Style Compositor.
//!
//! Clean-room Rust implementation modeled on GNOME GIMP's `plug-ins/file-psd/` (`psd-layer-res-load.c`,
//! `psd-util.c`, `psd-image-res-load.c`, `psd-load.c`) and extended to render the complete Photoshop
//! Layer Style stack (Drop Shadow, Inner Shadow, Outer Glow, Inner Glow, Bevel & Emboss, Satin,
//! Color Overlay, Gradient Overlay, and Outside/Inside/Center Stroke with Solid or Gradient fills).

use crate::color::{cielab_to_linear_rgb, BlendMode, PremulRgba, Srgb8};
use crate::tile::TileSurface;

// ============================================================================
// 1. Binary Action Descriptor AST, Parser & Serializer (`psd-util.c`)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct ActionDescriptor {
    pub name: String,
    pub class_id: String,
    pub items: Vec<(String, DescValue)>,
}

impl ActionDescriptor {
    pub fn new(class_id: &str) -> Self {
        Self {
            name: String::new(),
            class_id: class_id.to_string(),
            items: Vec::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&DescValue> {
        self.items
            .iter()
            .find(|(k, _)| k == key || k.trim_end() == key.trim_end())
            .map(|(_, v)| v)
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        match self.get(key) {
            Some(DescValue::Bool(b)) => *b,
            Some(DescValue::Long(n)) => *n != 0,
            _ => default,
        }
    }

    pub fn get_f64(&self, key: &str, default: f64) -> f64 {
        match self.get(key) {
            Some(DescValue::Doub(v)) => *v,
            Some(DescValue::UntF { val, .. }) => *val,
            Some(DescValue::Long(v)) => f64::from(*v),
            Some(DescValue::Comp(v)) => *v as f64,
            _ => default,
        }
    }

    pub fn get_enum_val(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(DescValue::Enum { value, .. }) => Some(value.as_str()),
            Some(DescValue::Text(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn get_objc(&self, key: &str) -> Option<&ActionDescriptor> {
        match self.get(key) {
            Some(DescValue::Objc(d)) | Some(DescValue::ObAr { desc: d, .. }) => Some(d),
            _ => None,
        }
    }

    pub fn get_list(&self, key: &str) -> Option<&[DescValue]> {
        match self.get(key) {
            Some(DescValue::VlLs(items)) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn push(&mut self, key: &str, val: DescValue) {
        self.items.push((key.to_string(), val));
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DescRefItem {
    Property { name: String, class_id: String, key_id: String },
    Class { name: String, class_id: String },
    EnumRef { name: String, class_id: String, type_id: String, value: String },
    Offset { name: String, class_id: String, offset: i32 },
    Identifier(u32),
    Index(u32),
    Name(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DescValue {
    Objc(ActionDescriptor),
    GlobalObjc(ActionDescriptor),
    ObAr { version: u32, desc: ActionDescriptor },
    VlLs(Vec<DescValue>),
    Doub(f64),
    UntF { unit: [u8; 4], val: f64 },
    UnFl { unit: [u8; 4], vals: Vec<f64> },
    Text(String),
    Enum { type_id: String, value: String },
    Long(i32),
    Comp(i64),
    Bool(bool),
    Class { name: String, class_id: String },
    RawData(Vec<u8>),
    Ref(Vec<DescRefItem>),
}

struct DescCursor<'a> {
    buf: &'a [u8],
    pos: usize,
    ibm_pc: bool,
}

impl<'a> DescCursor<'a> {
    fn new(buf: &'a [u8], ibm_pc: bool) -> Self {
        Self { buf, pos: 0, ibm_pc }
    }

    fn read_slice(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "ActionDescriptor offset overflow".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "ActionDescriptor unexpected EOF reading {n} bytes at {} (len {})",
                self.pos,
                self.buf.len()
            ));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(if self.ibm_pc {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(if self.ibm_pc {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let s = self.read_slice(4)?;
        Ok(if self.ibm_pc {
            i32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            i32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    }

    fn read_i64(&mut self) -> Result<i64, String> {
        let s = self.read_slice(8)?;
        Ok(if self.ibm_pc {
            i64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        } else {
            i64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        })
    }

    fn read_f64(&mut self) -> Result<f64, String> {
        let s = self.read_slice(8)?;
        Ok(if self.ibm_pc {
            f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        } else {
            f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        })
    }

    fn read_fourcc(&mut self) -> Result<[u8; 4], String> {
        let s = self.read_slice(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }

    /// UTF-16BE string (`u32` code-unit count + `count * 2` bytes; handles both `count == 0` and trailing `\0`).
    fn read_unicode_string(&mut self) -> Result<String, String> {
        let count = self.read_u32()? as usize;
        if count == 0 {
            return Ok(String::new());
        }
        if count > 1_000_000 {
            return Err(format!("Unreasonable ActionDescriptor unicode length {count}"));
        }
        let mut units = Vec::with_capacity(count);
        for _ in 0..count {
            let u = self.read_u16()?;
            if u != 0 {
                units.push(u);
            }
        }
        Ok(String::from_utf16_lossy(&units))
    }

    /// `load_key` in GIMP `psd-util.c` (lines 1266–1300): `len` is BE `u32` (with LE fallback when `ibm_pc && be > 65536`).
    fn read_key(&mut self) -> Result<String, String> {
        let s = self.read_slice(4)?;
        let be = u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize;
        let raw_len = if self.ibm_pc && be > 65_536 {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize
        } else {
            be
        };
        let actual_len = if raw_len == 0 { 4 } else { raw_len };
        if actual_len > 65_536 {
            return Err(format!("Unreasonable ActionDescriptor key length {actual_len}"));
        }
        let bytes = self.read_slice(actual_len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_descriptor(&mut self, depth: usize) -> Result<ActionDescriptor, String> {
        if depth > 32 {
            return Err("ActionDescriptor nesting depth > 32".to_string());
        }
        let name = self.read_unicode_string()?;
        let class_id = self.read_key()?;
        let count = self.read_u32()? as usize;
        if count > 65_536 {
            return Err(format!("Unreasonable ActionDescriptor item count {count}"));
        }
        let mut items = Vec::with_capacity(count.min(64));
        for _ in 0..count {
            let key = self.read_key()?;
            let vtype = self.read_fourcc()?;
            let val = self.read_value(&vtype, depth + 1)?;
            items.push((key, val));
        }
        Ok(ActionDescriptor { name, class_id, items })
    }

    fn read_reference(&mut self) -> Result<Vec<DescRefItem>, String> {
        let count = self.read_u32()? as usize;
        if count > 4096 {
            return Err("ActionReference count > 4096".to_string());
        }
        let mut out = Vec::with_capacity(count.min(16));
        for _ in 0..count {
            let rtype = self.read_fourcc()?;
            let item = match &rtype {
                b"prop" => DescRefItem::Property {
                    name: self.read_unicode_string()?,
                    class_id: self.read_key()?,
                    key_id: self.read_key()?,
                },
                b"Clss" => DescRefItem::Class {
                    name: self.read_unicode_string()?,
                    class_id: self.read_key()?,
                },
                b"Enmr" => DescRefItem::EnumRef {
                    name: self.read_unicode_string()?,
                    class_id: self.read_key()?,
                    type_id: self.read_key()?,
                    value: self.read_key()?,
                },
                b"rele" => DescRefItem::Offset {
                    name: self.read_unicode_string()?,
                    class_id: self.read_key()?,
                    offset: self.read_i32()?,
                },
                b"Idnt" => DescRefItem::Identifier(self.read_u32()?),
                b"indx" => DescRefItem::Index(self.read_u32()?),
                b"name" => DescRefItem::Name(self.read_unicode_string()?),
                other => {
                    return Err(format!(
                        "Unsupported ActionReference item '{}'",
                        String::from_utf8_lossy(other)
                    ))
                }
            };
            out.push(item);
        }
        Ok(out)
    }

    fn read_value(&mut self, vtype: &[u8; 4], depth: usize) -> Result<DescValue, String> {
        match vtype {
            b"Objc" => Ok(DescValue::Objc(self.read_descriptor(depth)?)),
            b"GlbO" => Ok(DescValue::GlobalObjc(self.read_descriptor(depth)?)),
            b"ObAr" => {
                let version = self.read_u32()?;
                let desc = self.read_descriptor(depth)?;
                Ok(DescValue::ObAr { version, desc })
            }
            b"VlLs" => {
                let count = self.read_u32()? as usize;
                if count > 65_536 {
                    return Err(format!("ActionDescriptor VlLs count {count} too large"));
                }
                let mut list = Vec::with_capacity(count.min(64));
                for _ in 0..count {
                    let item_type = self.read_fourcc()?;
                    list.push(self.read_value(&item_type, depth + 1)?);
                }
                Ok(DescValue::VlLs(list))
            }
            b"doub" => Ok(DescValue::Doub(self.read_f64()?)),
            b"UntF" => {
                let unit = self.read_fourcc()?;
                let val = self.read_f64()?;
                Ok(DescValue::UntF { unit, val })
            }
            b"UnFl" => {
                let unit = self.read_fourcc()?;
                let count = self.read_u32()? as usize;
                if count > 1_000_000 {
                    return Err(format!("UnFl count {count} too large"));
                }
                let mut vals = Vec::with_capacity(count.min(256));
                for _ in 0..count {
                    vals.push(self.read_f64()?);
                }
                Ok(DescValue::UnFl { unit, vals })
            }
            b"TEXT" => Ok(DescValue::Text(self.read_unicode_string()?)),
            b"enum" => {
                let type_id = self.read_key()?;
                let value = self.read_key()?;
                Ok(DescValue::Enum { type_id, value })
            }
            b"long" => Ok(DescValue::Long(self.read_i32()?)),
            b"comp" => Ok(DescValue::Comp(self.read_i64()?)),
            b"bool" => Ok(DescValue::Bool(self.read_u8()? != 0)),
            b"type" | b"GlbC" => {
                let name = self.read_unicode_string()?;
                let class_id = self.read_key()?;
                Ok(DescValue::Class { name, class_id })
            }
            b"alis" | b"tdta" | b"Pth " => {
                let len = self.read_u32()? as usize;
                let data = self.read_slice(len)?.to_vec();
                Ok(DescValue::RawData(data))
            }
            b"obj " => Ok(DescValue::Ref(self.read_reference()?)),
            other => Err(format!(
                "Unsupported ActionDescriptor type '{}'",
                String::from_utf8_lossy(other)
            )),
        }
    }
}

/// Decode a binary Photoshop `ActionDescriptor` from `buf`, returning `(descriptor, bytes_consumed)`.
pub fn decode_action_descriptor(buf: &[u8]) -> Result<(ActionDescriptor, usize), String> {
    decode_action_descriptor_endian(buf, false)
}

/// Endian-aware `ActionDescriptor` decoder (`ibm_pc = false` for `8BIM`, `true` for `MIB8` IBM PC format).
pub fn decode_action_descriptor_endian(
    buf: &[u8],
    ibm_pc: bool,
) -> Result<(ActionDescriptor, usize), String> {
    let mut cur = DescCursor::new(buf, ibm_pc);
    let desc = cur.read_descriptor(0)?;
    Ok((desc, cur.pos))
}

fn write_unicode_string(out: &mut Vec<u8>, s: &str) {
    // Include trailing null `0x0000` so `count >= 1`, compatible with both Adobe Photoshop AND GIMP's `fread_unicode_string`!
    let utf16: Vec<u16> = s.encode_utf16().collect();
    let total_units = utf16.len() + 1;
    out.extend_from_slice(&(total_units as u32).to_be_bytes());
    for u in utf16 {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out.extend_from_slice(&0_u16.to_be_bytes());
}

fn write_key(out: &mut Vec<u8>, key: &str) {
    let bytes = key.as_bytes();
    if bytes.len() == 4 {
        out.extend_from_slice(&0_u32.to_be_bytes());
        out.extend_from_slice(bytes);
    } else {
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(bytes);
    }
}

fn write_descriptor(out: &mut Vec<u8>, desc: &ActionDescriptor) {
    write_unicode_string(out, &desc.name);
    write_key(out, &desc.class_id);
    out.extend_from_slice(&(desc.items.len() as u32).to_be_bytes());
    for (k, v) in &desc.items {
        write_key(out, k);
        write_desc_value(out, v);
    }
}

fn write_desc_value(out: &mut Vec<u8>, val: &DescValue) {
    match val {
        DescValue::Objc(d) => {
            out.extend_from_slice(b"Objc");
            write_descriptor(out, d);
        }
        DescValue::GlobalObjc(d) => {
            out.extend_from_slice(b"GlbO");
            write_descriptor(out, d);
        }
        DescValue::ObAr { version, desc } => {
            out.extend_from_slice(b"ObAr");
            out.extend_from_slice(&version.to_be_bytes());
            write_descriptor(out, desc);
        }
        DescValue::VlLs(items) => {
            out.extend_from_slice(b"VlLs");
            out.extend_from_slice(&(items.len() as u32).to_be_bytes());
            for item in items {
                write_desc_value(out, item);
            }
        }
        DescValue::Doub(v) => {
            out.extend_from_slice(b"doub");
            out.extend_from_slice(&v.to_be_bytes());
        }
        DescValue::UntF { unit, val } => {
            out.extend_from_slice(b"UntF");
            out.extend_from_slice(unit);
            out.extend_from_slice(&val.to_be_bytes());
        }
        DescValue::UnFl { unit, vals } => {
            out.extend_from_slice(b"UnFl");
            out.extend_from_slice(unit);
            out.extend_from_slice(&(vals.len() as u32).to_be_bytes());
            for v in vals {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        DescValue::Text(s) => {
            out.extend_from_slice(b"TEXT");
            write_unicode_string(out, s);
        }
        DescValue::Enum { type_id, value } => {
            out.extend_from_slice(b"enum");
            write_key(out, type_id);
            write_key(out, value);
        }
        DescValue::Long(n) => {
            out.extend_from_slice(b"long");
            out.extend_from_slice(&n.to_be_bytes());
        }
        DescValue::Comp(n) => {
            out.extend_from_slice(b"comp");
            out.extend_from_slice(&n.to_be_bytes());
        }
        DescValue::Bool(b) => {
            out.extend_from_slice(b"bool");
            out.push(u8::from(*b));
        }
        DescValue::Class { name, class_id } => {
            out.extend_from_slice(b"type");
            write_unicode_string(out, name);
            write_key(out, class_id);
        }
        DescValue::RawData(data) => {
            out.extend_from_slice(b"tdta");
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(data);
        }
        DescValue::Ref(items) => {
            out.extend_from_slice(b"obj ");
            out.extend_from_slice(&(items.len() as u32).to_be_bytes());
            for it in items {
                match it {
                    DescRefItem::Property { name, class_id, key_id } => {
                        out.extend_from_slice(b"prop");
                        write_unicode_string(out, name);
                        write_key(out, class_id);
                        write_key(out, key_id);
                    }
                    DescRefItem::Class { name, class_id } => {
                        out.extend_from_slice(b"Clss");
                        write_unicode_string(out, name);
                        write_key(out, class_id);
                    }
                    DescRefItem::EnumRef { name, class_id, type_id, value } => {
                        out.extend_from_slice(b"Enmr");
                        write_unicode_string(out, name);
                        write_key(out, class_id);
                        write_key(out, type_id);
                        write_key(out, value);
                    }
                    DescRefItem::Offset { name, class_id, offset } => {
                        out.extend_from_slice(b"rele");
                        write_unicode_string(out, name);
                        write_key(out, class_id);
                        out.extend_from_slice(&offset.to_be_bytes());
                    }
                    DescRefItem::Identifier(id) => {
                        out.extend_from_slice(b"Idnt");
                        out.extend_from_slice(&id.to_be_bytes());
                    }
                    DescRefItem::Index(idx) => {
                        out.extend_from_slice(b"indx");
                        out.extend_from_slice(&idx.to_be_bytes());
                    }
                    DescRefItem::Name(n) => {
                        out.extend_from_slice(b"name");
                        write_unicode_string(out, n);
                    }
                }
            }
        }
    }
}

/// Encode an `ActionDescriptor` to binary Photoshop descriptor bytes.
pub fn encode_action_descriptor(desc: &ActionDescriptor) -> Vec<u8> {
    let mut out = Vec::new();
    write_descriptor(&mut out, desc);
    out
}

// ============================================================================
// 2. PSD Layer Style Data Model (`LayerStyles` & Sub-Effects)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokePosition {
    Outside,
    Inside,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleGradKind {
    Linear,
    Radial,
    Angle,
    Reflected,
    Diamond,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BevelKind {
    OuterBevel,
    InnerBevel,
    Emboss,
    PillowEmboss,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StyleFill {
    Solid(PremulRgba),
    Gradient {
        stops: Vec<(f32, PremulRgba)>,
        kind: StyleGradKind,
        angle_deg: f32,
        scale_pct: f32,
        reverse: bool,
        offset_pct: (f32, f32),
    },
}

impl Default for StyleFill {
    fn default() -> Self {
        Self::Solid(Srgb8::BLACK.to_premul_linear())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShadowStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub color: PremulRgba,
    pub opacity: f32,
    pub angle_deg: f32,
    pub use_global_light: bool,
    pub distance: f32,
    /// Spread (Drop Shadow) or Choke (Inner Shadow) in `0.0..=1.0`.
    pub spread: f32,
    /// Blur radius / size in pixels (`blur` in PSD).
    pub size: f32,
    pub noise: f32,
    /// `"layerConceals"` (Drop Shadow only): whether the layer knocks out its own drop shadow.
    pub layer_knock_out: bool,
}

impl Default for ShadowStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            blend_mode: BlendMode::Multiply,
            color: Srgb8::BLACK.to_premul_linear(),
            opacity: 0.75,
            angle_deg: 120.0,
            use_global_light: true,
            distance: 8.0,
            spread: 0.0,
            size: 12.0,
            noise: 0.0,
            layer_knock_out: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GlowStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub fill: StyleFill,
    pub opacity: f32,
    /// Spread / Choke in `0.0..=1.0`.
    pub spread: f32,
    pub size: f32,
    /// Glow range in `0.01..=1.0` (`"Inpr"`, default `0.5`).
    pub range: f32,
    /// Inner Glow source: `true` = `"SrcC"` (Center), `false` = `"SrcE"` (Edge).
    pub source_center: bool,
}

impl Default for GlowStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            blend_mode: BlendMode::Screen,
            fill: StyleFill::Solid(Srgb8([255, 255, 190, 255]).to_premul_linear()),
            opacity: 0.75,
            spread: 0.0,
            size: 10.0,
            range: 0.5,
            source_center: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BevelStyle {
    pub enabled: bool,
    pub kind: BevelKind,
    pub direction_up: bool,
    /// Depth percentage (`1..=1000`, default `100.0`).
    pub depth_pct: f32,
    /// Chisel/ramp size in pixels (`blur` in PSD `ebbl`).
    pub size: f32,
    /// Soften blur radius in pixels (`Sftn` in PSD `ebbl`).
    pub soften: f32,
    pub angle_deg: f32,
    pub use_global_light: bool,
    pub altitude_deg: f32,
    pub highlight_mode: BlendMode,
    pub highlight_color: PremulRgba,
    pub highlight_opacity: f32,
    pub shadow_mode: BlendMode,
    pub shadow_color: PremulRgba,
    pub shadow_opacity: f32,
}

impl Default for BevelStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: BevelKind::InnerBevel,
            direction_up: true,
            depth_pct: 100.0,
            size: 6.0,
            soften: 0.0,
            angle_deg: 120.0,
            use_global_light: true,
            altitude_deg: 30.0,
            highlight_mode: BlendMode::Screen,
            highlight_color: Srgb8::WHITE.to_premul_linear(),
            highlight_opacity: 0.75,
            shadow_mode: BlendMode::Multiply,
            shadow_color: Srgb8::BLACK.to_premul_linear(),
            shadow_opacity: 0.75,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SatinStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub color: PremulRgba,
    pub opacity: f32,
    pub angle_deg: f32,
    pub distance: f32,
    pub size: f32,
    pub invert: bool,
}

impl Default for SatinStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            blend_mode: BlendMode::Multiply,
            color: Srgb8::BLACK.to_premul_linear(),
            opacity: 0.5,
            angle_deg: 19.0,
            distance: 11.0,
            size: 14.0,
            invert: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColorOverlayStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub color: PremulRgba,
    pub opacity: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GradientOverlayStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub stops: Vec<(f32, PremulRgba)>,
    pub kind: StyleGradKind,
    pub angle_deg: f32,
    pub scale_pct: f32,
    pub reverse: bool,
    pub offset_pct: (f32, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StrokeStyle {
    pub enabled: bool,
    pub position: StrokePosition,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub size: f32,
    pub fill: StyleFill,
}

/// Complete non-destructive Photoshop Layer Styles stack attached to any `Layer` or `Group`.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerStyles {
    pub enabled: bool,
    pub scale_pct: f32,
    pub drop_shadows: Vec<ShadowStyle>,
    pub inner_shadows: Vec<ShadowStyle>,
    pub outer_glow: Option<GlowStyle>,
    pub inner_glow: Option<GlowStyle>,
    pub bevel_emboss: Option<BevelStyle>,
    pub satin: Option<SatinStyle>,
    pub color_overlays: Vec<ColorOverlayStyle>,
    pub gradient_overlays: Vec<GradientOverlayStyle>,
    pub strokes: Vec<StrokeStyle>,
}

impl Default for LayerStyles {
    fn default() -> Self {
        Self {
            enabled: true,
            scale_pct: 100.0,
            drop_shadows: Vec::new(),
            inner_shadows: Vec::new(),
            outer_glow: None,
            inner_glow: None,
            bevel_emboss: None,
            satin: None,
            color_overlays: Vec::new(),
            gradient_overlays: Vec::new(),
            strokes: Vec::new(),
        }
    }
}

impl LayerStyles {
    pub fn is_empty(&self) -> bool {
        self.drop_shadows.is_empty()
            && self.inner_shadows.is_empty()
            && self.outer_glow.is_none()
            && self.inner_glow.is_none()
            && self.bevel_emboss.is_none()
            && self.satin.is_none()
            && self.color_overlays.is_empty()
            && self.gradient_overlays.is_empty()
            && self.strokes.is_empty()
    }

    pub fn active_effect_names(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        let mut names = Vec::new();
        let ds_n = self.drop_shadows.iter().filter(|s| s.enabled && s.opacity > 1e-4).count();
        if ds_n == 1 {
            names.push("drop_shadow".to_string());
        } else if ds_n > 1 {
            names.push(format!("drop_shadow*{ds_n}"));
        }
        let is_n = self.inner_shadows.iter().filter(|s| s.enabled && s.opacity > 1e-4).count();
        if is_n == 1 {
            names.push("inner_shadow".to_string());
        } else if is_n > 1 {
            names.push(format!("inner_shadow*{is_n}"));
        }
        if self.outer_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4) {
            names.push("outer_glow".to_string());
        }
        if self.inner_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4) {
            names.push("inner_glow".to_string());
        }
        if self.bevel_emboss.as_ref().is_some_and(|b| b.enabled) {
            names.push("bevel_emboss".to_string());
        }
        if self.satin.as_ref().is_some_and(|s| s.enabled && s.opacity > 1e-4) {
            names.push("satin".to_string());
        }
        let co_n = self.color_overlays.iter().filter(|c| c.enabled && c.opacity > 1e-4).count();
        if co_n == 1 {
            names.push("color_overlay".to_string());
        } else if co_n > 1 {
            names.push(format!("color_overlay*{co_n}"));
        }
        let go_n = self.gradient_overlays.iter().filter(|g| g.enabled && g.opacity > 1e-4).count();
        if go_n == 1 {
            names.push("gradient_overlay".to_string());
        } else if go_n > 1 {
            names.push(format!("gradient_overlay*{go_n}"));
        }
        for st in &self.strokes {
            if st.enabled && st.opacity > 1e-4 && st.size > 0.0 {
                let p = match st.position {
                    StrokePosition::Outside => "out",
                    StrokePosition::Inside => "in",
                    StrokePosition::Center => "ctr",
                };
                names.push(format!("stroke_{p}"));
            }
        }
        names
    }

    pub fn has_active_effects(&self) -> bool {
        if !self.enabled {
            return false;
        }
        self.drop_shadows.iter().any(|s| s.enabled && s.opacity > 1e-4)
            || self.inner_shadows.iter().any(|s| s.enabled && s.opacity > 1e-4)
            || self.outer_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4)
            || self.inner_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4)
            || self.bevel_emboss.as_ref().is_some_and(|b| b.enabled)
            || self.satin.as_ref().is_some_and(|s| s.enabled && s.opacity > 1e-4)
            || self.color_overlays.iter().any(|c| c.enabled && c.opacity > 1e-4)
            || self.gradient_overlays.iter().any(|g| g.enabled && g.opacity > 1e-4)
            || self.strokes.iter().any(|s| s.enabled && s.opacity > 1e-4 && s.size > 0.0)
    }

    /// Compute pixel expansion `[left, top, right, bottom]` required outside the layer's base silhouette.
    pub fn outer_bounds_margin(&self, global_light_angle: f32) -> [i32; 4] {
        if !self.enabled {
            return [0, 0, 0, 0];
        }
        let mut ml = 0_i32;
        let mut mt = 0_i32;
        let mut mr = 0_i32;
        let mut mb = 0_i32;

        for ds in &self.drop_shadows {
            if !ds.enabled || ds.opacity <= 1e-4 {
                continue;
            }
            let ang = if ds.use_global_light { global_light_angle } else { ds.angle_deg };
            let (dx, dy) = ps_light_offset(ang, ds.distance);
            let rad = (ds.size * 1.5 + 2.0).ceil() as i32;
            let sx = dx.round() as i32;
            let sy = dy.round() as i32;
            ml = ml.max(rad - sx);
            mr = mr.max(rad + sx);
            mt = mt.max(rad - sy);
            mb = mb.max(rad + sy);
        }

        if let Some(ref og) = self.outer_glow {
            if og.enabled && og.opacity > 1e-4 {
                let rad = (og.size * 1.5 + 2.0).ceil() as i32;
                ml = ml.max(rad);
                mr = mr.max(rad);
                mt = mt.max(rad);
                mb = mb.max(rad);
            }
        }

        if let Some(ref bv) = self.bevel_emboss {
            if bv.enabled && matches!(bv.kind, BevelKind::OuterBevel | BevelKind::Emboss | BevelKind::PillowEmboss) {
                let rad = (bv.size + bv.soften + 3.0).ceil() as i32;
                ml = ml.max(rad);
                mr = mr.max(rad);
                mt = mt.max(rad);
                mb = mb.max(rad);
            }
        }

        for st in &self.strokes {
            if !st.enabled || st.opacity <= 1e-4 || st.size <= 0.0 {
                continue;
            }
            let out_r = match st.position {
                StrokePosition::Outside => (st.size + 2.0).ceil() as i32,
                StrokePosition::Center => (st.size * 0.5 + 2.0).ceil() as i32,
                StrokePosition::Inside => 0,
            };
            ml = ml.max(out_r);
            mr = mr.max(out_r);
            mt = mt.max(out_r);
            mb = mb.max(out_r);
        }

        [ml.max(0), mt.max(0), mr.max(0), mb.max(0)]
    }
}

/// Photoshop lighting offset `(dx, dy)` in screen pixels (`+X` right, `+Y` down) for light at `angle_deg`!
/// - `90°` = light at top -> shadow falls straight down `(0, +d)`
/// - `120°` = light at top-left -> shadow falls bottom-right `(+0.5*d, +0.866*d)`
/// - `0°` = light at right -> shadow falls straight left `(-d, 0)`
#[inline]
pub fn ps_light_offset(angle_deg: f32, distance: f32) -> (f32, f32) {
    let rad = angle_deg.to_radians();
    (-distance * rad.cos(), distance * rad.sin())
}

// ============================================================================
// 3. Descriptor Blend Modes, Colors & Gradients (`psd-util.c` + `psd-load.c`)
// ============================================================================

/// Map Photoshop Action Descriptor blend mode enum (`BlnM`) to `BlendMode` (`descriptor_mode_map` in GIMP `psd-util.c`).
pub fn parse_desc_blend_mode(val: &str) -> BlendMode {
    match val {
        "Nrml" | "Dslv" | "norm" | "diss" => BlendMode::Normal,
        "Mltp" | "mul " => BlendMode::Multiply,
        "Scrn" | "scrn" => BlendMode::Screen,
        "Ovrl" | "over" => BlendMode::Overlay,
        "SftL" | "sLit" => BlendMode::SoftLight,
        "HrdL" | "hLit" => BlendMode::HardLight,
        "CDdg" | "div " => BlendMode::Dodge,
        "CBrn" | "idiv" => BlendMode::Burn,
        "divide" | "fdiv" => BlendMode::Divide,
        "linearDodge" | "lddg" => BlendMode::Addition,
        "subtract" | "fsub" => BlendMode::Subtract,
        "Dfrn" | "diff" => BlendMode::Difference,
        "Xclu" | "smud" => BlendMode::Exclusion,
        "vividLight" | "vLit" => BlendMode::VividLight,
        "pinLight" | "pLit" => BlendMode::PinLight,
        "linearLight" | "lLit" => BlendMode::LinearLight,
        "linearBurn" | "lbrn" => BlendMode::LinearBurn,
        "hardMix" | "hMix" => BlendMode::HardMix,
        "Drkn" | "dark" | "darkerColor" | "dkCl" => BlendMode::Darken,
        "Lghn" | "lite" | "lighterColor" | "lgCl" => BlendMode::Lighten,
        "H   " | "hue " => BlendMode::LchHue,
        "Strt" | "sat " => BlendMode::LchChroma,
        "Clr " | "colr" => BlendMode::LchColor,
        "Lmns" | "lum " => BlendMode::LchLightness,
        _ => BlendMode::Normal,
    }
}

pub fn blend_mode_to_desc_enum(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "Nrml",
        BlendMode::Multiply => "Mltp",
        BlendMode::Screen => "Scrn",
        BlendMode::Overlay => "Ovrl",
        BlendMode::SoftLight => "SftL",
        BlendMode::HardLight => "HrdL",
        BlendMode::Dodge => "CDdg",
        BlendMode::Burn => "CBrn",
        BlendMode::Divide => "divide",
        BlendMode::Addition => "linearDodge",
        BlendMode::Subtract => "subtract",
        BlendMode::Difference => "Dfrn",
        BlendMode::Exclusion => "Xclu",
        BlendMode::GrainExtract | BlendMode::GrainMerge => "Ovrl",
        BlendMode::VividLight => "vividLight",
        BlendMode::PinLight => "pinLight",
        BlendMode::LinearLight => "linearLight",
        BlendMode::LinearBurn => "linearBurn",
        BlendMode::HardMix => "hardMix",
        BlendMode::Darken => "Drkn",
        BlendMode::Lighten => "Lghn",
        BlendMode::HsvHue | BlendMode::LchHue => "H   ",
        BlendMode::HsvSaturation | BlendMode::LchChroma => "Strt",
        BlendMode::HslColor | BlendMode::LchColor => "Clr ",
        BlendMode::HsvValue | BlendMode::LchLightness => "Lmns",
    }
}

fn hsv_to_srgb_f32(h_deg: f32, s_01: f32, v_01: f32) -> (f32, f32, f32) {
    let s = s_01.clamp(0.0, 1.0);
    let v = v_01.clamp(0.0, 1.0);
    if s <= 1e-6 {
        return (v, v, v);
    }
    let h = h_deg.rem_euclid(360.0) / 60.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

/// Convert Photoshop `ActionDescriptor` color (`RGBC`, `HSBC`, `CMYC`, `LbCl`, `Grsc`) to linear `PremulRgba` (opaque).
pub fn parse_desc_color(desc: &ActionDescriptor) -> PremulRgba {
    match desc.class_id.as_str() {
        "CMYC" => {
            let c = (desc.get_f64("Cyn ", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let m = (desc.get_f64("Mgnt", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let y = (desc.get_f64("Ylw ", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let k = (desc.get_f64("Blck", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let sr = (1.0 - c) * (1.0 - k);
            let sg = (1.0 - m) * (1.0 - k);
            let sb = (1.0 - y) * (1.0 - k);
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
        "LbCl" => {
            let l = desc.get_f64("Lmnc", 50.0) as f32;
            let a = desc.get_f64("A   ", 0.0) as f32;
            let b = desc.get_f64("B   ", 0.0) as f32;
            let [lr, lg, lb] = cielab_to_linear_rgb([l, a, b]);
            PremulRgba::from_straight_linear(lr.clamp(0.0, 1.0), lg.clamp(0.0, 1.0), lb.clamp(0.0, 1.0), 1.0)
        }
        "HSBC" => {
            let h = desc.get_f64("H   ", 0.0) as f32;
            let s = desc.get_f64("Strt", 0.0) as f32 / 100.0;
            let v = desc.get_f64("Brgh", 0.0) as f32 / 100.0;
            let (sr, sg, sb) = hsv_to_srgb_f32(h, s, v);
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
        "Grsc" => {
            // In PS `Grsc`, `"Gry "` is `0..100` black ink (`0` = white, `100` = black)
            let gry = (desc.get_f64("Gry ", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let v = 1.0 - gry;
            PremulRgba::from_perceptual_srgba(v, v, v, 1.0)
        }
        _ => {
            let r = desc.get_f64("Rd  ", 0.0).round().clamp(0.0, 255.0) as u8;
            let g = desc.get_f64("Grn ", 0.0).round().clamp(0.0, 255.0) as u8;
            let b = desc.get_f64("Bl  ", 0.0).round().clamp(0.0, 255.0) as u8;
            Srgb8([r, g, b, 255]).to_premul_linear()
        }
    }
}

pub fn encode_desc_color(c: PremulRgba) -> ActionDescriptor {
    let [lr, lg, lb, _] = c.to_straight_linear();
    let srgb = PremulRgba::from_straight_linear(lr, lg, lb, 1.0).to_srgb8_dithered(0, 0).0;
    let r = f64::from(srgb[0]);
    let g = f64::from(srgb[1]);
    let b = f64::from(srgb[2]);
    let mut d = ActionDescriptor::new("RGBC");
    d.push("Rd  ", DescValue::Doub(r));
    d.push("Grn ", DescValue::Doub(g));
    d.push("Bl  ", DescValue::Doub(b));
    d
}

/// Convert legacy 10-byte PSD `u16[5]` color (`space, c1, c2, c3, c4`) to linear `PremulRgba`.
pub fn parse_legacy_psd_color(raw: &[u16; 5]) -> PremulRgba {
    match raw[0] {
        1 => {
            // HSB: `0..65535`
            let h = (f32::from(raw[1]) / 65535.0) * 360.0;
            let s = f32::from(raw[2]) / 65535.0;
            let v = f32::from(raw[3]) / 65535.0;
            let (sr, sg, sb) = hsv_to_srgb_f32(h, s, v);
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
        2 => {
            // CMYK: `0` = 100% ink, `65535` = 0% ink
            let w_c = f32::from(raw[1]) / 65535.0;
            let w_m = f32::from(raw[2]) / 65535.0;
            let w_y = f32::from(raw[3]) / 65535.0;
            let w_k = f32::from(raw[4]) / 65535.0;
            PremulRgba::from_perceptual_srgba(w_c * w_k, w_m * w_k, w_y * w_k, 1.0)
        }
        7 => {
            // CIE Lab: L in `0..10000`, a/b signed `i16` in `-12800..12700`
            let l = f32::from(raw[1]) / 100.0;
            let a = f32::from(raw[2] as i16) / 100.0;
            let b = f32::from(raw[3] as i16) / 100.0;
            let [lr, lg, lb] = cielab_to_linear_rgb([l, a, b]);
            PremulRgba::from_straight_linear(lr.clamp(0.0, 1.0), lg.clamp(0.0, 1.0), lb.clamp(0.0, 1.0), 1.0)
        }
        8 => {
            // Grayscale: `0..10000` (`0` = white, `10000` = black)
            let g = if raw[1] <= 10_000 {
                1.0 - (f32::from(raw[1]) / 10_000.0)
            } else {
                f32::from(raw[1]) / 65535.0
            };
            let v = g.clamp(0.0, 1.0);
            PremulRgba::from_perceptual_srgba(v, v, v, 1.0)
        }
        _ => {
            // RGB (`0`): `0..65535` sRGB
            let sr = f32::from(raw[1]) / 65535.0;
            let sg = f32::from(raw[2]) / 65535.0;
            let sb = f32::from(raw[3]) / 65535.0;
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
    }
}

/// Parse Photoshop `"Grad"` (`Grdn`) object (`Clrs` `0..4096` color stops + `Trns` `0..4096` opacity stops) into unified `(t, PremulRgba)` stops.
pub fn parse_desc_gradient_stops(grad_desc: &ActionDescriptor) -> Vec<(f32, PremulRgba)> {
    let mut color_stops: Vec<(f32, [f32; 3], f32)> = Vec::new();
    if let Some(clrs) = grad_desc.get_list("Clrs") {
        for item in clrs {
            if let DescValue::Objc(cs) = item {
                let lctn = (cs.get_f64("Lctn", 0.0) as f32 / 4096.0).clamp(0.0, 1.0);
                let mdpn = (cs.get_f64("Mdpn", 50.0) as f32 / 100.0).clamp(0.05, 0.95);
                let c = cs
                    .get_objc("Clr ")
                    .map(parse_desc_color)
                    .unwrap_or_else(|| Srgb8::WHITE.to_premul_linear());
                let [r, g, b, _] = c.to_perceptual_srgba();
                color_stops.push((lctn, [r, g, b], mdpn));
            }
        }
    }
    color_stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if color_stops.is_empty() {
        color_stops.push((0.0, [0.0, 0.0, 0.0], 0.5));
        color_stops.push((1.0, [1.0, 1.0, 1.0], 0.5));
    }

    let mut alpha_stops: Vec<(f32, f32, f32)> = Vec::new();
    if let Some(trns) = grad_desc.get_list("Trns") {
        for item in trns {
            if let DescValue::Objc(ts) = item {
                let lctn = (ts.get_f64("Lctn", 0.0) as f32 / 4096.0).clamp(0.0, 1.0);
                let mdpn = (ts.get_f64("Mdpn", 50.0) as f32 / 100.0).clamp(0.05, 0.95);
                let op = (ts.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
                alpha_stops.push((lctn, op, mdpn));
            }
        }
    }
    alpha_stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if alpha_stops.is_empty() {
        alpha_stops.push((0.0, 1.0, 0.5));
        alpha_stops.push((1.0, 1.0, 0.5));
    }

    // Merge all knot locations (plus midpoint knots when `|mdpn - 0.5| > 0.02`) into unified stops
    let mut knots: Vec<f32> = Vec::new();
    for i in 0..color_stops.len() {
        knots.push(color_stops[i].0);
        if i + 1 < color_stops.len() && (color_stops[i].2 - 0.5).abs() > 0.02 {
            let mid_t = color_stops[i].0 + (color_stops[i + 1].0 - color_stops[i].0) * color_stops[i].2;
            knots.push(mid_t);
        }
    }
    for i in 0..alpha_stops.len() {
        knots.push(alpha_stops[i].0);
        if i + 1 < alpha_stops.len() && (alpha_stops[i].2 - 0.5).abs() > 0.02 {
            let mid_t = alpha_stops[i].0 + (alpha_stops[i + 1].0 - alpha_stops[i].0) * alpha_stops[i].2;
            knots.push(mid_t);
        }
    }
    knots.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    knots.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

    knots
        .into_iter()
        .map(|t| {
            let rgb = eval_rgb_stops_with_midpoint(&color_stops, t);
            let a = eval_scalar_stops_with_midpoint(&alpha_stops, t);
            (t, PremulRgba::from_perceptual_srgba(rgb[0], rgb[1], rgb[2], a))
        })
        .collect()
}

fn skew_midpoint(u: f32, mdpn: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if (mdpn - 0.5).abs() < 1e-3 || u <= 0.0 || u >= 1.0 {
        return u;
    }
    let exp = 0.5_f32.ln() / mdpn.clamp(0.05, 0.95).ln();
    u.powf(exp)
}

fn eval_rgb_stops_with_midpoint(stops: &[(f32, [f32; 3], f32)], t: f32) -> [f32; 3] {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let (t0, c0, mdpn) = w[0];
        let (t1, c1, _) = w[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let u = skew_midpoint((t - t0) / span, mdpn);
            return [
                c0[0] + (c1[0] - c0[0]) * u,
                c0[1] + (c1[1] - c0[1]) * u,
                c0[2] + (c1[2] - c0[2]) * u,
            ];
        }
    }
    last.1
}

fn eval_scalar_stops_with_midpoint(stops: &[(f32, f32, f32)], t: f32) -> f32 {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let (t0, a0, mdpn) = w[0];
        let (t1, a1, _) = w[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let u = skew_midpoint((t - t0) / span, mdpn);
            return a0 + (a1 - a0) * u;
        }
    }
    last.1
}

pub fn encode_desc_gradient(stops: &[(f32, PremulRgba)]) -> ActionDescriptor {
    let mut grad = ActionDescriptor::new("Grdn");
    grad.push("Nm  ", DescValue::Text("Strata Gradient".to_string()));
    grad.push(
        "GrdF",
        DescValue::Enum {
            type_id: "GrdF".to_string(),
            value: "CstS".to_string(),
        },
    );
    grad.push("Intr", DescValue::Doub(4096.0));

    let mut clrs = Vec::new();
    let mut trns = Vec::new();
    let fallback = [
        (0.0_f32, Srgb8::BLACK.to_premul_linear()),
        (1.0_f32, Srgb8::WHITE.to_premul_linear()),
    ];
    let src = if stops.is_empty() { fallback.as_slice() } else { stops };

    for &(t, col) in src {
        let lctn = (t.clamp(0.0, 1.0) * 4096.0).round() as i32;
        let [lr, lg, lb, a] = col.to_straight_linear();
        let opaque = PremulRgba::from_straight_linear(lr, lg, lb, 1.0);

        let mut cs = ActionDescriptor::new("Clrt");
        cs.push("Clr ", DescValue::Objc(encode_desc_color(opaque)));
        cs.push(
            "Type",
            DescValue::Enum {
                type_id: "Clry".to_string(),
                value: "UsrS".to_string(),
            },
        );
        cs.push("Lctn", DescValue::Long(lctn));
        cs.push("Mdpn", DescValue::Long(50));
        clrs.push(DescValue::Objc(cs));

        let mut ts = ActionDescriptor::new("TrnS");
        ts.push(
            "Opct",
            DescValue::UntF {
                unit: *b"#Prc",
                val: f64::from(a.clamp(0.0, 1.0) * 100.0),
            },
        );
        ts.push("Lctn", DescValue::Long(lctn));
        ts.push("Mdpn", DescValue::Long(50));
        trns.push(DescValue::Objc(ts));
    }

    grad.push("Clrs", DescValue::VlLs(clrs));
    grad.push("Trns", DescValue::VlLs(trns));
    grad
}

pub fn parse_desc_grad_kind(val: Option<&str>) -> StyleGradKind {
    match val {
        Some("Rdl ") => StyleGradKind::Radial,
        Some("Angl") => StyleGradKind::Angle,
        Some("Rflc") => StyleGradKind::Reflected,
        Some("Dmnd") => StyleGradKind::Diamond,
        _ => StyleGradKind::Linear,
    }
}

pub fn grad_kind_to_desc_enum(kind: StyleGradKind) -> &'static str {
    match kind {
        StyleGradKind::Linear => "Lnr ",
        StyleGradKind::Radial => "Rdl ",
        StyleGradKind::Angle => "Angl",
        StyleGradKind::Reflected => "Rflc",
        StyleGradKind::Diamond => "Dmnd",
    }
}

// ============================================================================
// 4. Legacy `lrFX` & Modern `lfx2`/`lfxs` Parsers & `lfx2` Serializer
// ============================================================================

fn read_fixed_16_16(cur: &mut DescCursor<'_>) -> Result<f32, String> {
    let raw = cur.read_i32()?;
    Ok(raw as f32 / 65536.0)
}

fn read_u16_color5(cur: &mut DescCursor<'_>) -> Result<[u16; 5], String> {
    Ok([
        cur.read_u16()?,
        cur.read_u16()?,
        cur.read_u16()?,
        cur.read_u16()?,
        cur.read_u16()?,
    ])
}

/// Parse Photoshop 5.0 legacy `"lrFX"` binary layer effects block (`load_resource_lrfx` in GIMP `psd-layer-res-load.c`).
pub fn parse_lrfx_block(buf: &[u8]) -> Result<LayerStyles, String> {
    parse_lrfx_block_endian(buf, false)
}

pub fn parse_lrfx_block_endian(buf: &[u8], ibm_pc: bool) -> Result<LayerStyles, String> {
    let mut cur = DescCursor::new(buf, ibm_pc);
    let _version = cur.read_u16()?;
    let count = cur.read_u16()? as usize;
    let mut styles = LayerStyles::default();

    for _ in 0..count {
        if cur.pos + 12 > buf.len() {
            break;
        }
        let raw_sig = cur.read_fourcc()?;
        let sig = if ibm_pc { [raw_sig[3], raw_sig[2], raw_sig[1], raw_sig[0]] } else { raw_sig };
        let raw_eff = cur.read_fourcc()?;
        let effect_name = if ibm_pc { [raw_eff[3], raw_eff[2], raw_eff[1], raw_eff[0]] } else { raw_eff };
        let entry_size = cur.read_u32()? as usize;
        let entry_start = cur.pos;
        if &sig != b"8BIM" && &sig != b"8B64" {
            break;
        }
        if entry_start + entry_size > buf.len() {
            break;
        }

        match &effect_name {
            b"cmnS" if entry_size >= 7 => {
                let _ver = cur.read_u32()?;
                let visible = cur.read_u8()?;
                let _unused = cur.read_u16()?;
                styles.enabled = visible != 0;
            }
            b"dsdw" | b"isdw" if entry_size >= 41 => {
                let ver = cur.read_u32()?;
                let blur = read_fixed_16_16(&mut cur)?;
                let intensity = read_fixed_16_16(&mut cur)?;
                let angle = read_fixed_16_16(&mut cur)?;
                let distance = read_fixed_16_16(&mut cur)?;
                let color = read_u16_color5(&mut cur)?;
                let _bim = cur.read_fourcc()?;
                let blendsig = cur.read_fourcc()?;
                let effect_on = cur.read_u8()? != 0;
                let use_global = cur.read_u8()? != 0;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let chosen_color = if ver == 2 && cur.pos + 10 <= entry_start + entry_size {
                    let nat = read_u16_color5(&mut cur)?;
                    parse_legacy_psd_color(&nat)
                } else {
                    parse_legacy_psd_color(&color)
                };
                let (blend_mode, _) = crate::psd::parse_psd_blend_key(&blendsig);
                let sh = ShadowStyle {
                    enabled: effect_on,
                    blend_mode,
                    color: chosen_color,
                    opacity,
                    angle_deg: angle,
                    use_global_light: use_global,
                    distance: distance.max(0.0),
                    spread: (intensity / 100.0).clamp(0.0, 1.0),
                    size: blur.max(0.0),
                    noise: 0.0,
                    layer_knock_out: true,
                };
                if &effect_name == b"dsdw" {
                    styles.drop_shadows.push(sh);
                } else {
                    styles.inner_shadows.push(sh);
                }
            }
            b"oglw" if entry_size >= 32 => {
                let ver = cur.read_u32()?;
                let blur = read_fixed_16_16(&mut cur)?;
                let intensity = read_fixed_16_16(&mut cur)?;
                let color = read_u16_color5(&mut cur)?;
                let _bim = cur.read_fourcc()?;
                let effect_mode = cur.read_fourcc()?;
                let effect_on = cur.read_u8()? != 0;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let chosen_color = if (ver == 2 || entry_size == 42) && cur.pos + 10 <= entry_start + entry_size {
                    let nat = read_u16_color5(&mut cur)?;
                    parse_legacy_psd_color(&nat)
                } else {
                    parse_legacy_psd_color(&color)
                };
                let (blend_mode, _) = crate::psd::parse_psd_blend_key(&effect_mode);
                styles.outer_glow = Some(GlowStyle {
                    enabled: effect_on,
                    blend_mode,
                    fill: StyleFill::Solid(chosen_color),
                    opacity,
                    spread: (intensity / 100.0).clamp(0.0, 1.0),
                    size: blur.max(0.0),
                    range: 0.5,
                    source_center: false,
                });
            }
            b"iglw" if entry_size >= 32 => {
                let ver = cur.read_u32()?;
                let blur = read_fixed_16_16(&mut cur)?;
                let intensity = read_fixed_16_16(&mut cur)?;
                let color = read_u16_color5(&mut cur)?;
                let _bim = cur.read_fourcc()?;
                let effect_mode = cur.read_fourcc()?;
                let effect_on = cur.read_u8()? != 0;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let mut invert_center = false;
                let mut chosen_color = parse_legacy_psd_color(&color);
                if entry_size == 43 && cur.pos + 11 <= entry_start + entry_size {
                    invert_center = cur.read_u8()? != 0;
                    let nat = read_u16_color5(&mut cur)?;
                    if ver == 2 {
                        chosen_color = parse_legacy_psd_color(&nat);
                    }
                } else if entry_size == 33 && cur.pos < entry_start + entry_size {
                    invert_center = cur.read_u8()? != 0;
                }
                let (blend_mode, _) = crate::psd::parse_psd_blend_key(&effect_mode);
                styles.inner_glow = Some(GlowStyle {
                    enabled: effect_on,
                    blend_mode,
                    fill: StyleFill::Solid(chosen_color),
                    opacity,
                    spread: (intensity / 100.0).clamp(0.0, 1.0),
                    size: blur.max(0.0),
                    range: 0.5,
                    source_center: invert_center,
                });
            }
            b"bevl" if entry_size >= 58 => {
                let ver = cur.read_u32()?;
                let angle_raw = cur.read_i32()?;
                // In PS5 `bevl`, angle can be either Fixed 16.16 (when |angle_raw| > 360) or integer degrees
                let angle = if angle_raw.abs() > 360 {
                    angle_raw as f32 / 65536.0
                } else {
                    angle_raw as f32
                };
                let strength_raw = cur.read_u32()?;
                let strength = if strength_raw > 1000 {
                    strength_raw as f32 / 65536.0
                } else {
                    strength_raw as f32
                };
                let blur_raw = cur.read_u32()?;
                let blur = if blur_raw > 1000 {
                    blur_raw as f32 / 65536.0
                } else {
                    blur_raw as f32
                };
                let _hi_sig = cur.read_fourcc()?;
                let hi_mode_key = cur.read_fourcc()?;
                let _sh_sig = cur.read_fourcc()?;
                let sh_mode_key = cur.read_fourcc()?;
                let hi_col = read_u16_color5(&mut cur)?;
                let sh_col = read_u16_color5(&mut cur)?;
                let bstyle = cur.read_u8()?;
                let hi_op = f32::from(cur.read_u8()?) / 255.0;
                let sh_op = f32::from(cur.read_u8()?) / 255.0;
                let enabled = cur.read_u8()? != 0;
                let use_global = cur.read_u8()? != 0;
                let direction = cur.read_u8()?;
                let (mut hi_final, mut sh_final) = (parse_legacy_psd_color(&hi_col), parse_legacy_psd_color(&sh_col));
                if (ver == 2 || entry_size == 78) && cur.pos + 20 <= entry_start + entry_size {
                    let hi_nat = read_u16_color5(&mut cur)?;
                    let sh_nat = read_u16_color5(&mut cur)?;
                    hi_final = parse_legacy_psd_color(&hi_nat);
                    sh_final = parse_legacy_psd_color(&sh_nat);
                }
                let kind = match bstyle {
                    1 => BevelKind::OuterBevel,
                    3 => BevelKind::Emboss,
                    4 => BevelKind::PillowEmboss,
                    _ => BevelKind::InnerBevel,
                };
                let (highlight_mode, _) = crate::psd::parse_psd_blend_key(&hi_mode_key);
                let (shadow_mode, _) = crate::psd::parse_psd_blend_key(&sh_mode_key);
                styles.bevel_emboss = Some(BevelStyle {
                    enabled,
                    kind,
                    direction_up: direction == 0,
                    depth_pct: (strength.max(1.0) * 25.0).clamp(25.0, 400.0),
                    size: blur.max(1.0),
                    soften: 0.0,
                    angle_deg: angle,
                    use_global_light: use_global,
                    altitude_deg: 30.0,
                    highlight_mode,
                    highlight_color: hi_final,
                    highlight_opacity: hi_op,
                    shadow_mode,
                    shadow_color: sh_final,
                    shadow_opacity: sh_op,
                });
            }
            b"sofi" if entry_size >= 34 => {
                let ver = cur.read_u32()?;
                let _bim = cur.read_fourcc()?;
                let blend_key = cur.read_fourcc()?;
                let col = read_u16_color5(&mut cur)?;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let enabled = cur.read_u8()? != 0;
                let nat = read_u16_color5(&mut cur)?;
                let final_col = if ver == 2 {
                    parse_legacy_psd_color(&nat)
                } else {
                    parse_legacy_psd_color(&col)
                };
                let (blend_mode, _) = crate::psd::parse_psd_blend_key(&blend_key);
                styles.color_overlays.push(ColorOverlayStyle {
                    enabled,
                    blend_mode,
                    color: final_col,
                    opacity,
                });
            }
            _ => {}
        }

        // Advance cleanly to next `lrFX` sub-block (in `lrFX`, `cmnS..sofi` have exact `entry_size`, sometimes padded to 2 bytes)
        let next = entry_start + entry_size;
        cur.pos = next.min(buf.len());
        if cur.pos + 6 <= buf.len()
            && &buf[cur.pos..cur.pos + 4] != b"8BIM"
            && &buf[cur.pos..cur.pos + 4] != b"8B64"
            && (&buf[cur.pos + 2..cur.pos + 6] == b"8BIM" || &buf[cur.pos + 2..cur.pos + 6] == b"8B64")
        {
            cur.pos += 2;
        }
    }

    Ok(styles)
}

fn parse_shadow_desc(d: &ActionDescriptor, default_mode: BlendMode) -> Option<ShadowStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(default_mode);
    let color = d
        .get_objc("Clr ")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
    let opacity = (d.get_f64("Opct", 75.0) as f32 / 100.0).clamp(0.0, 1.0);
    let use_global_light = d.get_bool("uglg", true);
    let angle_deg = d.get_f64("lagl", 120.0) as f32;
    let distance = (d.get_f64("Dstn", 5.0) as f32).max(0.0);
    let spread = (d.get_f64("Ckmt", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
    let size = (d.get_f64("blur", 5.0) as f32).max(0.0);
    let noise = (d.get_f64("Nose", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
    let layer_knock_out = d.get_bool("layerConceals", true);
    Some(ShadowStyle {
        enabled,
        blend_mode,
        color,
        opacity,
        angle_deg,
        use_global_light,
        distance,
        spread,
        size,
        noise,
        layer_knock_out,
    })
}

fn parse_glow_desc(d: &ActionDescriptor, is_inner: bool) -> Option<GlowStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Screen);
    let fill = if let Some(grad) = d.get_objc("Grad") {
        StyleFill::Gradient {
            stops: parse_desc_gradient_stops(grad),
            kind: StyleGradKind::Radial,
            angle_deg: 0.0,
            scale_pct: 100.0,
            reverse: false,
            offset_pct: (0.0, 0.0),
        }
    } else {
        let col = d
            .get_objc("Clr ")
            .map(parse_desc_color)
            .unwrap_or_else(|| Srgb8([255, 255, 190, 255]).to_premul_linear());
        StyleFill::Solid(col)
    };
    let opacity = (d.get_f64("Opct", 75.0) as f32 / 100.0).clamp(0.0, 1.0);
    let spread = (d.get_f64("Ckmt", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
    let size = (d.get_f64("blur", 10.0) as f32).max(0.0);
    let range = (d.get_f64("Inpr", 50.0) as f32 / 100.0).clamp(0.05, 1.0);
    let source_center = is_inner && d.get_enum_val("glwS") == Some("SrcC");
    Some(GlowStyle {
        enabled,
        blend_mode,
        fill,
        opacity,
        spread,
        size,
        range,
        source_center,
    })
}

fn parse_bevel_desc(d: &ActionDescriptor) -> Option<BevelStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let kind = match d.get_enum_val("bvlS") {
        Some("OtrB") => BevelKind::OuterBevel,
        Some("Embs") => BevelKind::Emboss,
        Some("PlEb") => BevelKind::PillowEmboss,
        _ => BevelKind::InnerBevel,
    };
    let direction_up = d.get_enum_val("bvlD") != Some("Out ");
    let depth_pct = (d.get_f64("srgR", 100.0) as f32).clamp(1.0, 1000.0);
    let size = (d.get_f64("blur", 5.0) as f32).max(0.0);
    let soften = (d.get_f64("Sftn", 0.0) as f32).max(0.0);
    let use_global_light = d.get_bool("uglg", true);
    let angle_deg = d.get_f64("lagl", 120.0) as f32;
    let altitude_deg = (d.get_f64("Lald", 30.0) as f32).clamp(0.0, 90.0);
    let highlight_mode = d
        .get_enum_val("hglM")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Screen);
    let highlight_color = d
        .get_objc("hglC")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::WHITE.to_premul_linear());
    let highlight_opacity = (d.get_f64("hglO", 75.0) as f32 / 100.0).clamp(0.0, 1.0);
    let shadow_mode = d
        .get_enum_val("sdwM")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Multiply);
    let shadow_color = d
        .get_objc("sdwC")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
    let shadow_opacity = (d.get_f64("sdwO", 75.0) as f32 / 100.0).clamp(0.0, 1.0);

    Some(BevelStyle {
        enabled,
        kind,
        direction_up,
        depth_pct,
        size,
        soften,
        angle_deg,
        use_global_light,
        altitude_deg,
        highlight_mode,
        highlight_color,
        highlight_opacity,
        shadow_mode,
        shadow_color,
        shadow_opacity,
    })
}

fn parse_satin_desc(d: &ActionDescriptor) -> Option<SatinStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Multiply);
    let color = d
        .get_objc("Clr ")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
    let opacity = (d.get_f64("Opct", 50.0) as f32 / 100.0).clamp(0.0, 1.0);
    let angle_deg = d.get_f64("lagl", 19.0) as f32;
    let distance = (d.get_f64("Dstn", 11.0) as f32).max(0.0);
    let size = (d.get_f64("blur", 14.0) as f32).max(0.0);
    let invert = d.get_bool("Invr", true);
    Some(SatinStyle {
        enabled,
        blend_mode,
        color,
        opacity,
        angle_deg,
        distance,
        size,
        invert,
    })
}

fn parse_solid_fill_desc(d: &ActionDescriptor) -> Option<ColorOverlayStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let color = d
        .get_objc("Clr ")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8([255, 0, 0, 255]).to_premul_linear());
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    Some(ColorOverlayStyle {
        enabled,
        blend_mode,
        color,
        opacity,
    })
}

fn parse_offset_pnt(d: &ActionDescriptor) -> (f32, f32) {
    if let Some(ofst) = d.get_objc("Ofst") {
        (
            ofst.get_f64("Hrzn", 0.0) as f32,
            ofst.get_f64("Vrtc", 0.0) as f32,
        )
    } else {
        (0.0, 0.0)
    }
}

fn parse_gradient_overlay_desc(d: &ActionDescriptor) -> Option<GradientOverlayStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let stops = d
        .get_objc("Grad")
        .map(parse_desc_gradient_stops)
        .unwrap_or_else(|| {
            vec![
                (0.0, Srgb8::BLACK.to_premul_linear()),
                (1.0, Srgb8::WHITE.to_premul_linear()),
            ]
        });
    let kind = parse_desc_grad_kind(d.get_enum_val("Type"));
    let angle_deg = d.get_f64("Angl", 90.0) as f32;
    let scale_pct = (d.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0);
    let reverse = d.get_bool("Rvrs", false);
    let offset_pct = parse_offset_pnt(d);
    Some(GradientOverlayStyle {
        enabled,
        blend_mode,
        opacity,
        stops,
        kind,
        angle_deg,
        scale_pct,
        reverse,
        offset_pct,
    })
}

fn parse_stroke_desc(d: &ActionDescriptor) -> Option<StrokeStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let position = match d.get_enum_val("Styl") {
        Some("InsF") => StrokePosition::Inside,
        Some("CtrF") => StrokePosition::Center,
        _ => StrokePosition::Outside,
    };
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let size = (d.get_f64("Sz  ", 3.0) as f32).max(0.0);
    let fill = match d.get_enum_val("PntT") {
        Some("GrFl") => {
            let stops = d
                .get_objc("Grad")
                .map(parse_desc_gradient_stops)
                .unwrap_or_else(|| {
                    vec![
                        (0.0, Srgb8::BLACK.to_premul_linear()),
                        (1.0, Srgb8::WHITE.to_premul_linear()),
                    ]
                });
            StyleFill::Gradient {
                stops,
                kind: parse_desc_grad_kind(d.get_enum_val("Type")),
                angle_deg: d.get_f64("Angl", 90.0) as f32,
                scale_pct: (d.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
                reverse: d.get_bool("Rvrs", false),
                offset_pct: parse_offset_pnt(d),
            }
        }
        _ => {
            let col = d
                .get_objc("Clr ")
                .map(parse_desc_color)
                .unwrap_or_else(|| Srgb8([255, 0, 0, 255]).to_premul_linear());
            StyleFill::Solid(col)
        }
    };
    Some(StrokeStyle {
        enabled,
        position,
        blend_mode,
        opacity,
        size,
        fill,
    })
}

/// Parse modern Photoshop 6.0–CC `"lfx2"` / `"lfxs"` Object-Based Layer Effects block (`oe_version: u32`, `desc_version: u32`, `ActionDescriptor`).
pub fn parse_lfx2_block(buf: &[u8]) -> Result<LayerStyles, String> {
    parse_lfx2_block_endian(buf, false)
}

pub fn parse_lfx2_block_endian(buf: &[u8], ibm_pc: bool) -> Result<LayerStyles, String> {
    if buf.len() < 8 {
        return Err("lfx2 block shorter than 8-byte header".to_string());
    }
    let (root, _) = decode_action_descriptor_endian(&buf[8..], ibm_pc)?;

    let mut styles = LayerStyles {
        enabled: root.get_bool("masterFXSwitch", true),
        scale_pct: (root.get_f64("Scl ", 100.0) as f32).max(1.0),
        ..Default::default()
    };

    for (key, val) in &root.items {
        match (key.as_str(), val) {
            // Multi-instance lists (`dropShadowMulti`, `innerShadowMulti`, `solidFillMulti`, `gradientFillMulti`, `frameFXMulti`)
            ("dropShadowMulti", DescValue::VlLs(list)) => {
                styles.drop_shadows.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                            styles.drop_shadows.push(sh);
                        }
                    }
                }
            }
            ("DrSh", DescValue::Objc(d)) if styles.drop_shadows.is_empty() => {
                if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                    styles.drop_shadows.push(sh);
                }
            }
            ("innerShadowMulti", DescValue::VlLs(list)) => {
                styles.inner_shadows.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                            styles.inner_shadows.push(sh);
                        }
                    }
                }
            }
            ("IrSh", DescValue::Objc(d)) if styles.inner_shadows.is_empty() => {
                if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                    styles.inner_shadows.push(sh);
                }
            }
            ("OrGl", DescValue::Objc(d)) => {
                styles.outer_glow = parse_glow_desc(d, false);
            }
            ("IrGl", DescValue::Objc(d)) => {
                styles.inner_glow = parse_glow_desc(d, true);
            }
            ("ebbl", DescValue::Objc(d)) => {
                styles.bevel_emboss = parse_bevel_desc(d);
            }
            ("ChFX", DescValue::Objc(d)) => {
                styles.satin = parse_satin_desc(d);
            }
            ("solidFillMulti", DescValue::VlLs(list)) => {
                styles.color_overlays.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(co) = parse_solid_fill_desc(d) {
                            styles.color_overlays.push(co);
                        }
                    }
                }
            }
            ("SoFi", DescValue::Objc(d)) if styles.color_overlays.is_empty() => {
                if let Some(co) = parse_solid_fill_desc(d) {
                    styles.color_overlays.push(co);
                }
            }
            ("gradientFillMulti", DescValue::VlLs(list)) => {
                styles.gradient_overlays.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(go) = parse_gradient_overlay_desc(d) {
                            styles.gradient_overlays.push(go);
                        }
                    }
                }
            }
            ("GrFl", DescValue::Objc(d)) if styles.gradient_overlays.is_empty() => {
                if let Some(go) = parse_gradient_overlay_desc(d) {
                    styles.gradient_overlays.push(go);
                }
            }
            ("frameFXMulti", DescValue::VlLs(list)) => {
                styles.strokes.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(st) = parse_stroke_desc(d) {
                            styles.strokes.push(st);
                        }
                    }
                }
            }
            ("FrFX", DescValue::Objc(d)) if styles.strokes.is_empty() => {
                if let Some(st) = parse_stroke_desc(d) {
                    styles.strokes.push(st);
                }
            }
            // Fallback: inspect `class_id` directly (`add_layer_effects` in GIMP `psd-load.c`)
            (_, DescValue::Objc(d)) => match d.class_id.as_str() {
                "DrSh" if styles.drop_shadows.is_empty() => {
                    if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                        styles.drop_shadows.push(sh);
                    }
                }
                "IrSh" if styles.inner_shadows.is_empty() => {
                    if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                        styles.inner_shadows.push(sh);
                    }
                }
                "SoFi" if styles.color_overlays.is_empty() => {
                    if let Some(co) = parse_solid_fill_desc(d) {
                        styles.color_overlays.push(co);
                    }
                }
                "GrFl" if styles.gradient_overlays.is_empty() => {
                    if let Some(go) = parse_gradient_overlay_desc(d) {
                        styles.gradient_overlays.push(go);
                    }
                }
                "FrFX" if styles.strokes.is_empty() => {
                    if let Some(st) = parse_stroke_desc(d) {
                        styles.strokes.push(st);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    Ok(styles)
}

fn encode_shadow_desc(class_id: &str, sh: &ShadowStyle, is_drop: bool) -> ActionDescriptor {
    let mut d = ActionDescriptor::new(class_id);
    d.push("enab", DescValue::Bool(sh.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(sh.blend_mode).to_string(),
        },
    );
    d.push("Clr ", DescValue::Objc(encode_desc_color(sh.color)));
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(sh.opacity * 100.0),
        },
    );
    d.push("uglg", DescValue::Bool(sh.use_global_light));
    d.push(
        "lagl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(sh.angle_deg),
        },
    );
    d.push(
        "Dstn",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(sh.distance),
        },
    );
    d.push(
        "Ckmt",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(sh.spread * 100.0),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(sh.size),
        },
    );
    d.push(
        "Nose",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(sh.noise * 100.0),
        },
    );
    if is_drop {
        d.push("layerConceals", DescValue::Bool(sh.layer_knock_out));
    }
    d
}

fn encode_glow_desc(class_id: &str, g: &GlowStyle, is_inner: bool) -> ActionDescriptor {
    let mut d = ActionDescriptor::new(class_id);
    d.push("enab", DescValue::Bool(g.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(g.blend_mode).to_string(),
        },
    );
    match &g.fill {
        StyleFill::Solid(col) => {
            d.push("Clr ", DescValue::Objc(encode_desc_color(*col)));
        }
        StyleFill::Gradient { stops, .. } => {
            d.push("Grad", DescValue::Objc(encode_desc_gradient(stops)));
        }
    }
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.opacity * 100.0),
        },
    );
    if is_inner {
        d.push(
            "glwS",
            DescValue::Enum {
                type_id: "IGSr".to_string(),
                value: if g.source_center { "SrcC" } else { "SrcE" }.to_string(),
            },
        );
    }
    d.push(
        "Ckmt",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(g.spread * 100.0),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(g.size),
        },
    );
    d.push(
        "Inpr",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.range * 100.0),
        },
    );
    d
}

fn encode_bevel_desc(b: &BevelStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("ebbl");
    d.push("enab", DescValue::Bool(b.enabled));
    d.push("present", DescValue::Bool(true));
    let style_s = match b.kind {
        BevelKind::OuterBevel => "OtrB",
        BevelKind::InnerBevel => "InrB",
        BevelKind::Emboss => "Embs",
        BevelKind::PillowEmboss => "PlEb",
    };
    d.push(
        "bvlS",
        DescValue::Enum {
            type_id: "BESl".to_string(),
            value: style_s.to_string(),
        },
    );
    d.push(
        "bvlD",
        DescValue::Enum {
            type_id: "BESs".to_string(),
            value: if b.direction_up { "In  " } else { "Out " }.to_string(),
        },
    );
    d.push(
        "srgR",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(b.depth_pct),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(b.size),
        },
    );
    d.push(
        "Sftn",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(b.soften),
        },
    );
    d.push("uglg", DescValue::Bool(b.use_global_light));
    d.push(
        "lagl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(b.angle_deg),
        },
    );
    d.push(
        "Lald",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(b.altitude_deg),
        },
    );
    d.push(
        "hglM",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(b.highlight_mode).to_string(),
        },
    );
    d.push("hglC", DescValue::Objc(encode_desc_color(b.highlight_color)));
    d.push(
        "hglO",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(b.highlight_opacity * 100.0),
        },
    );
    d.push(
        "sdwM",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(b.shadow_mode).to_string(),
        },
    );
    d.push("sdwC", DescValue::Objc(encode_desc_color(b.shadow_color)));
    d.push(
        "sdwO",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(b.shadow_opacity * 100.0),
        },
    );
    d
}

fn encode_satin_desc(s: &SatinStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("ChFX");
    d.push("enab", DescValue::Bool(s.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(s.blend_mode).to_string(),
        },
    );
    d.push("Clr ", DescValue::Objc(encode_desc_color(s.color)));
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(s.opacity * 100.0),
        },
    );
    d.push(
        "lagl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(s.angle_deg),
        },
    );
    d.push(
        "Dstn",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(s.distance),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(s.size),
        },
    );
    d.push("Invr", DescValue::Bool(s.invert));
    d
}

fn encode_solid_fill_desc(c: &ColorOverlayStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("SoFi");
    d.push("enab", DescValue::Bool(c.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(c.blend_mode).to_string(),
        },
    );
    d.push("Clr ", DescValue::Objc(encode_desc_color(c.color)));
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(c.opacity * 100.0),
        },
    );
    d
}

fn encode_offset_pnt(offset_pct: (f32, f32)) -> ActionDescriptor {
    let mut p = ActionDescriptor::new("Pnt ");
    p.push(
        "Hrzn",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(offset_pct.0),
        },
    );
    p.push(
        "Vrtc",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(offset_pct.1),
        },
    );
    p
}

fn encode_gradient_overlay_desc(g: &GradientOverlayStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("GrFl");
    d.push("enab", DescValue::Bool(g.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(g.blend_mode).to_string(),
        },
    );
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.opacity * 100.0),
        },
    );
    d.push("Grad", DescValue::Objc(encode_desc_gradient(&g.stops)));
    d.push(
        "Angl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(g.angle_deg),
        },
    );
    d.push(
        "Type",
        DescValue::Enum {
            type_id: "GrdT".to_string(),
            value: grad_kind_to_desc_enum(g.kind).to_string(),
        },
    );
    d.push("Rvrs", DescValue::Bool(g.reverse));
    d.push(
        "Scl ",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.scale_pct),
        },
    );
    d.push("Ofst", DescValue::Objc(encode_offset_pnt(g.offset_pct)));
    d
}

fn encode_stroke_desc(s: &StrokeStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("FrFX");
    d.push("enab", DescValue::Bool(s.enabled));
    d.push("present", DescValue::Bool(true));
    let pos_s = match s.position {
        StrokePosition::Outside => "OutF",
        StrokePosition::Inside => "InsF",
        StrokePosition::Center => "CtrF",
    };
    d.push(
        "Styl",
        DescValue::Enum {
            type_id: "FStl".to_string(),
            value: pos_s.to_string(),
        },
    );
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(s.blend_mode).to_string(),
        },
    );
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(s.opacity * 100.0),
        },
    );
    d.push(
        "Sz  ",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(s.size),
        },
    );
    match &s.fill {
        StyleFill::Solid(col) => {
            d.push(
                "PntT",
                DescValue::Enum {
                    type_id: "FrFl".to_string(),
                    value: "SClr".to_string(),
                },
            );
            d.push("Clr ", DescValue::Objc(encode_desc_color(*col)));
        }
        StyleFill::Gradient {
            stops,
            kind,
            angle_deg,
            scale_pct,
            reverse,
            offset_pct,
        } => {
            d.push(
                "PntT",
                DescValue::Enum {
                    type_id: "FrFl".to_string(),
                    value: "GrFl".to_string(),
                },
            );
            d.push("Grad", DescValue::Objc(encode_desc_gradient(stops)));
            d.push(
                "Angl",
                DescValue::UntF {
                    unit: *b"#Ang",
                    val: f64::from(*angle_deg),
                },
            );
            d.push(
                "Type",
                DescValue::Enum {
                    type_id: "GrdT".to_string(),
                    value: grad_kind_to_desc_enum(*kind).to_string(),
                },
            );
            d.push("Rvrs", DescValue::Bool(*reverse));
            d.push(
                "Scl ",
                DescValue::UntF {
                    unit: *b"#Prc",
                    val: f64::from(*scale_pct),
                },
            );
            d.push("Ofst", DescValue::Objc(encode_offset_pnt(*offset_pct)));
        }
    }
    d
}

/// Encode `LayerStyles` into a canonical Photoshop `"lfx2"` payload (`oe_version = 0`, `desc_version = 16`, `ActionDescriptor`).
/// Writes both single-effect keys (`DrSh`, `IrSh`, `SoFi`, `GrFl`, `FrFX`) AND Photoshop CC `*Multi` lists when `len > 1`!
pub fn encode_lfx2_payload(styles: &LayerStyles) -> Vec<u8> {
    let mut root = ActionDescriptor::new("null");
    root.push(
        "Scl ",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(styles.scale_pct),
        },
    );
    root.push("masterFXSwitch", DescValue::Bool(styles.enabled));

    if let Some(first) = styles.drop_shadows.first() {
        root.push("DrSh", DescValue::Objc(encode_shadow_desc("DrSh", first, true)));
        if styles.drop_shadows.len() > 1 {
            let list = styles
                .drop_shadows
                .iter()
                .map(|s| DescValue::Objc(encode_shadow_desc("DrSh", s, true)))
                .collect();
            root.push("dropShadowMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.inner_shadows.first() {
        root.push("IrSh", DescValue::Objc(encode_shadow_desc("IrSh", first, false)));
        if styles.inner_shadows.len() > 1 {
            let list = styles
                .inner_shadows
                .iter()
                .map(|s| DescValue::Objc(encode_shadow_desc("IrSh", s, false)))
                .collect();
            root.push("innerShadowMulti", DescValue::VlLs(list));
        }
    }

    if let Some(ref og) = styles.outer_glow {
        root.push("OrGl", DescValue::Objc(encode_glow_desc("OrGl", og, false)));
    }
    if let Some(ref ig) = styles.inner_glow {
        root.push("IrGl", DescValue::Objc(encode_glow_desc("IrGl", ig, true)));
    }
    if let Some(ref bv) = styles.bevel_emboss {
        root.push("ebbl", DescValue::Objc(encode_bevel_desc(bv)));
    }
    if let Some(ref sa) = styles.satin {
        root.push("ChFX", DescValue::Objc(encode_satin_desc(sa)));
    }

    if let Some(first) = styles.color_overlays.first() {
        root.push("SoFi", DescValue::Objc(encode_solid_fill_desc(first)));
        if styles.color_overlays.len() > 1 {
            let list = styles
                .color_overlays
                .iter()
                .map(|c| DescValue::Objc(encode_solid_fill_desc(c)))
                .collect();
            root.push("solidFillMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.gradient_overlays.first() {
        root.push("GrFl", DescValue::Objc(encode_gradient_overlay_desc(first)));
        if styles.gradient_overlays.len() > 1 {
            let list = styles
                .gradient_overlays
                .iter()
                .map(|g| DescValue::Objc(encode_gradient_overlay_desc(g)))
                .collect();
            root.push("gradientFillMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.strokes.first() {
        root.push("FrFX", DescValue::Objc(encode_stroke_desc(first)));
        if styles.strokes.len() > 1 {
            let list = styles
                .strokes
                .iter()
                .map(|s| DescValue::Objc(encode_stroke_desc(s)))
                .collect();
            root.push("frameFXMulti", DescValue::VlLs(list));
        }
    }

    let mut payload = Vec::new();
    payload.extend_from_slice(&0_u32.to_be_bytes()); // object_effects_version = 0
    payload.extend_from_slice(&16_u32.to_be_bytes()); // descriptor_version = 16
    payload.extend_from_slice(&encode_action_descriptor(&root));
    if payload.len() % 4 != 0 {
        let pad = 4 - (payload.len() % 4);
        payload.resize(payload.len() + pad, 0);
    }
    payload
}

// ============================================================================
// 5. PSD Fill Layers (`SoCo` Solid Color & `GdFl` Gradient Fill)
// ============================================================================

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

pub fn render_gradient_fill_surface(width: u32, height: u32, g: &GradientOverlayStyle) -> TileSurface {
    let w = width.max(1) as i32;
    let h = height.max(1) as i32;
    let mut surf = TileSurface::new(width.max(1), height.max(1));
    let bounds = [0.0_f32, 0.0, w as f32, h as f32];
    for y in 0..h {
        for x in 0..w {
            let px = sample_gradient_at(
                x as f32 + 0.5,
                y as f32 + 0.5,
                bounds,
                &g.stops,
                g.kind,
                g.angle_deg,
                g.scale_pct,
                g.reverse,
                g.offset_pct,
            );
            surf.set(x, y, px);
        }
    }
    surf
}

// ============================================================================
// 6. Exact $O(W \cdot H)$ Euclidean Distance Transform & Layer Style Renderer
// ============================================================================

const EDT_INF: f32 = 1.0e18;

/// 1D squared Euclidean Distance Transform via Felzenszwalb & Huttenlocher lower envelope of parabolas.
fn edt_1d(f: &[f32], n: usize, v: &mut [usize], z: &mut [f32], out: &mut [f32]) {
    if n == 0 {
        return;
    }
    let mut k = 0_usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let fq = f[q];
        if fq >= EDT_INF * 0.5 {
            continue;
        }
        let mut s;
        loop {
            let vk = v[k];
            let fvk = f[vk];
            if fvk >= EDT_INF * 0.5 {
                s = f32::NEG_INFINITY;
            } else {
                let q_f = q as f32;
                let vk_f = vk as f32;
                s = ((fq + q_f * q_f) - (fvk + vk_f * vk_f)) / (2.0 * (q_f - vk_f));
            }
            if s <= z[k] {
                if k == 0 {
                    break;
                }
                k -= 1;
            } else {
                break;
            }
        }
        if f[v[k]] < EDT_INF * 0.5 {
            k += 1;
        }
        v[k] = q;
        z[k] = s.max(z[k.saturating_sub(1)]);
        if k == 0 {
            z[0] = f32::NEG_INFINITY;
        }
        z[k + 1] = f32::INFINITY;
    }

    if f[v[0]] >= EDT_INF * 0.5 {
        for d in out.iter_mut().take(n) {
            *d = EDT_INF;
        }
        return;
    }

    let mut cur_k = 0_usize;
    for (q, d_out) in out.iter_mut().enumerate().take(n) {
        while z[cur_k + 1] < q as f32 {
            cur_k += 1;
        }
        let dx = q as f32 - v[cur_k] as f32;
        *d_out = dx * dx + f[v[cur_k]];
    }
}

/// Exact 2D Euclidean distance (`sqrt(d^2)`) to the nearest seed (`seed_cost[i] == 0.0`, non-seed `EDT_INF`, or sub-pixel seeded!).
fn edt_2d_sqrt(seed_cost: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut tmp = vec![EDT_INF; w * h];
    let max_dim = w.max(h);
    let mut v = vec![0_usize; max_dim + 1];
    let mut z = vec![0.0_f32; max_dim + 2];
    let mut line_in = vec![0.0_f32; max_dim];
    let mut line_out = vec![0.0_f32; max_dim];

    // Pass 1: columns
    for x in 0..w {
        for y in 0..h {
            line_in[y] = seed_cost[y * w + x];
        }
        edt_1d(&line_in[..h], h, &mut v, &mut z, &mut line_out[..h]);
        for y in 0..h {
            tmp[y * w + x] = line_out[y];
        }
    }

    // Pass 2: rows + sqrt
    let mut dist = vec![0.0_f32; w * h];
    for y in 0..h {
        let row = &tmp[y * w..(y + 1) * w];
        edt_1d(row, w, &mut v, &mut z, &mut line_out[..w]);
        for x in 0..w {
            let d2 = line_out[x];
            dist[y * w + x] = if d2 >= EDT_INF * 0.25 {
                1.0e6
            } else {
                d2.max(0.0).sqrt()
            };
        }
    }
    dist
}

/// Compute sub-pixel outward distance `d_out` (`0` inside shape, `>0` outside) and inward distance `d_in` (`0` outside, `>0` inside).
fn compute_signed_distances(alpha: &[f32], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let n = w * h;
    let mut seed_inside = vec![EDT_INF; n];
    let mut seed_outside = vec![EDT_INF; n];
    for i in 0..n {
        let a = alpha[i].clamp(0.0, 1.0);
        if a >= 0.5 {
            // Sub-pixel boundary offset `(0.5..1.0 -> 0.5..0.0)`
            let sub = (1.0 - a).max(0.0);
            seed_inside[i] = sub * sub;
        }
        if a <= 0.5 {
            let sub = a.max(0.0);
            seed_outside[i] = sub * sub;
        }
    }
    let mut d_out = edt_2d_sqrt(&seed_inside, w, h);
    let mut d_in = edt_2d_sqrt(&seed_outside, w, h);
    for i in 0..n {
        d_out[i] = if alpha[i] >= 0.5 { 0.0 } else { (d_out[i] - 0.5).max(0.0) };
        d_in[i] = if alpha[i] <= 0.5 { 0.0 } else { (d_in[i] - 0.5).max(0.0) };
    }
    (d_out, d_in)
}

/// Fast separable 2-pass Gaussian blur on a flat `f32` alpha buffer (`size` = Photoshop blur px, `sigma = size * 0.42`).
fn blur_scalar_buffer(src: &[f32], w: usize, h: usize, ps_size: f32) -> Vec<f32> {
    if ps_size <= 0.25 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let sigma = (ps_size * 0.45).max(0.35);
    let r = (sigma * 2.8).ceil() as isize;
    let klen = (2 * r + 1) as usize;
    let mut kernel = Vec::with_capacity(klen);
    let mut ksum = 0.0_f32;
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    for i in -r..=r {
        let wt = (-(i as f32 * i as f32) * inv_2s2).exp();
        kernel.push(wt);
        ksum += wt;
    }
    for wt in &mut kernel {
        *wt /= ksum;
    }

    let mut horiz = vec![0.0_f32; w * h];
    let w_i = w as isize;
    let h_i = h as isize;
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let mut acc = 0.0_f32;
            for (ki, &wt) in kernel.iter().enumerate() {
                let sx = x as isize + (ki as isize - r);
                if sx >= 0 && sx < w_i {
                    acc += src[row_off + sx as usize] * wt;
                }
            }
            horiz[row_off + x] = acc;
        }
    }

    let mut out = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0_f32;
            for (ki, &wt) in kernel.iter().enumerate() {
                let sy = y as isize + (ki as isize - r);
                if sy >= 0 && sy < h_i {
                    acc += horiz[(sy as usize) * w + x] * wt;
                }
            }
            out[y * w + x] = acc;
        }
    }
    out
}

fn eval_color_stops(stops: &[(f32, PremulRgba)], t: f32) -> PremulRgba {
    if stops.is_empty() {
        return PremulRgba::TRANSPARENT;
    }
    let tc = t.clamp(0.0, 1.0);
    if tc <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if tc >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if tc >= t0 && tc <= t1 {
            let span = (t1 - t0).max(1e-6);
            let u = (tc - t0) / span;
            let [r0, g0, b0, a0] = c0.to_perceptual_srgba();
            let [r1, g1, b1, a1] = c1.to_perceptual_srgba();
            return PremulRgba::from_perceptual_srgba(
                r0 + (r1 - r0) * u,
                g0 + (g1 - g0) * u,
                b0 + (b1 - b0) * u,
                a0 + (a1 - a0) * u,
            );
        }
    }
    last.1
}

#[allow(clippy::too_many_arguments)]
fn sample_gradient_at(
    px: f32,
    py: f32,
    bounds: [f32; 4], // [bx, by, bw, bh]
    stops: &[(f32, PremulRgba)],
    kind: StyleGradKind,
    angle_deg: f32,
    scale_pct: f32,
    reverse: bool,
    offset_pct: (f32, f32),
) -> PremulRgba {
    let bw = bounds[2].max(1.0);
    let bh = bounds[3].max(1.0);
    let cx = bounds[0] + bw * (0.5 + offset_pct.0 / 100.0);
    let cy = bounds[1] + bh * (0.5 + offset_pct.1 / 100.0);
    let scale = (scale_pct / 100.0).max(0.05);

    // Photoshop Gradient Angle: `90°` = bottom-to-top (`0.0` at bottom, `1.0` at top), `0°` = left-to-right
    let rad = angle_deg.to_radians();
    let dir_x = rad.cos();
    let dir_y = -rad.sin();
    let dx = px - cx;
    let dy = py - cy;

    let mut t = match kind {
        StyleGradKind::Linear => {
            let half_span = 0.5 * (bw * dir_x.abs() + bh * dir_y.abs()).max(1.0) * scale;
            ((dx * dir_x + dy * dir_y) / (2.0 * half_span)) + 0.5
        }
        StyleGradKind::Reflected => {
            let half_span = 0.5 * (bw * dir_x.abs() + bh * dir_y.abs()).max(1.0) * scale;
            ((dx * dir_x + dy * dir_y).abs() / half_span).clamp(0.0, 1.0)
        }
        StyleGradKind::Radial => {
            let r_max = 0.5 * (bw.hypot(bh) * std::f32::consts::FRAC_1_SQRT_2).max(1.0) * scale;
            (dx.hypot(dy) / r_max).clamp(0.0, 1.0)
        }
        StyleGradKind::Angle => {
            let a = (-dy).atan2(dx) - rad;
            a.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
        }
        StyleGradKind::Diamond => {
            let rx = dx * dir_x + dy * dir_y;
            let ry = -dx * dir_y + dy * dir_x;
            let half_span = 0.5 * bw.min(bh).max(1.0) * scale;
            ((rx.abs() + ry.abs()) / half_span).clamp(0.0, 1.0)
        }
    };
    t = t.clamp(0.0, 1.0);
    if reverse {
        t = 1.0 - t;
    }
    eval_color_stops(stops, t)
}

fn sample_style_fill(fill: &StyleFill, px: f32, py: f32, bounds: [f32; 4], glow_t: f32) -> PremulRgba {
    match fill {
        StyleFill::Solid(c) => *c,
        StyleFill::Gradient {
            stops,
            kind,
            angle_deg,
            scale_pct,
            reverse,
            offset_pct,
        } => {
            if glow_t >= 0.0 {
                // For Glows, gradient maps along `glow_t` (`0.0` at edge/outer -> `1.0` at core)
                let t = if *reverse { 1.0 - glow_t } else { glow_t };
                eval_color_stops(stops, t)
            } else {
                sample_gradient_at(px, py, bounds, stops, *kind, *angle_deg, *scale_pct, *reverse, *offset_pct)
            }
        }
    }
}

/// Composite a `Layer` (with `fill_opacity` + `LayerStyles`) onto `dst` at `(base_x, base_y)` in Photoshop's exact stacking order!
#[allow(clippy::too_many_arguments)]
pub fn composite_styled_layer_onto(
    dst: &mut TileSurface,
    base_surf: &TileSurface,
    clipped_interior_override: Option<&TileSurface>,
    base_x: i32,
    base_y: i32,
    fill_opacity: f32,
    layer_opacity: f32,
    layer_blend: BlendMode,
    styles: &LayerStyles,
    global_light_angle: f32,
    global_light_altitude: f32,
) {
    let master_op = layer_opacity.clamp(0.0, 1.0);
    if master_op <= 1e-6 {
        return;
    }

    let Some([cbx, cby, cbw, cbh]) = base_surf.content_bbox(0.002) else {
        return;
    };

    let [pad_l, pad_t, pad_r, pad_b] = styles.outer_bounds_margin(global_light_angle);
    let wx0 = cbx - pad_l - 2;
    let wy0 = cby - pad_t - 2;
    let ww = (cbw + pad_l + pad_r + 4).max(1) as usize;
    let wh = (cbh + pad_t + pad_b + 4).max(1) as usize;
    let sil_bounds = [
        (cbx - wx0) as f32,
        (cby - wy0) as f32,
        cbw.max(1) as f32,
        cbh.max(1) as f32,
    ];

    // 1. Extract base silhouette alpha `base_alpha` inside working window `(wx0, wy0, ww, wh)`
    let mut base_alpha = vec![0.0_f32; ww * wh];
    for wy in 0..wh {
        let sy = wy0 + wy as i32;
        for wx in 0..ww {
            let sx = wx0 + wx as i32;
            base_alpha[wy * ww + wx] = base_surf.get(sx, sy).0[3].clamp(0.0, 1.0);
        }
    }

    let need_edt = styles.enabled
        && (styles.drop_shadows.iter().any(|s| s.enabled && s.spread > 0.005)
            || styles.inner_shadows.iter().any(|s| s.enabled && s.spread > 0.005)
            || styles.outer_glow.as_ref().is_some_and(|g| g.enabled)
            || styles.inner_glow.as_ref().is_some_and(|g| g.enabled)
            || styles.bevel_emboss.as_ref().is_some_and(|b| b.enabled)
            || styles.strokes.iter().any(|s| s.enabled && s.size > 0.0));

    let (d_out, d_in) = if need_edt {
        compute_signed_distances(&base_alpha, ww, wh)
    } else {
        (Vec::new(), Vec::new())
    };

    // Helper closure to blend a working-window pixel `(wx, wy)` directly onto `dst`
    let dst_ox = base_x + wx0;
    let dst_oy = base_y + wy0;

    // ------------------------------------------------------------------------
    // Stage A: Underlay Effects (Drop Shadows -> Outer Glow -> Outer Bevel)
    // ------------------------------------------------------------------------
    if styles.enabled {
        // A1. Drop Shadows (back-to-front: reverse of Photoshop CC list so index `0` is top-most!)
        for ds in styles.drop_shadows.iter().rev() {
            if !ds.enabled || ds.opacity <= 1e-4 {
                continue;
            }
            let ang = if ds.use_global_light { global_light_angle } else { ds.angle_deg };
            let (dx, dy) = ps_light_offset(ang, ds.distance);
            let spread_px = ds.spread * ds.size;
            let blur_px = ds.size * (1.0 - ds.spread * 0.85);

            let expanded: Vec<f32> = if spread_px > 0.1 && !d_out.is_empty() {
                (0..ww * wh)
                    .map(|i| {
                        if base_alpha[i] >= 0.999 {
                            1.0
                        } else {
                            (1.0 - (d_out[i] - spread_px)).clamp(0.0, 1.0).max(base_alpha[i])
                        }
                    })
                    .collect()
            } else {
                base_alpha.clone()
            };
            let blurred = blur_scalar_buffer(&expanded, ww, wh, blur_px);

            let isx = dx.round() as isize;
            let isy = dy.round() as isize;
            let eff_op = (ds.opacity * master_op).clamp(0.0, 1.0);
            let [cr, cg, cb, ca] = ds.color.to_straight_linear();

            for wy in 0..wh {
                let gy = dst_oy + wy as i32;
                if gy < 0 || gy >= dst.height as i32 {
                    continue;
                }
                let src_y = wy as isize - isy;
                if src_y < 0 || src_y >= wh as isize {
                    continue;
                }
                for wx in 0..ww {
                    let gx = dst_ox + wx as i32;
                    if gx < 0 || gx >= dst.width as i32 {
                        continue;
                    }
                    let src_x = wx as isize - isx;
                    if src_x < 0 || src_x >= ww as isize {
                        continue;
                    }
                    let mut sa = blurred[(src_y as usize) * ww + (src_x as usize)];
                    if ds.layer_knock_out {
                        sa *= 1.0 - base_alpha[wy * ww + wx];
                    }
                    let final_a = (sa * eff_op * ca).clamp(0.0, 1.0);
                    if final_a > 1e-5 {
                        let px = PremulRgba::from_straight_linear(cr, cg, cb, final_a);
                        dst.blend_pixel(gx, gy, px, ds.blend_mode);
                    }
                }
            }
        }

        // A2. Outer Glow
        if let Some(ref og) = styles.outer_glow {
            if og.enabled && og.opacity > 1e-4 && !d_out.is_empty() {
                let spread_px = og.spread * og.size;
                let blur_px = og.size * (1.0 - og.spread * 0.75);
                let expanded: Vec<f32> = (0..ww * wh)
                    .map(|i| (1.0 - (d_out[i] - spread_px)).clamp(0.0, 1.0).max(base_alpha[i]))
                    .collect();
                let blurred = blur_scalar_buffer(&expanded, ww, wh, blur_px.max(0.8));
                let inv_range = 1.0 / og.range.max(0.05);
                let eff_op = (og.opacity * master_op).clamp(0.0, 1.0);

                for wy in 0..wh {
                    let gy = dst_oy + wy as i32;
                    if gy < 0 || gy >= dst.height as i32 {
                        continue;
                    }
                    for wx in 0..ww {
                        let gx = dst_ox + wx as i32;
                        if gx < 0 || gx >= dst.width as i32 {
                            continue;
                        }
                        let idx = wy * ww + wx;
                        let knock = 1.0 - base_alpha[idx];
                        if knock <= 1e-5 {
                            continue;
                        }
                        let ramp = (blurred[idx] * inv_range).clamp(0.0, 1.0);
                        if ramp <= 1e-5 {
                            continue;
                        }
                        let col = sample_style_fill(&og.fill, wx as f32 + 0.5, wy as f32 + 0.5, sil_bounds, ramp);
                        let [cr, cg, cb, ca] = col.to_straight_linear();
                        let final_a = (ramp * knock * eff_op * ca).clamp(0.0, 1.0);
                        if final_a > 1e-5 {
                            dst.blend_pixel(
                                gx,
                                gy,
                                PremulRgba::from_straight_linear(cr, cg, cb, final_a),
                                og.blend_mode,
                            );
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Precompute Bevel & Emboss lighting map if enabled
    // ------------------------------------------------------------------------
    let bevel_maps = if styles.enabled {
        styles.bevel_emboss.as_ref().filter(|b| b.enabled && !d_in.is_empty()).map(|bv| {
            compute_bevel_shading(bv, &base_alpha, &d_out, &d_in, ww, wh, global_light_angle, global_light_altitude)
        })
    } else {
        None
    };

    // A3. Outer portion of Bevel (`OuterBevel`, `Emboss`, `PillowEmboss`)
    if let (Some(ref bv), Some((ref hi_map, ref sh_map))) = (&styles.bevel_emboss, &bevel_maps) {
        if matches!(bv.kind, BevelKind::OuterBevel | BevelKind::Emboss | BevelKind::PillowEmboss) {
            let [hr, hg, hb, ha] = bv.highlight_color.to_straight_linear();
            let [sr, sg, sb, sa] = bv.shadow_color.to_straight_linear();
            for wy in 0..wh {
                let gy = dst_oy + wy as i32;
                if gy < 0 || gy >= dst.height as i32 {
                    continue;
                }
                for wx in 0..ww {
                    let gx = dst_ox + wx as i32;
                    if gx < 0 || gx >= dst.width as i32 {
                        continue;
                    }
                    let idx = wy * ww + wx;
                    let knock = 1.0 - base_alpha[idx];
                    if knock <= 1e-5 {
                        continue;
                    }
                    let h_amt = hi_map[idx] * knock * bv.highlight_opacity * master_op * ha;
                    if h_amt > 1e-5 {
                        dst.blend_pixel(gx, gy, PremulRgba::from_straight_linear(hr, hg, hb, h_amt), bv.highlight_mode);
                    }
                    let s_amt = sh_map[idx] * knock * bv.shadow_opacity * master_op * sa;
                    if s_amt > 1e-5 {
                        dst.blend_pixel(gx, gy, PremulRgba::from_straight_linear(sr, sg, sb, s_amt), bv.shadow_mode);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Stage B: Base Layer Fill (`fill_opacity`) + Interior Effects (clipped to `base_alpha`)
    // ------------------------------------------------------------------------
    let fill_op = fill_opacity.clamp(0.0, 1.0);
    let src_fill_surf = clipped_interior_override.unwrap_or(base_surf);
    let mut interior = vec![PremulRgba::TRANSPARENT; ww * wh];
    for wy in 0..wh {
        let sy = wy0 + wy as i32;
        for wx in 0..ww {
            let sx = wx0 + wx as i32;
            interior[wy * ww + wx] = src_fill_surf.get(sx, sy).scale_alpha(fill_op);
        }
    }

    if styles.enabled {
        // B1. Gradient Overlays (back-to-front)
        for go in styles.gradient_overlays.iter().rev() {
            if !go.enabled || go.opacity <= 1e-4 {
                continue;
            }
            let op = go.opacity.clamp(0.0, 1.0);
            for wy in 0..wh {
                for wx in 0..ww {
                    let idx = wy * ww + wx;
                    let ba = base_alpha[idx];
                    if ba <= 1e-5 {
                        continue;
                    }
                    let gcol = sample_gradient_at(
                        wx as f32 + 0.5,
                        wy as f32 + 0.5,
                        sil_bounds,
                        &go.stops,
                        go.kind,
                        go.angle_deg,
                        go.scale_pct,
                        go.reverse,
                        go.offset_pct,
                    )
                    .scale_alpha(op * ba);
                    interior[idx] = blend_clipped_to_alpha(interior[idx], gcol, go.blend_mode, ba);
                }
            }
        }

        // B2. Color Overlays (back-to-front)
        for co in styles.color_overlays.iter().rev() {
            if !co.enabled || co.opacity <= 1e-4 {
                continue;
            }
            let op = co.opacity.clamp(0.0, 1.0);
            for idx in 0..ww * wh {
                let ba = base_alpha[idx];
                if ba <= 1e-5 {
                    continue;
                }
                let ccol = co.color.scale_alpha(op * ba);
                interior[idx] = blend_clipped_to_alpha(interior[idx], ccol, co.blend_mode, ba);
            }
        }

        // B3. Satin (`ChFX`: dual opposite-offset difference + blur)
        if let Some(ref sa) = styles.satin {
            if sa.enabled && sa.opacity > 1e-4 {
                let blurred_sil = blur_scalar_buffer(&base_alpha, ww, wh, sa.size.max(0.5));
                let (dx, dy) = ps_light_offset(sa.angle_deg, sa.distance);
                let ox = dx.round() as isize;
                let oy = dy.round() as isize;
                let op = sa.opacity.clamp(0.0, 1.0);
                for wy in 0..wh {
                    for wx in 0..ww {
                        let idx = wy * ww + wx;
                        let ba = base_alpha[idx];
                        if ba <= 1e-5 {
                            continue;
                        }
                        let a1 = sample_clamped(&blurred_sil, ww, wh, wx as isize + ox, wy as isize + oy);
                        let a2 = sample_clamped(&blurred_sil, ww, wh, wx as isize - ox, wy as isize - oy);
                        let mut diff = (a1 - a2).abs();
                        if sa.invert {
                            diff = 1.0 - diff;
                        }
                        let scol = sa.color.scale_alpha(diff * op * ba);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], scol, sa.blend_mode, ba);
                    }
                }
            }
        }

        // B4. Inner Glow (`SrcE` edge vs `SrcC` center)
        if let Some(ref ig) = styles.inner_glow {
            if ig.enabled && ig.opacity > 1e-4 && !d_in.is_empty() {
                let choke_px = ig.spread * ig.size;
                let blur_px = ig.size * (1.0 - ig.spread * 0.75);
                let edge_seed: Vec<f32> = (0..ww * wh)
                    .map(|i| {
                        if base_alpha[i] <= 0.001 {
                            1.0
                        } else {
                            (1.0 - (d_in[i] - choke_px)).clamp(0.0, 1.0)
                        }
                    })
                    .collect();
                let blurred = blur_scalar_buffer(&edge_seed, ww, wh, blur_px.max(0.6));
                let inv_range = 1.0 / ig.range.max(0.05);
                let op = ig.opacity.clamp(0.0, 1.0);

                for wy in 0..wh {
                    for wx in 0..ww {
                        let idx = wy * ww + wx;
                        let ba = base_alpha[idx];
                        if ba <= 1e-5 {
                            continue;
                        }
                        let mut ramp = (blurred[idx] * inv_range).clamp(0.0, 1.0);
                        if ig.source_center {
                            ramp = 1.0 - ramp;
                        }
                        if ramp <= 1e-5 {
                            continue;
                        }
                        let col = sample_style_fill(&ig.fill, wx as f32 + 0.5, wy as f32 + 0.5, sil_bounds, ramp)
                            .scale_alpha(ramp * op * ba);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], col, ig.blend_mode, ba);
                    }
                }
            }
        }

        // B5. Inner Shadows (back-to-front)
        for is in styles.inner_shadows.iter().rev() {
            if !is.enabled || is.opacity <= 1e-4 {
                continue;
            }
            let ang = if is.use_global_light { global_light_angle } else { is.angle_deg };
            let (dx, dy) = ps_light_offset(ang, is.distance);
            let isx = dx.round() as isize;
            let isy = dy.round() as isize;
            let choke_px = is.spread * is.size;
            let blur_px = is.size * (1.0 - is.spread * 0.85);

            // Shifted exterior mask `(1.0 - base_alpha)` moved by `(dx, dy)`
            let mut inv_shifted = vec![1.0_f32; ww * wh];
            for wy in 0..wh {
                let sy = wy as isize - isy;
                for wx in 0..ww {
                    let sx = wx as isize - isx;
                    if sx >= 0 && sx < ww as isize && sy >= 0 && sy < wh as isize {
                        inv_shifted[wy * ww + wx] = 1.0 - base_alpha[(sy as usize) * ww + (sx as usize)];
                    }
                }
            }
            if choke_px > 0.2 {
                let mut seed = vec![EDT_INF; ww * wh];
                for i in 0..ww * wh {
                    if inv_shifted[i] >= 0.5 {
                        let sub = (1.0 - inv_shifted[i]).max(0.0);
                        seed[i] = sub * sub;
                    }
                }
                let d_choke = edt_2d_sqrt(&seed, ww, wh);
                for i in 0..ww * wh {
                    inv_shifted[i] = (1.0 - (d_choke[i] - choke_px)).clamp(0.0, 1.0).max(inv_shifted[i]);
                }
            }
            let blurred = blur_scalar_buffer(&inv_shifted, ww, wh, blur_px);
            let op = is.opacity.clamp(0.0, 1.0);

            for idx in 0..ww * wh {
                let ba = base_alpha[idx];
                if ba <= 1e-5 {
                    continue;
                }
                let sa = (blurred[idx] * op * ba).clamp(0.0, 1.0);
                if sa > 1e-5 {
                    let scol = is.color.scale_alpha(sa);
                    interior[idx] = blend_clipped_to_alpha(interior[idx], scol, is.blend_mode, ba);
                }
            }
        }

        // B6. Inner Bevel / Emboss / Pillow Emboss interior shading
        if let (Some(ref bv), Some((ref hi_map, ref sh_map))) = (&styles.bevel_emboss, &bevel_maps) {
            if matches!(bv.kind, BevelKind::InnerBevel | BevelKind::Emboss | BevelKind::PillowEmboss) {
                for idx in 0..ww * wh {
                    let ba = base_alpha[idx];
                    if ba <= 1e-5 {
                        continue;
                    }
                    let h_amt = (hi_map[idx] * bv.highlight_opacity * ba).clamp(0.0, 1.0);
                    if h_amt > 1e-5 {
                        let hcol = bv.highlight_color.scale_alpha(h_amt);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], hcol, bv.highlight_mode, ba);
                    }
                    let s_amt = (sh_map[idx] * bv.shadow_opacity * ba).clamp(0.0, 1.0);
                    if s_amt > 1e-5 {
                        let scol = bv.shadow_color.scale_alpha(s_amt);
                        interior[idx] = blend_clipped_to_alpha(interior[idx], scol, bv.shadow_mode, ba);
                    }
                }
            }
        }
    }

    // Composite styled interior onto `dst` with `layer_blend` & `master_op`
    for wy in 0..wh {
        let gy = dst_oy + wy as i32;
        if gy < 0 || gy >= dst.height as i32 {
            continue;
        }
        for wx in 0..ww {
            let gx = dst_ox + wx as i32;
            if gx < 0 || gx >= dst.width as i32 {
                continue;
            }
            let px = interior[wy * ww + wx].scale_alpha(master_op);
            if px.0[3] > 1e-6 {
                dst.blend_pixel(gx, gy, px, layer_blend);
            }
        }
    }

    // ------------------------------------------------------------------------
    // Stage C: Strokes (`FrFX` / `frameFXMulti`: Outside, Inside, Center)
    // ------------------------------------------------------------------------
    if styles.enabled && !d_out.is_empty() {
        for st in styles.strokes.iter().rev() {
            if !st.enabled || st.opacity <= 1e-4 || st.size <= 0.0 {
                continue;
            }
            let eff_op = (st.opacity * master_op).clamp(0.0, 1.0);
            for wy in 0..wh {
                let gy = dst_oy + wy as i32;
                if gy < 0 || gy >= dst.height as i32 {
                    continue;
                }
                for wx in 0..ww {
                    let gx = dst_ox + wx as i32;
                    if gx < 0 || gx >= dst.width as i32 {
                        continue;
                    }
                    let idx = wy * ww + wx;
                    let ba = base_alpha[idx];
                    let cov = match st.position {
                        StrokePosition::Outside => {
                            let outer = (st.size + 0.5 - d_out[idx]).clamp(0.0, 1.0);
                            outer * (1.0 - ba)
                        }
                        StrokePosition::Inside => {
                            let inner = (st.size + 0.5 - d_in[idx]).clamp(0.0, 1.0);
                            inner * ba
                        }
                        StrokePosition::Center => {
                            let half = st.size * 0.5;
                            let sd = if ba >= 0.5 { d_in[idx] } else { d_out[idx] };
                            (half + 0.5 - sd).clamp(0.0, 1.0)
                        }
                    };
                    if cov <= 1e-5 {
                        continue;
                    }
                    let col = sample_style_fill(&st.fill, wx as f32 + 0.5, wy as f32 + 0.5, sil_bounds, -1.0);
                    let [cr, cg, cb, ca] = col.to_straight_linear();
                    let final_a = (cov * eff_op * ca).clamp(0.0, 1.0);
                    if final_a > 1e-5 {
                        dst.blend_pixel(
                            gx,
                            gy,
                            PremulRgba::from_straight_linear(cr, cg, cb, final_a),
                            st.blend_mode,
                        );
                    }
                }
            }
        }
    }
}

/// Bake a `Layer`'s `fill_opacity` + `LayerStyles` into a standalone `(TileSurface, dx, dy)` buffer.
pub fn render_styled_standalone(
    base_surf: &TileSurface,
    fill_opacity: f32,
    styles: &LayerStyles,
    global_light_angle: f32,
    global_light_altitude: f32,
) -> (TileSurface, i32, i32) {
    let [pad_l, pad_t, pad_r, pad_b] = styles.outer_bounds_margin(global_light_angle);
    let nw = (base_surf.width as i32 + pad_l + pad_r).max(1) as u32;
    let nh = (base_surf.height as i32 + pad_t + pad_b).max(1) as u32;
    let mut out = TileSurface::new(nw, nh);
    composite_styled_layer_onto(
        &mut out,
        base_surf,
        None,
        pad_l,
        pad_t,
        fill_opacity,
        1.0,
        BlendMode::Normal,
        styles,
        global_light_angle,
        global_light_altitude,
    );
    (out, -pad_l, -pad_t)
}

#[inline]
fn sample_clamped(buf: &[f32], w: usize, h: usize, x: isize, y: isize) -> f32 {
    if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
        0.0
    } else {
        buf[(y as usize) * w + (x as usize)]
    }
}

/// Blend `fx` onto `dst_px` inside a layer's interior (`base_alpha` ceiling).
/// Note that when `fill_opacity < 1.0`, `dst_px` may have lower alpha than `base_alpha`, so Porter-Duff Over/Blend
/// preserves `fx` opacity even on `fill_opacity = 0` glassmorphism layers!
#[inline]
fn blend_clipped_to_alpha(dst_px: PremulRgba, fx_px: PremulRgba, mode: BlendMode, base_alpha: f32) -> PremulRgba {
    if fx_px.0[3] <= 1e-6 {
        return dst_px;
    }
    let blended = if dst_px.0[3] <= 1e-5 {
        fx_px
    } else {
        mode.composite(fx_px, dst_px)
    };
    let [r, g, b, a] = blended.to_straight_linear();
    PremulRgba::from_straight_linear(r, g, b, a.min(base_alpha))
}

#[allow(clippy::too_many_arguments)]
fn compute_bevel_shading(
    bv: &BevelStyle,
    base_alpha: &[f32],
    d_out: &[f32],
    d_in: &[f32],
    w: usize,
    h: usize,
    global_light_angle: f32,
    global_light_altitude: f32,
) -> (Vec<f32>, Vec<f32>) {
    let sz = bv.size.max(1.0);
    let sign = if bv.direction_up { 1.0_f32 } else { -1.0_f32 };
    let depth_scale = (bv.depth_pct / 100.0).clamp(0.1, 10.0) * sz * 0.65 * sign;

    // Build smooth signed elevation map `elev` in `[-1, +1] * depth_scale`
    let mut elev = vec![0.0_f32; w * h];
    for i in 0..w * h {
        let h_norm = match bv.kind {
            BevelKind::InnerBevel => {
                if base_alpha[i] <= 0.01 {
                    0.0
                } else {
                    (d_in[i] / sz).clamp(0.0, 1.0)
                }
            }
            BevelKind::OuterBevel => {
                if base_alpha[i] >= 0.99 {
                    1.0
                } else {
                    1.0 - (d_out[i] / sz).clamp(0.0, 1.0)
                }
            }
            BevelKind::Emboss => {
                let half = (sz * 0.5).max(0.5);
                if base_alpha[i] >= 0.5 {
                    0.5 + 0.5 * (d_in[i] / half).clamp(0.0, 1.0)
                } else {
                    0.5 - 0.5 * (d_out[i] / half).clamp(0.0, 1.0)
                }
            }
            BevelKind::PillowEmboss => {
                let half = (sz * 0.5).max(0.5);
                if base_alpha[i] >= 0.5 {
                    let u = (d_in[i] / half).clamp(0.0, 1.0);
                    (u * std::f32::consts::PI).sin() * 0.5
                } else {
                    let u = (d_out[i] / half).clamp(0.0, 1.0);
                    -(u * std::f32::consts::PI).sin() * 0.5
                }
            }
        };
        elev[i] = h_norm * depth_scale;
    }

    // Smooth chisel ramp + `soften` radius
    let smooth_r = (bv.soften + (sz * 0.25).min(2.5)).max(0.6);
    let elev_smooth = blur_scalar_buffer(&elev, w, h, smooth_r);

    let ang = if bv.use_global_light { global_light_angle } else { bv.angle_deg };
    let alt = if bv.use_global_light && (bv.altitude_deg - 30.0).abs() < 1e-3 {
        global_light_altitude
    } else {
        bv.altitude_deg
    };
    let rad_a = ang.to_radians();
    let rad_alt = alt.clamp(5.0, 89.0).to_radians();
    // Unit 3D vector pointing toward light (`+X` right, `-Y` up in screen coordinates, `+Z` out of canvas)
    let lx = rad_a.cos() * rad_alt.cos();
    let ly = -rad_a.sin() * rad_alt.cos();
    let lz = rad_alt.sin();
    let ambient = lz;

    let mut hi_map = vec![0.0_f32; w * h];
    let mut sh_map = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            // Active bevel band check
            let in_band = match bv.kind {
                BevelKind::InnerBevel => base_alpha[idx] > 0.005 && d_in[idx] <= sz + bv.soften + 3.0,
                BevelKind::OuterBevel => d_out[idx] <= sz + bv.soften + 3.0,
                BevelKind::Emboss | BevelKind::PillowEmboss => {
                    d_in[idx] <= sz + bv.soften + 3.0 && d_out[idx] <= sz + bv.soften + 3.0
                }
            };
            if !in_band {
                continue;
            }
            let xm = sample_clamped(&elev_smooth, w, h, x as isize - 1, y as isize);
            let xp = sample_clamped(&elev_smooth, w, h, x as isize + 1, y as isize);
            let ym = sample_clamped(&elev_smooth, w, h, x as isize, y as isize - 1);
            let yp = sample_clamped(&elev_smooth, w, h, x as isize, y as isize + 1);
            let dz_dx = (xp - xm) * 0.5;
            let dz_dy = (yp - ym) * 0.5;
            let nx = -dz_dx;
            let ny = -dz_dy;
            let nz = 1.0_f32;
            let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            let ndotl = (nx * lx + ny * ly + nz * lz) * inv_len;
            let delta = ndotl - ambient;
            let scale = 1.0 / (1.0 - ambient).max(0.15);
            if delta > 0.0 {
                hi_map[idx] = (delta * scale).clamp(0.0, 1.0);
            } else {
                sh_map[idx] = (-delta * scale).clamp(0.0, 1.0);
            }
        }
    }

    (hi_map, sh_map)
}
