//! 1:1 port of GIMP `app/text/gimpfont.c` & `gimpfont.h`:
//! Lightweight SFNT (`.ttf`/`.otf`/`.ttc`/`.otc`) table-header metadata parser,
//! `OS/2.ulUnicodeRange` + `cmap` primary script classifier (`gimp_font_get_sample_string`),
//! and 10-attribute weighted similarity matcher (`gimp_font_find_font`).

use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Primary writing system a font is designed for (mirrors `scripts[]` in GIMP `gimpfont.c` lines 1015–1279).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontScript {
    /// Chinese / CJK Unified Ideographs (`hani`, `OS/2` bit 59, sample `'永'`).
    Hani,
    /// Japanese Hiragana/Katakana + Kanji (`japa`, `OS/2` bit 49, sample `'あ'`).
    Japa,
    /// Korean Hangul (`hang`, `OS/2` bit 56, sample `'한'`).
    Hang,
    /// Cyrillic (`cyrl`, `OS/2` bit 9, sample `'А'`).
    Cyrl,
    /// Arabic (`arab`, `OS/2` bit 13, sample `'ا'`).
    Arab,
    /// Devanagari / Indic (`deva`, `OS/2` bit 15, sample `'अ'`).
    Deva,
    /// Basic Latin & Western European (`latn`, `OS/2` bit 0, sample `'A'`).
    Latn,
}

impl FontScript {
    pub fn is_cjk_family(self) -> bool {
        matches!(self, Self::Hani | Self::Japa | Self::Hang)
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Hani => "zh",
            Self::Japa => "ja",
            Self::Hang => "ko",
            Self::Cyrl => "cyrl",
            Self::Arab => "arab",
            Self::Deva => "deva",
            Self::Latn => "latin",
        }
    }
}

/// Font posture / slant (`OS/2.fsSelection` & `head.macStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSlant {
    Normal,
    Italic,
    Oblique,
}

impl FontSlant {
    pub fn is_italic(self) -> bool {
        !matches!(self, Self::Normal)
    }
}

/// Visual classification bucket for concise agent-oriented progressive disclosure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontCategory {
    CjkSans,
    CjkSerif,
    CjkScript,
    LatinSans,
    LatinSerif,
    Monospace,
}

impl FontCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::CjkSans => "CJK Sans",
            Self::CjkSerif => "CJK Serif",
            Self::CjkScript => "CJK Script",
            Self::LatinSans => "Latin Sans",
            Self::LatinSerif => "Latin Serif",
            Self::Monospace => "Monospace",
        }
    }
}

/// Lightweight font descriptor mirroring `struct _GimpFont` (`gimpfont.c` lines 86–111) without loading glyph outlines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GimpFont {
    pub lookup_name: String,
    pub fullname: String,
    pub family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub localized_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub localized_fullname: Option<String>,
    pub style: String,
    pub psname: String,
    pub file_path: String,
    pub index: u32,
    pub weight: u16,
    pub width: u16,
    pub slant: FontSlant,
    #[serde(default)]
    pub font_version: i32,
    pub primary_script: FontScript,
    pub covers_cjk: bool,
    pub is_monospace: bool,
    pub is_serif: bool,
    pub is_script_kai: bool,
    #[serde(default)]
    pub is_alias: bool,
}

impl GimpFont {
    pub fn category(&self) -> FontCategory {
        if self.is_monospace && !self.primary_script.is_cjk_family() {
            return FontCategory::Monospace;
        }
        if self.covers_cjk || self.primary_script.is_cjk_family() {
            if self.is_script_kai {
                FontCategory::CjkScript
            } else if self.is_serif {
                FontCategory::CjkSerif
            } else {
                FontCategory::CjkSans
            }
        } else if self.is_monospace {
            FontCategory::Monospace
        } else if self.is_serif {
            FontCategory::LatinSerif
        } else {
            FontCategory::LatinSans
        }
    }

    pub fn match_by_postscript_name(&self, psname: &str) -> bool {
        !self.psname.is_empty() && self.psname.eq_ignore_ascii_case(psname.trim())
    }

