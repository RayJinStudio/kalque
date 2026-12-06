//! Binary Photoshop `ActionDescriptor` (`Version 16`) AST, Big/Little-Endian decoder & serializer
//! (powers `lfx2`, `SoCo`, `GdFl`, `PtFl`, `TySh`, `SoLd`, `lnk2`, `vscg`, `vstk`, and `1065` Layer Comps).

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

    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(DescValue::Text(s)) => Some(s.as_str()),
            Some(DescValue::Enum { value, .. }) => Some(value.as_str()),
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

pub(crate) struct DescCursor<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) ibm_pc: bool,
}

impl<'a> DescCursor<'a> {
    pub(crate) fn new(buf: &'a [u8], ibm_pc: bool) -> Self {
        Self { buf, pos: 0, ibm_pc }
    }

    pub(crate) fn read_slice(&mut self, n: usize) -> Result<&'a [u8], String> {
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

    pub(crate) fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_slice(1)?[0])
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(if self.ibm_pc {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(if self.ibm_pc {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    }

    pub(crate) fn read_i32(&mut self) -> Result<i32, String> {
        let s = self.read_slice(4)?;
        Ok(if self.ibm_pc {
            i32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            i32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    }

    pub(crate) fn read_i64(&mut self) -> Result<i64, String> {
        let s = self.read_slice(8)?;
        Ok(if self.ibm_pc {
            i64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        } else {
            i64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        })
    }

    pub(crate) fn read_f64(&mut self) -> Result<f64, String> {
        let s = self.read_slice(8)?;
        Ok(if self.ibm_pc {
            f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        } else {
            f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
        })
    }

    pub(crate) fn read_fourcc(&mut self) -> Result<[u8; 4], String> {
        let s = self.read_slice(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }

    /// UTF-16BE string (`u32` code-unit count + `count * 2` bytes; handles both `count == 0` and trailing `\0`).
    pub(crate) fn read_unicode_string(&mut self) -> Result<String, String> {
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
    pub(crate) fn read_key(&mut self) -> Result<String, String> {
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

    pub(crate) fn read_descriptor(&mut self, depth: usize) -> Result<ActionDescriptor, String> {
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

    pub(crate) fn read_reference(&mut self) -> Result<Vec<DescRefItem>, String> {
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

    pub(crate) fn read_value(&mut self, vtype: &[u8; 4], depth: usize) -> Result<DescValue, String> {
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