    pub fn match_by_lookup_name(&self, name: &str) -> bool {
        self.lookup_name.eq_ignore_ascii_case(name.trim())
    }

    /// Normalize font identifier (lowercase, stripping spaces, hyphens, and underscores) for resilient agent matching.
    pub fn normalize_key(s: &str) -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// 1:1 port of GIMP `gimp_font_find_font` (`gimpfont.c` lines 1509–1609) weighted similarity score.
    /// Returns `0` if none of the primary identity fields (`fullname`, `family`, `psname`) match (threshold < 5).
    #[allow(clippy::too_many_arguments)]
    pub fn similarity_score(
        &self,
        fullname: Option<&str>,
        family: Option<&str>,
        style: Option<&str>,
        psname: Option<&str>,
        index: Option<u32>,
        weight: u16,
        slant: FontSlant,
        width: u16,
    ) -> i32 {
        let mut score = 0_i32;

        if let Some(fn_q) = fullname.filter(|s| !s.is_empty()) {
            let nq = Self::normalize_key(fn_q);
            if Self::normalize_key(&self.fullname) == nq
                || self
                    .localized_fullname
                    .as_deref()
                    .is_some_and(|lf| Self::normalize_key(lf) == nq)
            {
                score += 5;
            }
        }
        if let Some(fam_q) = family.filter(|s| !s.is_empty()) {
            let nq = Self::normalize_key(fam_q);
            if Self::normalize_key(&self.family) == nq
                || self
                    .localized_family
                    .as_deref()
                    .is_some_and(|lf| Self::normalize_key(lf) == nq)
            {
                score += 5;
            }
        }
        if let Some(ps_q) = psname.filter(|s| !s.is_empty()) {
            if !self.psname.is_empty() && Self::normalize_key(&self.psname) == Self::normalize_key(ps_q) {
                score += 5;
            }
        }

        if score < 5 {
            return 0;
        }

        if let Some(st_q) = style.filter(|s| !s.is_empty()) {
            if self.style.eq_ignore_ascii_case(st_q) {
                score += 2;
            }
        }
        // Continuous weight closeness bonus (`0..=3` pts; exact weight match gives +3)
        let w_diff = (i32::from(self.weight) - i32::from(weight)).abs();
        if w_diff == 0 {
            score += 3;
        } else if w_diff <= 100 {
            score += 2;
        } else if w_diff <= 200 {
            score += 1;
        }

        if self.slant == slant {
            score += 2;
        } else if self.slant.is_italic() == slant.is_italic() {
            score += 1;
        }

        if self.width == width {
            score += 1;
        }
        if index.is_some_and(|idx| idx == self.index) {
            score += 1;
        }
        score
    }
}

/// Random-access reader trait so SFNT headers can be parsed from `std::fs::File` (seeking ~4 KB without reading 25 MB `.ttc` blobs) or `&[u8]`.
pub trait SfntSliceReader {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> bool;
}

impl SfntSliceReader for &[u8] {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
        let start = offset as usize;
        let Some(end) = start.checked_add(buf.len()) else {
            return false;
        };
        if end > self.len() {
            return false;
        }
        buf.copy_from_slice(&self[start..end]);
        true
    }
}

impl SfntSliceReader for std::fs::File {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
        self.seek(SeekFrom::Start(offset)).is_ok() && self.read_exact(buf).is_ok()
    }
}

/// Check supported font file extensions (`gimp_font_factory_is_font_file` in `gimpfontfactory.c` lines 506–535, restricted to SFNT).
pub fn is_sfnt_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "ttf" | "ttc" | "otf" | "otc"
    )
}

/// Check GIMP's 4-byte SFNT magic (`gimpfontfactory.c` lines 899–915).
pub fn is_valid_sfnt_magic(magic: [u8; 4]) -> bool {
    magic == [0x00, 0x01, 0x00, 0x00]
        || &magic == b"true"
        || &magic == b"typ1"
        || &magic == b"OTTO"
        || &magic == b"ttcf"
}

fn u16_be(b: &[u8], off: usize) -> u16 {
    b.get(off..off + 2)
        .and_then(|s| <[u8; 2]>::try_from(s).ok())
        .map_or(0, u16::from_be_bytes)
}

fn i16_be(b: &[u8], off: usize) -> i16 {
    b.get(off..off + 2)
        .and_then(|s| <[u8; 2]>::try_from(s).ok())
        .map_or(0, i16::from_be_bytes)
}

fn u32_be(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map_or(0, u32::from_be_bytes)
}

fn i32_be(b: &[u8], off: usize) -> i32 {
    b.get(off..off + 4)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map_or(0, i32::from_be_bytes)
}

/// Parse all faces in a `.ttf`/`.otf`/`.ttc`/`.otc` file on disk by seeking only header tables.
pub fn parse_sfnt_file_faces(path: &Path, lookup_counter: &mut usize) -> Vec<GimpFont> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let path_str = path.to_string_lossy().replace('\\', "/");
    parse_sfnt_reader_faces(&mut file, &path_str, lookup_counter)
}

/// Parse all faces from an in-memory `.ttf`/`.otf`/`.ttc` byte slice.
pub fn parse_sfnt_bytes_faces(mut bytes: &[u8], virtual_path: &str, lookup_counter: &mut usize) -> Vec<GimpFont> {
    parse_sfnt_reader_faces(&mut bytes, virtual_path, lookup_counter)
}

pub fn parse_sfnt_reader_faces<R: SfntSliceReader>(
    reader: &mut R,
    file_path: &str,
    lookup_counter: &mut usize,
) -> Vec<GimpFont> {
    let mut magic = [0_u8; 4];
    if !reader.read_exact_at(0, &mut magic) || !is_valid_sfnt_magic(magic) {
        return Vec::new();
    }

    let mut face_offsets: Vec<(u32, u64)> = Vec::new();
    if &magic == b"ttcf" {
        let mut ttc_hdr = [0_u8; 8];
        if !reader.read_exact_at(4, &mut ttc_hdr) {
            return Vec::new();
        }
        let num_fonts = u32_be(&ttc_hdr, 4).min(64);
        let mut offs_buf = vec![0_u8; (num_fonts as usize) * 4];
        if !reader.read_exact_at(12, &mut offs_buf) {
            return Vec::new();
        }
        for idx in 0..num_fonts {
            let off = u64::from(u32_be(&offs_buf, (idx as usize) * 4));
            face_offsets.push((idx, off));
        }
    } else {
        face_offsets.push((0, 0));
    }

    let mut out = Vec::with_capacity(face_offsets.len());
    for (face_idx, face_off) in face_offsets {
        if let Some(mut font) = parse_single_sfnt_face(reader, file_path, face_idx, face_off) {
            font.lookup_name = format!("gimpfont{}", *lookup_counter);
            *lookup_counter += 1;
            out.push(font);
        }
    }
    out
}

#[derive(Default)]
struct ParsedNames {
    family_en: String,
    pref_family_en: String,
    subfamily_en: String,
    pref_subfamily_en: String,
    fullname_en: String,
    psname: String,
    family_loc: String,
    pref_family_loc: String,
    fullname_loc: String,
    loc_is_zh_cn: bool,
}

fn parse_single_sfnt_face<R: SfntSliceReader>(
    reader: &mut R,
    file_path: &str,
    face_index: u32,
    face_off: u64,
) -> Option<GimpFont> {
    let mut dir_hdr = [0_u8; 12];
    if !reader.read_exact_at(face_off, &mut dir_hdr) {
        return None;
    }
    let sfnt_ver: [u8; 4] = [dir_hdr[0], dir_hdr[1], dir_hdr[2], dir_hdr[3]];
    if sfnt_ver != [0x00, 0x01, 0x00, 0x00]
        && &sfnt_ver != b"true"
        && &sfnt_ver != b"typ1"
        && &sfnt_ver != b"OTTO"
    {
        return None;
    }
    let num_tables = usize::from(u16_be(&dir_hdr, 4)).min(128);
    if num_tables == 0 {
        return None;
    }
    let mut records = vec![0_u8; num_tables * 16];
    if !reader.read_exact_at(face_off + 12, &mut records) {
        return None;
    }

    let mut name_rec: Option<(u64, usize)> = None;
    let mut os2_rec: Option<(u64, usize)> = None;
    let mut head_rec: Option<(u64, usize)> = None;
    let mut post_rec: Option<(u64, usize)> = None;
    let mut cmap_rec: Option<(u64, usize)> = None;

    for i in 0..num_tables {
        let base = i * 16;
        let tag = &records[base..base + 4];
        let off = u64::from(u32_be(&records, base + 8));
        let len = u32_be(&records, base + 12) as usize;
        match tag {
            b"name" => name_rec = Some((off, len)),
            b"OS/2" => os2_rec = Some((off, len)),
            b"head" => head_rec = Some((off, len)),
            b"post" => post_rec = Some((off, len)),
            b"cmap" => cmap_rec = Some((off, len)),
            _ => {}
        }
    }

    let (name_off, name_len) = name_rec?;
    let names = parse_name_table(reader, name_off, name_len.min(65536))?;

    let family = if !names.pref_family_en.is_empty() {
        names.pref_family_en
    } else if !names.family_en.is_empty() {
        names.family_en
    } else if !names.pref_family_loc.is_empty() {
        names.pref_family_loc.clone()
    } else {
        names.family_loc.clone()
    };
    if family.is_empty() || family.starts_with('.') {
        // Skip hidden system UI dot-fonts (e.g. `.SFNS-...` on macOS) or nameless faces
        return None;
    }

    let style = if !names.pref_subfamily_en.is_empty() {
        names.pref_subfamily_en
    } else if !names.subfamily_en.is_empty() {
        names.subfamily_en
    } else {
        "Regular".to_string()
    };

    let fullname = if !names.fullname_en.is_empty() {
        names.fullname_en
    } else if style.eq_ignore_ascii_case("regular") {
        family.clone()
    } else {
        format!("{family} {style}")
    };

    let raw_loc_fam = if !names.pref_family_loc.is_empty() && names.pref_family_loc != family {
        Some(names.pref_family_loc)
    } else if !names.family_loc.is_empty() && names.family_loc != family {
        Some(names.family_loc)
    } else {
        None
    };
    let localized_family = raw_loc_fam.filter(|s| !s.is_ascii());

    let localized_fullname = if !names.fullname_loc.is_empty() && names.fullname_loc != fullname {
        Some(names.fullname_loc)
    } else {
        None
    };

    // Parse `head`
    let mut font_version = 0_i32;
    let mut mac_style = 0_u16;
    if let Some((h_off, h_len)) = head_rec {
        if h_len >= 46 {
            let mut hbuf = [0_u8; 46];
            if reader.read_exact_at(h_off, &mut hbuf) {
                font_version = i32_be(&hbuf, 4);
                mac_style = u16_be(&hbuf, 44);
            }
        }
    }

    // Parse `OS/2`
    let mut weight = 400_u16;
    let mut width = 5_u16;
    let mut slant = if (mac_style & 0x02) != 0 {
        FontSlant::Italic
    } else {
        FontSlant::Normal
    };
    let mut unicode_ranges = [0_u32; 4];
    let mut is_monospace = false;
    let mut is_serif = false;
    let mut is_script_kai = false;

    if let Some((o_off, o_len)) = os2_rec {
        let read_n = o_len.min(78);
        if read_n >= 64 {
            let mut obuf = vec![0_u8; read_n];
            if reader.read_exact_at(o_off, &mut obuf) {
                let raw_w = u16_be(&obuf, 4);
                weight = if (1..=9).contains(&raw_w) {
                    raw_w * 100
                } else if (100..=950).contains(&raw_w) {
                    raw_w
                } else if (mac_style & 0x01) != 0 {
                    700
                } else {
                    400
                };
                let raw_wd = u16_be(&obuf, 6);
                if (1..=9).contains(&raw_wd) {
                    width = raw_wd;
                }
                let fam_class = (i16_be(&obuf, 30) >> 8) & 0xFF;
                if (1..=7).contains(&fam_class) {
                    is_serif = true;
                } else if fam_class == 10 {
                    is_script_kai = true;
                }
                let panose = &obuf[32..42];
                if panose[0] == 2 {
                    if (2..=10).contains(&panose[1]) {
                        is_serif = true;
                    }
                    if panose[3] == 9 {
                        is_monospace = true;
                    }
                } else if panose[0] == 3 {
                    is_script_kai = true;
                }
                unicode_ranges[0] = u32_be(&obuf, 42);
                unicode_ranges[1] = u32_be(&obuf, 46);
                unicode_ranges[2] = u32_be(&obuf, 50);
                unicode_ranges[3] = u32_be(&obuf, 54);

                let fs_sel = u16_be(&obuf, 62);
                if (fs_sel & (1 << 9)) != 0 {
                    slant = FontSlant::Oblique;
                } else if (fs_sel & 0x01) != 0 {
                    slant = FontSlant::Italic;
                }
            }
        }
    }

    // Parse `post` (`isFixedPitch` & `italicAngle`)
    if let Some((p_off, p_len)) = post_rec {
        if p_len >= 16 {
            let mut pbuf = [0_u8; 16];
            if reader.read_exact_at(p_off, &mut pbuf) {
                if u32_be(&pbuf, 12) != 0 {
                    is_monospace = true;
                }
                if slant == FontSlant::Normal && i32_be(&pbuf, 4) != 0 {
                    slant = FontSlant::Italic;
                }
            }
        }
    }

    // Infer style weight/slant overrides when variable/static fonts omit OS/2 flags
    let style_low = style.to_ascii_lowercase();
    if weight == 400 {
        if style_low.contains("black") || style_low.contains("heavy") {
            weight = 900;
        } else if style_low.contains("extrabold") || style_low.contains("ultrabold") {
            weight = 800;
        } else if style_low.contains("semibold") || style_low.contains("demibold") {
            weight = 600;
        } else if style_low.contains("bold") {
            weight = 700;
        } else if style_low.contains("medium") {
            weight = 500;
        } else if style_low.contains("extralight") || style_low.contains("ultralight") {
            weight = 200;
        } else if style_low.contains("light") {
            weight = 300;
        } else if style_low.contains("thin") {
            weight = 100;
        }
    }
    if slant == FontSlant::Normal {
        if style_low.contains("oblique") {
            slant = FontSlant::Oblique;
        } else if style_low.contains("italic") {
            slant = FontSlant::Italic;
        }
    }

    // Name-based typography heuristics for CJK Song/Ming/Kai/Mono families (whose OS/2 panose is often zeroed)
    let combined_names = format!(
        "{} {} {}",
        family.to_ascii_lowercase(),
        psname_or_empty(&names.psname).to_ascii_lowercase(),
        localized_family.as_deref().unwrap_or("")
    );
    if (combined_names.contains("mono") && !combined_names.contains("monotype"))
        || combined_names.contains("console")
        || combined_names.contains("consolas")
        || combined_names.contains("courier")
        || combined_names.contains("等宽")
    {
        is_monospace = true;
    }
    if combined_names.contains("dengxian") || combined_names.contains("等线") {
        is_script_kai = false;
    } else if combined_names.contains("kai")
        || combined_names.contains("fangsong")
        || combined_names.contains("楷")
        || combined_names.contains("仿宋")
        || combined_names.contains("行书")
        || combined_names.contains("隶书")
    {
        is_script_kai = true;
    } else if combined_names.contains("serif")
        && !combined_names.contains("sans")
        || combined_names.contains("song")
        || combined_names.contains("ming")
        || combined_names.contains("mincho")
        || combined_names.contains("batang")
        || combined_names.contains("宋")
        || combined_names.contains("明体")
        || combined_names.contains("明朝")
    {
        is_serif = true;
    }

    // Verify sample characters in `cmap` + `OS/2.ulUnicodeRange` (`gimp_font_get_sample_string` in `gimpfont.c`)
    let has_bit = |bit: usize| -> bool {
        (unicode_ranges[bit / 32] & (1_u32 << (bit % 32))) != 0
    };
    let mut cmap_check = |cp: u32| -> Option<bool> {
        let (c_off, c_len) = cmap_rec?;
        cmap_contains_codepoint(reader, c_off, c_len, cp)
    };

    let has_han = cmap_check(0x6C38).unwrap_or_else(|| has_bit(59)); // '永'
    let has_kana = cmap_check(0x3042).unwrap_or_else(|| has_bit(49)); // 'あ'
    let has_hangul = cmap_check(0xD55C).unwrap_or_else(|| has_bit(56)); // '한'

    let primary_script = classify_primary_script(
        &family,
        &names.psname,
        has_han,
        has_kana,
        has_hangul,
        has_bit(9),
        has_bit(13),
        has_bit(15),
    );
    let covers_cjk = has_han;

    let psname = if !names.psname.is_empty() {
        names.psname
    } else {
        format!(
            "{}-{}",
            family.replace(' ', ""),
            style.replace(' ', "")
        )
    };

    Some(GimpFont {
        lookup_name: String::new(),
        fullname,
        family,
        localized_family,
        localized_fullname,
        style,
        psname,
        file_path: file_path.to_string(),
        index: face_index,
        weight,
        width,
        slant,
        font_version,
        primary_script,
        covers_cjk,
        is_monospace,
        is_serif,
        is_script_kai,
        is_alias: false,
    })
}

fn psname_or_empty(s: &str) -> &str {
    s
}

#[allow(clippy::too_many_arguments)]
fn classify_primary_script(
    family: &str,
    psname: &str,
    has_han: bool,
    has_kana: bool,
    has_hangul: bool,
    has_cyrl: bool,
    has_arab: bool,
    has_deva: bool,
) -> FontScript {
    // 1. Disambiguate Pan-CJK `.ttc` faces (e.g. `Noto Sans CJK SC/TC/JP/KR`, `Source Han Sans SC/JP/KR`)
    //    which share a single glyph table covering Hangul + Kana + Han simultaneously!
    let up = format!(" {} {} ", family.to_ascii_uppercase(), psname.to_ascii_uppercase());
    if has_han {
        if up.contains(" SC")
            || up.contains(" TC")
            || up.contains(" HK")
            || up.contains("SC-")
            || up.contains("TC-")
            || up.contains("CJKSC")
            || up.contains("CJKTC")
        {
            return FontScript::Hani;
        }
        if up.contains(" JP") || up.contains("JP-") || up.contains("CJKJP") {
            return FontScript::Japa;
        }
        if up.contains(" KR") || up.contains("KR-") || up.contains("CJKKR") {
            return FontScript::Hang;
        }
    }

    // 2. GIMP `gimpfont.c` lines 1021–1061 ordering: Hangul -> Japanese Kana -> Han Ideographic -> Cyrillic/Arabic/Indic -> Latin
    if has_hangul {
        FontScript::Hang
    } else if has_kana && has_han {
        // Note: Chinese fonts like SimSun/SimHei/YaHei sometimes include basic hiragana in GB2312!
        // Distinguish real Japanese fonts vs GB2312 Chinese fonts by family naming when both Han & Kana exist:
        let low = family.to_ascii_lowercase();
        let looks_chinese = low.contains("yahei")
            || low.contains("simsun")
            || low.contains("nsimsun")
            || low.contains("simhei")
            || low.contains("kaiti")
            || low.contains("fangsong")
            || low.contains("dengxian")
            || low.contains("youyuan")
            || low.contains("lisu")
            || low.contains("stxihei")
            || low.contains("stsong")
            || low.contains("stkai")
            || low.contains("pingfang")
            || low.contains("heiti")
            || low.contains("songti")
            || low.contains("microsoft jhenghei")
            || low.contains("mingliu")
            || low.contains("wenquanyi")
            || low.contains("droid sans fallback");
        if looks_chinese {
            FontScript::Hani
        } else {
            FontScript::Japa
        }
    } else if has_han {
        FontScript::Hani
    } else if has_kana {
        FontScript::Japa
    } else if has_arab {
        FontScript::Arab
    } else if has_deva {
        FontScript::Deva
    } else if has_cyrl && family.to_ascii_lowercase().contains("cyr") {
        FontScript::Cyrl
    } else {
        FontScript::Latn
    }
}

fn parse_name_table<R: SfntSliceReader>(
    reader: &mut R,
    name_off: u64,
    name_len: usize,
) -> Option<ParsedNames> {
    if name_len < 6 {
        return None;
    }
    let mut buf = vec![0_u8; name_len];
    if !reader.read_exact_at(name_off, &mut buf) {
        return None;
    }
    let count = usize::from(u16_be(&buf, 2)).min(512);
    let str_storage = usize::from(u16_be(&buf, 4));
    if 6 + count * 12 > buf.len() || str_storage >= buf.len() {
        return None;
    }

    let mut out = ParsedNames::default();

    for i in 0..count {
        let rec = 6 + i * 12;
        let platform_id = u16_be(&buf, rec);
        let encoding_id = u16_be(&buf, rec + 2);
        let lang_id = u16_be(&buf, rec + 4);
        let name_id = u16_be(&buf, rec + 6);
        let slen = usize::from(u16_be(&buf, rec + 8));
        let soff = usize::from(u16_be(&buf, rec + 10));

        if !matches!(name_id, 1 | 2 | 4 | 6 | 16 | 17) {
            continue;
        }
        let Some(start) = str_storage.checked_add(soff) else {
            continue;
        };
        let Some(end) = start.checked_add(slen) else {
            continue;
        };
        let Some(raw) = buf.get(start..end) else {
            continue;
        };

        let decoded = match (platform_id, encoding_id) {
            (0, _) | (3, 1 | 10) => decode_utf16be_clean(raw),
            (1, 0) if lang_id == 0 => {
                let s: String = raw
                    .iter()
                    .copied()
                    .filter(|&b| (0x20..=0x7E).contains(&b))
                    .map(char::from)
                    .collect();
                s.trim().to_string()
            }
            _ => continue,
        };
        if decoded.is_empty() {
            continue;
        }

        let is_english = platform_id == 0
            || (platform_id == 1 && lang_id == 0)
            || (platform_id == 3 && (lang_id == 0x0409 || (lang_id & 0xFF) == 0x09));
        let is_cjk_lang = platform_id == 3
            && matches!(lang_id, 0x0804 | 0x0404 | 0x0C04 | 0x1004 | 0x0411 | 0x0412);
        let is_zh_cn = platform_id == 3 && lang_id == 0x0804;

        if name_id == 6 {
            if out.psname.is_empty() || is_english {
                out.psname = decoded;
            }
            continue;
        }

        if is_english {
            // Prefer Windows English (platform 3, 0x0409) over MacRoman
            let overwrite = platform_id == 3 && lang_id == 0x0409;
            match name_id {
                1 if out.family_en.is_empty() || overwrite => out.family_en = decoded,
                2 if out.subfamily_en.is_empty() || overwrite => out.subfamily_en = decoded,
                4 if out.fullname_en.is_empty() || overwrite => out.fullname_en = decoded,
                16 if out.pref_family_en.is_empty() || overwrite => out.pref_family_en = decoded,
                17 if out.pref_subfamily_en.is_empty() || overwrite => out.pref_subfamily_en = decoded,
                _ => {}
            }
        } else if is_cjk_lang {
            let overwrite = is_zh_cn && !out.loc_is_zh_cn;
            if is_zh_cn {
                out.loc_is_zh_cn = true;
            }
            match name_id {
                1 if out.family_loc.is_empty() || overwrite => out.family_loc = decoded,
                4 if out.fullname_loc.is_empty() || overwrite => out.fullname_loc = decoded,
                16 if out.pref_family_loc.is_empty() || overwrite => out.pref_family_loc = decoded,
                _ => {}
            }
        }
    }

    Some(out)
}

fn decode_utf16be_clean(raw: &[u8]) -> String {
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .filter(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units).trim().to_string()
}

/// Fast binary-search `cmap` Format 4 / Format 12 probe (`gimp_font_covers_string` equivalent).
fn cmap_contains_codepoint<R: SfntSliceReader>(
    reader: &mut R,
    cmap_off: u64,
    cmap_len: usize,
    codepoint: u32,
) -> Option<bool> {
    if cmap_len < 12 {
        return None;
    }
    let mut hdr = [0_u8; 4];
    if !reader.read_exact_at(cmap_off, &mut hdr) {
        return None;
    }
    let num_tables = usize::from(u16_be(&hdr, 2)).min(32);
    if 4 + num_tables * 8 > cmap_len {
        return None;
    }
    let mut recs = vec![0_u8; num_tables * 8];
    if !reader.read_exact_at(cmap_off + 4, &mut recs) {
        return None;
    }

    let mut best_sub_off: Option<u64> = None;
    let mut best_prio = 0_u8;
    for i in 0..num_tables {
        let b = i * 8;
        let plat = u16_be(&recs, b);
        let enc = u16_be(&recs, b + 2);
        let sub_off = u64::from(u32_be(&recs, b + 4));
        let prio = match (plat, enc) {
            (3, 10) | (0, 4) => 4,
            (0, 3) | (3, 1) => 3,
            (0, _) => 2,
            _ => 0,
        };
        if prio > best_prio && (sub_off as usize) < cmap_len {
            best_prio = prio;
            best_sub_off = Some(cmap_off + sub_off);
        }
    }

    let sub_abs = best_sub_off?;
    let mut f_hdr = [0_u8; 16];
    if !reader.read_exact_at(sub_abs, &mut f_hdr) {
        return None;
    }
    let fmt = u16_be(&f_hdr, 0);
    if fmt == 12 {
        let n_groups = (u32_be(&f_hdr, 12) as usize).min(16384);
        let mut gbuf = vec![0_u8; n_groups * 12];
        if !reader.read_exact_at(sub_abs + 16, &mut gbuf) {
            return None;
        }
        let mut lo = 0_usize;
        let mut hi = n_groups;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let base = mid * 12;
            let start_c = u32_be(&gbuf, base);
            let end_c = u32_be(&gbuf, base + 4);
            let start_gid = u32_be(&gbuf, base + 8);
            if codepoint < start_c {
                hi = mid;
            } else if codepoint > end_c {
                lo = mid + 1;
            } else {
                return Some(start_gid + (codepoint - start_c) != 0);
            }
        }
        return Some(false);
    } else if fmt == 4 && codepoint <= 0xFFFF {
        let cp16 = codepoint as u16;
        let sub_len = usize::from(u16_be(&f_hdr, 2));
        if !(24..=65535).contains(&sub_len) {
            return None;
        }
        let mut sbuf = vec![0_u8; sub_len];
        if !reader.read_exact_at(sub_abs, &mut sbuf) {
            return None;
        }
        let seg_count_x2 = usize::from(u16_be(&sbuf, 6));
        let seg_count = seg_count_x2 / 2;
        if seg_count == 0 || 16 + seg_count_x2 * 4 > sbuf.len() {
            return None;
        }
        let end_off = 14;
        let start_off = 16 + seg_count_x2;
        let delta_off = 16 + seg_count_x2 * 2;
        let range_off = 16 + seg_count_x2 * 3;

        let mut lo = 0_usize;
        let mut hi = seg_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let end_c = u16_be(&sbuf, end_off + mid * 2);
            if end_c < cp16 {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo >= seg_count {
            return Some(false);
        }
        let start_c = u16_be(&sbuf, start_off + lo * 2);
        if cp16 < start_c || cp16 == 0xFFFF {
            return Some(false);
        }
        let id_delta = i16_be(&sbuf, delta_off + lo * 2);
        let id_range_offset = usize::from(u16_be(&sbuf, range_off + lo * 2));
        if id_range_offset == 0 {
            let gid = cp16.wrapping_add(id_delta as u16);
            return Some(gid != 0);
        }
        let glyph_word_off =
            (range_off + lo * 2) + id_range_offset + usize::from(cp16 - start_c) * 2;
        let raw_gid = u16_be(&sbuf, glyph_word_off);
        if raw_gid == 0 {
            return Some(false);
        }
        return Some(raw_gid.wrapping_add(id_delta as u16) != 0);
    }
    None
}
