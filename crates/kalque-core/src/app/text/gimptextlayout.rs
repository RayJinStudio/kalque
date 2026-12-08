//! 1:1 port of GIMP `app/text/gimptextlayout.c` & `gimptextlayout-render.c`:
//! TrueType/OpenType glyph shaping (`ab_glyph`), `GimpFontFactory` resolution, Pango-style per-glyph CJK fallback,
//! synthetic Faux Bold / Faux Italic, `letter_spacing` (tracking), multi-span rich text (`TextSpanSpec`),
//! East Asian vertical typography (`vertical=true`, top-to-bottom, right-to-left columns with CJK punctuation rotation),
//! CJK/Latin mixed line wrapping, and rounded `badge_pill` rendering.

use super::gimpfont::{FontSlant, GimpFont};
use super::gimpfontfactory::{
    get_available_fonts, is_semantic_font_alias, parse_font_bytes_into_descriptors,
    pick_semantic_font, resolve_font_query, suggest_similar_families,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdrawable_fill::render_rounded_rect;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont};
use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" | "start" | "top" => Ok(Self::Left),
            "center" | "middle" => Ok(Self::Center),
            "right" | "end" | "bottom" => Ok(Self::Right),
            _ => Err(format!("Unknown text align '{s}', expected left|center|right")),
        }
    }
}

/// Inline styled text span within a single text layer (`span(...)` in `Kalque-Pipe`).
#[derive(Debug, Clone)]
pub struct TextSpanSpec {
    pub text: String,
    pub font_name: String,
    pub px_size: f32,
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub color: PremulRgba,
    /// Additional inter-character spacing in pixels (`tracking_em_1000 = letter_spacing / px_size * 1000`).
    pub letter_spacing: f32,
}

impl Default for TextSpanSpec {
    fn default() -> Self {
        Self {
            text: String::new(),
            font_name: "cjk".to_string(),
            px_size: 32.0,
            weight: 600,
            italic: false,
            underline: false,
            strikethrough: false,
            color: PremulRgba([1.0, 1.0, 1.0, 1.0]),
            letter_spacing: 0.0,
        }
    }
}

pub struct TextRenderOutput {
    pub surface: TileSurface,
    pub line_count: usize,
    pub resolved_font: Option<String>,
    pub resolved_psname: Option<String>,
    pub span_psnames: Vec<String>,
    pub fallback_note: Option<String>,
    pub missing_glyphs: usize,
}

#[derive(Clone)]
pub(crate) struct LoadedFace {
    pub(crate) vec: Arc<FontVec>,
    pub(crate) family: String,
    pub(crate) psname: String,
    pub(crate) weight: u16,
    pub(crate) slant: FontSlant,
}

pub(crate) struct FontBundle {
    pub(crate) primary: LoadedFace,
    pub(crate) fallback: Option<LoadedFace>,
    pub(crate) fallback_note: Option<String>,
}

type FontCacheEntry = (String, u32, Arc<FontVec>);

thread_local! {
    static FONT_VEC_CACHE: RefCell<Vec<FontCacheEntry>> = const { RefCell::new(Vec::new()) };
    static DEFAULT_FONT_CACHE: RefCell<Option<( usize, u32, LoadedFace )>> = const { RefCell::new(None) };
}

/// Clear cached `FontVec` instances (invoked when WASM VFS assets are cleared).
pub fn clear_font_vec_cache() {
    FONT_VEC_CACHE.with(|c| c.borrow_mut().clear());
    DEFAULT_FONT_CACHE.with(|c| *c.borrow_mut() = None);
}

fn load_cached_font_vec(path_str: &str, index: u32) -> Option<Arc<FontVec>> {
    if let Some(hit) = FONT_VEC_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(pos) = cache.iter().position(|(p, idx, _)| p == path_str && *idx == index) {
            let entry = cache.remove(pos);
            let arc = Arc::clone(&entry.2);
            cache.insert(0, entry);
            return Some(arc);
        }
        None
    }) {
        return Some(hit);
    }

    let bytes = crate::app::core::gimpimagefile::read_asset_bytes(Path::new(path_str)).ok()?;
    let font_vec = FontVec::try_from_vec_and_index(bytes.clone(), index)
        .or_else(|_| FontVec::try_from_vec_and_index(bytes, 0))
        .ok()?;
    let arc = Arc::new(font_vec);

    FONT_VEC_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.len() >= 8 {
            cache.pop();
        }
        cache.insert(0, (path_str.to_string(), index, Arc::clone(&arc)));
    });
    Some(arc)
}

fn face_from_meta(meta: &GimpFont) -> Option<LoadedFace> {
    let vec = load_cached_font_vec(&meta.file_path, meta.index)?;
    Some(LoadedFace {
        vec,
        family: meta.family.clone(),
        psname: meta.psname.clone(),
        weight: meta.weight,
        slant: meta.slant,
    })
}

fn load_vfs_default_face() -> Option<LoadedFace> {
    let (font_bytes, idx) = crate::app::core::gimpimagefile::vfs_get_default_font()?;
    let byte_len = font_bytes.len();
    if let Some(cached) = DEFAULT_FONT_CACHE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(len, i, _)| *len == byte_len && *i == idx)
            .map(|(_, _, f)| f.clone())
    }) {
        return Some(cached);
    }

    let descriptors = parse_font_bytes_into_descriptors(&font_bytes, "__vfs_default_font__");
    let meta = descriptors
        .iter()
        .find(|d| d.index == idx)
        .or_else(|| descriptors.first());
    let family = meta.map_or_else(|| "System Default".to_string(), |m| m.family.clone());
    let psname = meta.map_or_else(|| "NotoSansCJKsc-Regular".to_string(), |m| m.psname.clone());
    let weight = meta.map_or(400, |m| m.weight);
    let slant = meta.map_or(FontSlant::Normal, |m| m.slant);

    let vec = FontVec::try_from_vec_and_index(font_bytes.clone(), idx)
        .or_else(|_| FontVec::try_from_vec_and_index(font_bytes, 0))
        .ok()?;
    let face = LoadedFace {
        vec: Arc::new(vec),
        family,
        psname,
        weight,
        slant,
    };
    DEFAULT_FONT_CACHE.with(|c| {
        *c.borrow_mut() = Some((byte_len, idx, face.clone()));
    });
    Some(face)
}

fn load_direct_path_face(path_str: &str, target_weight: u16, target_italic: bool) -> Option<LoadedFace> {
    let bytes = crate::app::core::gimpimagefile::read_asset_bytes(Path::new(path_str)).ok()?;
    let descriptors = parse_font_bytes_into_descriptors(&bytes, path_str);
    let chosen_meta = descriptors.iter().max_by_key(|d| {
        let w_diff = (i32::from(d.weight) - i32::from(target_weight)).abs();
        let i_bonus = if d.slant.is_italic() == target_italic { 200 } else { 0 };
        1000 - w_diff + i_bonus
    });
    let idx = chosen_meta.map_or(0, |m| m.index);
    let vec = load_cached_font_vec(path_str, idx)?;
    let stem = Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CustomFont");
    Some(LoadedFace {
        vec,
        family: chosen_meta.map_or_else(|| stem.to_string(), |m| m.family.clone()),
        psname: chosen_meta.map_or_else(|| stem.to_string(), |m| m.psname.clone()),
        weight: chosen_meta.map_or(target_weight, |m| m.weight),
        slant: chosen_meta.map_or(
            if target_italic { FontSlant::Italic } else { FontSlant::Normal },
            |m| m.slant,
        ),
    })
}

fn load_cjk_fallback_face(weight: u16, italic: bool) -> Option<LoadedFace> {
    let catalog = get_available_fonts();
    if let Some(cjk_meta) = pick_semantic_font(&catalog, "cjk-sans", weight, italic, true) {
        if let Some(face) = face_from_meta(&cjk_meta) {
            return Some(face);
        }
    }
    if let Some(def) = load_vfs_default_face() {
        return Some(def);
    }
    let emergency_cjk = [
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2_u32),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2_u32),
        ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0_u32),
        ("/System/Library/Fonts/PingFang.ttc", 0_u32),
        ("C:/Windows/Fonts/msyh.ttc", 0_u32),
    ];
    for (p, idx) in emergency_cjk {
        if let Some(vec) = load_cached_font_vec(p, idx) {
            return Some(LoadedFace {
                vec,
                family: "System CJK".to_string(),
                psname: "NotoSansCJKsc-Regular".to_string(),
                weight: 400,
                slant: FontSlant::Normal,
            });
        }
    }
    None
}

/// Resolve primary font + optional per-glyph CJK fallback font via `GimpFontFactory` (`gimpfontfactory.rs`).
pub(crate) fn resolve_font_bundle(
    requested: &str,
    weight: u16,
    italic: bool,
    needs_cjk: bool,
) -> Option<FontBundle> {
    let trimmed = requested.trim();
    let looks_like_file = !trimmed.is_empty()
        && !is_semantic_font_alias(trimmed)
        && (trimmed.contains('/')
            || trimmed.contains('\\')
            || super::gimpfont::is_sfnt_extension(Path::new(trimmed)));

    if looks_like_file {
        if let Some(primary) = load_direct_path_face(trimmed, weight, italic) {
            let fallback = load_cjk_fallback_face(weight, italic);
            return Some(FontBundle {
                primary,
                fallback,
                fallback_note: None,
            });
        }
    }

    if let Some(choice) = resolve_font_query(trimmed, weight, italic, needs_cjk) {
        if let Some(primary) = face_from_meta(&choice.font) {
            let fallback = if !choice.font.covers_cjk {
                load_cjk_fallback_face(weight, italic)
            } else {
                None
            };
            let fallback_note = if !choice.matched_requested && !trimmed.is_empty() {
                let suggestions = suggest_similar_families(needs_cjk);
                let hint_tail = if suggestions.is_empty() {
                    String::new()
                } else {
                    format!("; available: {}", suggestions.join(", "))
                };
                Some(format!(
                    "'{trimmed}' not found -> used '{}'{}",
                    primary.family, hint_tail
                ))
            } else {
                None
            };
            return Some(FontBundle {
                primary,
                fallback,
                fallback_note,
            });
        }
    }

    if let Some(def_face) = load_vfs_default_face() {
        let matched = is_semantic_font_alias(trimmed)
            || GimpFont::normalize_key(&def_face.family) == GimpFont::normalize_key(trimmed)
            || GimpFont::normalize_key(&def_face.psname) == GimpFont::normalize_key(trimmed);
        let fallback_note = if !matched && !trimmed.is_empty() {
            let suggestions = suggest_similar_families(needs_cjk);
            let hint_tail = if suggestions.is_empty() {
                String::new()
            } else {
                format!("; available: {}", suggestions.join(", "))
            };
            Some(format!(
                "'{trimmed}' not found -> used '{}'{}",
                def_face.family, hint_tail
            ))
        } else {
            None
        };
        return Some(FontBundle {
            primary: def_face,
            fallback: None,
            fallback_note,
        });
    }

    load_cjk_fallback_face(weight, italic).map(|primary| FontBundle {
        primary,
        fallback: None,
        fallback_note: None,
    })
}

pub(crate) fn is_cjk(ch: char) -> bool {
    let u = ch as u32;
    (0x2E80..=0x9FFF).contains(&u)
        || (0x3400..=0x4DBF).contains(&u)
        || (0xAC00..=0xD7AF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFF00..=0xFFEF).contains(&u)
        || (0x3000..=0x30FF).contains(&u)
        || (0x20000..=0x2CEAF).contains(&u)
}

/// Returns `true` for brackets, dashes, and ellipses that rotate 90 deg CW in vertical East Asian text.
fn is_vertical_rotate_90_punct(ch: char) -> bool {
    matches!(
        ch,
        '（' | '）'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '《'
            | '》'
            | '〈'
            | '〉'
            | '〔'
            | '〕'
            | '［'
            | '］'
            | '｛'
            | '｝'
            | '—'
            | '―'
            | 'ー'
            | '…'
            | '‥'
            | '～'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '-'
    )
}

/// Returns `true` for CJK ideographic commas & full-stops shifted into upper-right quadrant in vertical mode.
fn is_vertical_corner_punct(ch: char) -> bool {
    matches!(ch, '、' | '。' | '，' | '．' | '｡' | '､')
}

#[allow(clippy::too_many_arguments)]
pub fn render_text_block(
    text: &str,
    font_name: &str,
    px_size: f32,
    weight: u16,
    color: PremulRgba,
    max_width: Option<f32>,
    line_height_mult: f32,
    align: TextAlign,
) -> TextRenderOutput {
    render_text_block_styled(
        text,
        font_name,
        px_size,
        weight,
        false,
        color,
        max_width,
        line_height_mult,
        align,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_text_block_styled(
    text: &str,
    font_name: &str,
    px_size: f32,
    weight: u16,
    italic: bool,
    color: PremulRgba,
    max_width: Option<f32>,
    line_height_mult: f32,
    align: TextAlign,
) -> TextRenderOutput {
    let span = TextSpanSpec {
        text: text.to_string(),
        font_name: font_name.to_string(),
        px_size,
        weight,
        italic,
        underline: false,
        strikethrough: false,
        color,
        letter_spacing: 0.0,
    };
    render_rich_text_block(&[span], max_width, line_height_mult, align, false)
}

/// Unified multi-span horizontal & vertical rich text layout engine (`text(...)` / `rich_text(...)`).
/// - Supports inline per-span font, size, weight, italic, underline, strikethrough, color, and `letter_spacing`.
/// - Supports horizontal greedy line wrapping (`max_extent` = max line width) and East Asian vertical
///   top-to-bottom, right-to-left column wrapping (`vertical = true`, `max_extent` = max column height).
pub fn render_rich_text_block(
    spans: &[TextSpanSpec],
    max_extent: Option<f32>,
    line_height_mult: f32,
    align: TextAlign,
    vertical: bool,
) -> TextRenderOutput {
    if spans.is_empty() || spans.iter().all(|s| s.text.is_empty()) {
        return TextRenderOutput {
            surface: TileSurface::new(4, 4),
            line_count: 1,
            resolved_font: None,
            resolved_psname: None,
            span_psnames: Vec::new(),
            fallback_note: None,
            missing_glyphs: 0,
        };
    }

    let mut bundles: Vec<Option<FontBundle>> = Vec::with_capacity(spans.len());
    let mut span_psnames = Vec::with_capacity(spans.len());
    let mut first_family = None;
    let mut first_psname = None;
    let mut first_fallback_note = None;

    for sp in spans {
        let needs_cjk = sp.text.chars().any(is_cjk);
        let b = resolve_font_bundle(&sp.font_name, sp.weight, sp.italic, needs_cjk);
        if let Some(ref fb) = b {
            if first_family.is_none() {
                first_family = Some(fb.primary.family.clone());
                first_psname = Some(fb.primary.psname.clone());
            }
            if first_fallback_note.is_none() && fb.fallback_note.is_some() {
                first_fallback_note = fb.fallback_note.clone();
            }
            span_psnames.push(fb.primary.psname.clone());
        } else {
            span_psnames.push("NotoSans-Regular".to_string());
        }
        bundles.push(b);
    }

    if bundles.iter().all(Option::is_none) {
        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
        let sz = spans.first().map_or(24.0, |s| s.px_size.max(8.0));
        let col = spans.first().map_or(PremulRgba([1.0, 1.0, 1.0, 1.0]), |s| s.color);
        return render_fallback_block(&joined, sz, col, vertical);
    }

    if vertical {
        render_rich_vertical(
            spans,
            &bundles,
            span_psnames,
            first_family,
            first_psname,
            first_fallback_note,
            max_extent,
            line_height_mult,
            align,
        )
    } else {
        render_rich_horizontal(
            spans,
            &bundles,
            span_psnames,
            first_family,
            first_psname,
            first_fallback_note,
            max_extent,
            line_height_mult,
            align,
        )
    }
}

#[derive(Clone)]
struct SpanRunPiece {
    span_idx: usize,
    text: String,
}

#[allow(clippy::too_many_arguments)]
fn render_rich_horizontal(
    spans: &[TextSpanSpec],
    bundles: &[Option<FontBundle>],
    span_psnames: Vec<String>,
    first_family: Option<String>,
    first_psname: Option<String>,
    first_fallback_note: Option<String>,
    max_width: Option<f32>,
    line_height_mult: f32,
    align: TextAlign,
) -> TextRenderOutput {
    let lh_mult = line_height_mult.clamp(0.8, 4.0);

    // Split spans into atomic wrappable tokens & hard `\n` breaks
    let mut lines: Vec<Vec<SpanRunPiece>> = vec![Vec::new()];
    let mut cur_line_w = 0.0_f32;

    for (s_idx, sp) in spans.iter().enumerate() {
        let Some(ref bundle) = bundles[s_idx] else {
            continue;
        };
        let size = sp.px_size.max(6.0);
        let scale = PxScale::from(size);
        let pri_sc = bundle.primary.vec.as_scaled(scale);
        let fb_sc = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale));
        let want_bold = sp.weight >= 600;

        let parts: Vec<&str> = sp.text.split('\n').collect();
        for (p_idx, part) in parts.iter().enumerate() {
            if p_idx > 0 {
                lines.push(Vec::new());
                cur_line_w = 0.0;
            }
            if part.is_empty() {
                continue;
            }
            if let Some(limit) = max_width {
                for tok in tokenize_wrappable(part) {
                    let cur_line_empty = lines.last().is_none_or(Vec::is_empty);
                    let join_ls = if !cur_line_empty { sp.letter_spacing } else { 0.0 };
                    let tok_w = measure_run_with_fallback(
                        &pri_sc,
                        fb_sc.as_ref(),
                        &tok,
                        want_bold,
                        bundle.primary.weight,
                        sp.letter_spacing,
                    );
                    if !cur_line_empty && cur_line_w + join_ls + tok_w > limit && !tok.trim().is_empty() {
                        trim_line_end_whitespace(lines.last_mut().unwrap());
                        lines.push(Vec::new());
                        let trimmed = tok.trim_start().to_string();
                        cur_line_w = measure_run_with_fallback(
                            &pri_sc,
                            fb_sc.as_ref(),
                            &trimmed,
                            want_bold,
                            bundle.primary.weight,
                            sp.letter_spacing,
                        );
                        push_or_merge_piece(lines.last_mut().unwrap(), s_idx, &trimmed);
                    } else {
                        cur_line_w += join_ls + tok_w;
                        push_or_merge_piece(lines.last_mut().unwrap(), s_idx, &tok);
                    }
                }
            } else {
                push_or_merge_piece(lines.last_mut().unwrap(), s_idx, part);
            }
        }
    }

    if lines.is_empty() {
        lines.push(Vec::new());
    }

    let default_sz = spans.first().map_or(24.0, |s| s.px_size.max(6.0));
    let mut line_widths = Vec::with_capacity(lines.len());
    let mut line_ascents = Vec::with_capacity(lines.len());
    let mut line_steps = Vec::with_capacity(lines.len());
    let mut any_italic = false;

    for line in &lines {
        let mut lw = 0.0_f32;
        let mut max_asc = default_sz * 0.82;
        let mut max_step = (default_sz * lh_mult.max(1.0)).ceil();
        let mut prev_had_chars = false;
        for piece in line {
            let sp = &spans[piece.span_idx];
            if sp.italic {
                any_italic = true;
            }
            let Some(ref bundle) = bundles[piece.span_idx] else {
                continue;
            };
            let size = sp.px_size.max(6.0);
            let scale = PxScale::from(size);
            let pri_sc = bundle.primary.vec.as_scaled(scale);
            let fb_sc = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale));
            let needs_cjk = piece.text.chars().any(is_cjk);
            let asc = fb_sc
                .as_ref()
                .filter(|_| needs_cjk)
                .map_or_else(|| pri_sc.ascent(), |fb| pri_sc.ascent().max(fb.ascent()));
            max_asc = max_asc.max(asc);
            max_step = max_step.max((size * lh_mult.max(1.0)).ceil());
            if !piece.text.is_empty() {
                if prev_had_chars {
                    lw += sp.letter_spacing;
                }
                lw += measure_run_with_fallback(
                    &pri_sc,
                    fb_sc.as_ref(),
                    &piece.text,
                    sp.weight >= 600,
                    bundle.primary.weight,
                    sp.letter_spacing,
                );
                prev_had_chars = true;
            }
        }
        line_widths.push(lw.max(0.0));
        line_ascents.push(max_asc);
        line_steps.push(max_step);
    }

    let max_lw = line_widths.iter().copied().fold(0.0_f32, f32::max);
    let max_sz = spans.iter().map(|s| s.px_size.max(6.0)).fold(default_sz, f32::max);
    let italic_pad = if any_italic { (max_sz * 0.25).ceil() as u32 } else { 0 };
    let block_w = max_lw.max(max_width.unwrap_or(0.0).min(max_lw)).ceil() as u32 + 8 + italic_pad;
    let total_step_h: f32 = line_steps.iter().sum();
    let block_h = (total_step_h.ceil() as u32 + 8).max(max_sz.ceil() as u32 + 4);
    let mut surf = TileSurface::new(block_w.max(4), block_h.max(4));
    let mut missing_glyphs = 0_usize;

    let mut y_cursor = 2.0_f32;
    for (idx, line) in lines.iter().enumerate() {
        let lw = line_widths[idx];
        let x_start = match align {
            TextAlign::Left => 2.0,
            TextAlign::Center => ((block_w as f32 - lw) * 0.5).max(2.0),
            TextAlign::Right => (block_w as f32 - lw - 2.0).max(2.0),
        };
        let baseline_y = y_cursor + line_ascents[idx];
        let mut pen_x = x_start;
        let mut prev_had_chars = false;

        for piece in line {
            if piece.text.is_empty() {
                continue;
            }
            let sp = &spans[piece.span_idx];
            let Some(ref bundle) = bundles[piece.span_idx] else {
                continue;
            };
            if prev_had_chars {
                pen_x += sp.letter_spacing;
            }
            let size = sp.px_size.max(6.0);
            let scale = PxScale::from(size);
            let pri_sc = bundle.primary.vec.as_scaled(scale);
            let fb_sc = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale));
            let want_bold = sp.weight >= 600;

            let span_x0 = pen_x;
            let mut prev_pri_gid: Option<GlyphId> = None;
            let char_count = piece.text.chars().count();

            for (ci, ch) in piece.text.chars().enumerate() {
                let pri_gid = pri_sc.glyph_id(ch);
                let use_primary = pri_gid.0 != 0 || ch.is_whitespace() || ch.is_control();
                if use_primary {
                    if let Some(prev) = prev_pri_gid {
                        pen_x += pri_sc.kern(prev, pri_gid);
                    }
                    let faux_b = want_bold && bundle.primary.weight < 550;
                    let faux_i = sp.italic && !bundle.primary.slant.is_italic();
                    draw_glyph_styled(
                        &mut surf,
                        bundle.primary.vec.as_ref(),
                        pri_gid,
                        scale,
                        pen_x,
                        baseline_y,
                        size,
                        faux_b,
                        faux_i,
                        sp.color,
                    );
                    let embolden_adv = if faux_b { (size * 0.024).clamp(0.4, 2.2) } else { 0.0 };
                    pen_x += pri_sc.h_advance(pri_gid) + embolden_adv;
                    prev_pri_gid = Some(pri_gid);
                } else if let (Some(ref fb_face), Some(ref fb_scaled)) = (&bundle.fallback, &fb_sc) {
                    let fb_gid = fb_scaled.glyph_id(ch);
                    if fb_gid.0 == 0 {
                        missing_glyphs += 1;
                    }
                    let faux_b = want_bold && fb_face.weight < 550;
                    let faux_i = sp.italic && !fb_face.slant.is_italic();
                    draw_glyph_styled(
                        &mut surf,
                        fb_face.vec.as_ref(),
                        fb_gid,
                        scale,
                        pen_x,
                        baseline_y,
                        size,
                        faux_b,
                        faux_i,
                        sp.color,
                    );
                    let embolden_adv = if faux_b { (size * 0.024).clamp(0.4, 2.2) } else { 0.0 };
                    pen_x += fb_scaled.h_advance(fb_gid) + embolden_adv;
                    prev_pri_gid = None;
                } else {
                    missing_glyphs += 1;
                    let faux_b = want_bold && bundle.primary.weight < 550;
                    let faux_i = sp.italic && !bundle.primary.slant.is_italic();
                    draw_glyph_styled(
                        &mut surf,
                        bundle.primary.vec.as_ref(),
                        pri_gid,
                        scale,
                        pen_x,
                        baseline_y,
                        size,
                        faux_b,
                        faux_i,
                        sp.color,
                    );
                    pen_x += pri_sc.h_advance(pri_gid);
                    prev_pri_gid = None;
                }
                if ci + 1 < char_count {
                    pen_x += sp.letter_spacing;
                }
            }

            let span_x1 = pen_x;
            if (sp.underline || sp.strikethrough) && span_x1 > span_x0 + 1.0 {
                let thickness = (size * 0.065).round().clamp(1.0, 6.0) as i32;
                let x0 = (span_x0.floor() as i32).max(0);
                let x1 = (span_x1.ceil() as i32).min(surf.width as i32);
                if sp.underline {
                    let uy = (baseline_y + size * 0.11).round() as i32;
                    for dy in 0..thickness {
                        let yy = (uy + dy).clamp(0, surf.height as i32 - 1);
                        for xx in x0..x1 {
                            surf.blend_pixel(xx, yy, sp.color, BlendMode::Normal);
                        }
                    }
                }
                if sp.strikethrough {
                    let sy = (baseline_y - size * 0.30).round() as i32;
                    for dy in 0..thickness {
                        let yy = (sy + dy).clamp(0, surf.height as i32 - 1);
                        for xx in x0..x1 {
                            surf.blend_pixel(xx, yy, sp.color, BlendMode::Normal);
                        }
                    }
                }
            }
            prev_had_chars = true;
        }
        y_cursor += line_steps[idx];
    }

    TextRenderOutput {
        surface: surf,
        line_count: lines.len(),
        resolved_font: first_family,
        resolved_psname: first_psname,
        span_psnames,
        fallback_note: first_fallback_note,
        missing_glyphs,
    }
}

#[derive(Clone, Copy)]
struct VertCharCell {
    span_idx: usize,
    ch: char,
    adv_y: f32,
}

#[allow(clippy::too_many_arguments)]
fn render_rich_vertical(
    spans: &[TextSpanSpec],
    bundles: &[Option<FontBundle>],
    span_psnames: Vec<String>,
    first_family: Option<String>,
    first_psname: Option<String>,
    first_fallback_note: Option<String>,
    max_height: Option<f32>,
    line_height_mult: f32,
    align: TextAlign,
) -> TextRenderOutput {
    let lh_mult = line_height_mult.clamp(0.9, 4.0);
    let mut cols: Vec<Vec<VertCharCell>> = vec![Vec::new()];
    let mut cur_h = 0.0_f32;

    for (s_idx, sp) in spans.iter().enumerate() {
        let size = sp.px_size.max(6.0);
        for ch in sp.text.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                cols.push(Vec::new());
                cur_h = 0.0;
                continue;
            }
            let adv_y = if ch.is_whitespace() {
                size * 0.55
            } else if is_cjk(ch) || is_vertical_rotate_90_punct(ch) || is_vertical_corner_punct(ch) {
                size
            } else {
                size * 0.86
            };
            let cur_empty = cols.last().is_none_or(Vec::is_empty);
            let step_add = if cur_empty { adv_y } else { sp.letter_spacing + adv_y };
            if let Some(limit) = max_height {
                if !cur_empty && cur_h + step_add > limit && !ch.is_whitespace() {
                    cols.push(Vec::new());
                    cur_h = adv_y;
                    cols.last_mut().unwrap().push(VertCharCell {
                        span_idx: s_idx,
                        ch,
                        adv_y,
                    });
                    continue;
                }
            }
            cur_h += step_add;
            cols.last_mut().unwrap().push(VertCharCell {
                span_idx: s_idx,
                ch,
                adv_y,
            });
        }
    }
    if cols.is_empty() {
        cols.push(Vec::new());
    }

    let default_sz = spans.first().map_or(24.0, |s| s.px_size.max(6.0));
    let mut col_heights = Vec::with_capacity(cols.len());
    let mut col_steps = Vec::with_capacity(cols.len());

    for col in &cols {
        let mut h = 0.0_f32;
        let mut max_col_sz = default_sz;
        for (i, cell) in col.iter().enumerate() {
            let sp = &spans[cell.span_idx];
            max_col_sz = max_col_sz.max(sp.px_size.max(6.0));
            if i > 0 {
                h += sp.letter_spacing;
            }
            h += cell.adv_y;
        }
        col_heights.push(h.max(0.0));
        col_steps.push((max_col_sz * lh_mult.max(1.05)).ceil());
    }

    let max_ch = col_heights.iter().copied().fold(default_sz, f32::max);
    let total_w: f32 = col_steps.iter().sum();
    let block_w = (total_w.ceil() as u32 + 12).max(default_sz.ceil() as u32 + 8);
    let block_h = (max_ch.max(max_height.unwrap_or(0.0).min(max_ch)).ceil() as u32 + 12)
        .max(default_sz.ceil() as u32 + 8);
    let mut surf = TileSurface::new(block_w.max(4), block_h.max(4));
    let mut missing_glyphs = 0_usize;

    // Columns flow right-to-left: column 0 is on the right edge!
    let mut col_right_x = block_w as f32 - 6.0;
    for (c_idx, col) in cols.iter().enumerate() {
        let c_step = col_steps[c_idx];
        let col_center_x = col_right_x - c_step * 0.5;
        let ch_total = col_heights[c_idx];
        let mut pen_y = match align {
            TextAlign::Left => 6.0,
            TextAlign::Center => ((block_h as f32 - ch_total) * 0.5).max(4.0),
            TextAlign::Right => (block_h as f32 - ch_total - 6.0).max(4.0),
        };

        for (i, cell) in col.iter().enumerate() {
            let sp = &spans[cell.span_idx];
            if i > 0 {
                pen_y += sp.letter_spacing;
            }
            if !cell.ch.is_whitespace() {
                if let Some(ref bundle) = bundles[cell.span_idx] {
                    let size = sp.px_size.max(6.0);
                    let scale = PxScale::from(size);
                    let pri_sc = bundle.primary.vec.as_scaled(scale);
                    let fb_sc = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale));
                    let want_bold = sp.weight >= 600;

                    let pri_gid = pri_sc.glyph_id(cell.ch);
                    let (face, gid, h_adv, asc) = if pri_gid.0 != 0 {
                        (&bundle.primary, pri_gid, pri_sc.h_advance(pri_gid), pri_sc.ascent())
                    } else if let (Some(ref fb_f), Some(ref fb_s)) = (&bundle.fallback, &fb_sc) {
                        let fg = fb_s.glyph_id(cell.ch);
                        if fg.0 == 0 {
                            missing_glyphs += 1;
                        }
                        (fb_f, fg, fb_s.h_advance(fg), fb_s.ascent())
                    } else {
                        missing_glyphs += 1;
                        (&bundle.primary, pri_gid, pri_sc.h_advance(pri_gid), pri_sc.ascent())
                    };

                    let faux_b = want_bold && face.weight < 550;
                    let faux_i = sp.italic && !face.slant.is_italic();
                    let cell_cy = pen_y + cell.adv_y * 0.5;

                    if is_vertical_rotate_90_punct(cell.ch) {
                        draw_glyph_rotated_90_cw(
                            &mut surf,
                            face.vec.as_ref(),
                            gid,
                            scale,
                            col_center_x,
                            cell_cy,
                            size,
                            faux_b,
                            sp.color,
                        );
                    } else {
                        let (dx_punct, dy_punct) = if is_vertical_corner_punct(cell.ch) {
                            (size * 0.34, -size * 0.28)
                        } else {
                            (0.0, 0.0)
                        };
                        let gx = col_center_x - h_adv * 0.5 + dx_punct;
                        let gy = pen_y + asc * 0.92 + dy_punct;
                        draw_glyph_styled(
                            &mut surf,
                            face.vec.as_ref(),
                            gid,
                            scale,
                            gx,
                            gy,
                            size,
                            faux_b,
                            faux_i,
                            sp.color,
                        );
                    }

                    if sp.underline || sp.strikethrough {
                        let thickness = (size * 0.065).round().clamp(1.0, 5.0) as i32;
                        let y0 = (pen_y.floor() as i32).max(0);
                        let y1 = ((pen_y + cell.adv_y).ceil() as i32).min(surf.height as i32);
                        if sp.underline {
                            // East Asian vertical emphasis rule (sideline on right side of column)
                            let ux = (col_center_x + size * 0.54).round() as i32;
                            for dx in 0..thickness {
                                let xx = (ux + dx).clamp(0, surf.width as i32 - 1);
                                for yy in y0..y1 {
                                    surf.blend_pixel(xx, yy, sp.color, BlendMode::Normal);
                                }
                            }
                        }
                        if sp.strikethrough {
                            let sx = (col_center_x - thickness as f32 * 0.5).round() as i32;
                            for dx in 0..thickness {
                                let xx = (sx + dx).clamp(0, surf.width as i32 - 1);
                                for yy in y0..y1 {
                                    surf.blend_pixel(xx, yy, sp.color, BlendMode::Normal);
                                }
                            }
                        }
                    }
                }
            }
            pen_y += cell.adv_y;
        }
        col_right_x -= c_step;
    }

    TextRenderOutput {
        surface: surf,
        line_count: cols.len(),
        resolved_font: first_family,
        resolved_psname: first_psname,
        span_psnames,
        fallback_note: first_fallback_note,
        missing_glyphs,
    }
}

fn push_or_merge_piece(line: &mut Vec<SpanRunPiece>, span_idx: usize, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(last) = line.last_mut() {
        if last.span_idx == span_idx {
            last.text.push_str(s);
            return;
        }
    }
    line.push(SpanRunPiece {
        span_idx,
        text: s.to_string(),
    });
}

fn trim_line_end_whitespace(line: &mut Vec<SpanRunPiece>) {
    while let Some(last) = line.last_mut() {
        let trimmed = last.text.trim_end().to_string();
        if trimmed.is_empty() {
            line.pop();
        } else {
            last.text = trimmed;
            break;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_rotated_90_cw(
    surf: &mut TileSurface,
    font: &FontVec,
    gid: GlyphId,
    scale: PxScale,
    center_x: f32,
    center_y: f32,
    px_size: f32,
    faux_bold: bool,
    color: PremulRgba,
) {
    let glyph = gid.with_scale_and_position(scale, ab_glyph::point(0.0, 0.0));
    let Some(outlined) = font.outline_glyph(glyph) else {
        return;
    };
    let bounds = outlined.px_bounds();
    let gw = (bounds.max.x - bounds.min.x).ceil().max(1.0) as i32;
    let gh = (bounds.max.y - bounds.min.y).ceil().max(1.0) as i32;
    let gcx = gw as f32 * 0.5;
    let gcy = gh as f32 * 0.5;
    let bold_extra = if faux_bold { 1 } else { 0 };

    outlined.draw(|gx, gy, cov| {
        if cov > 0.005 {
            let lx = gx as f32 + 0.5 - gcx;
            let ly = gy as f32 + 0.5 - gcy;
            // 90 deg clockwise in screen space (+X right, +Y down): `(lx, ly) -> (-ly, lx)`
            let rx = (center_x - ly).floor() as i32;
            let ry = (center_y + lx).floor() as i32;
            surf.blend_pixel(rx, ry, color.scale_alpha(cov), BlendMode::Normal);
            if bold_extra > 0 {
                surf.blend_pixel(rx, ry + 1, color.scale_alpha(cov * 0.65), BlendMode::Normal);
            }
        }
    });
    let _ = px_size;
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_glyph_styled(
    surf: &mut TileSurface,
    font: &FontVec,
    gid: GlyphId,
    scale: PxScale,
    pen_x: f32,
    baseline_y: f32,
    px_size: f32,
    faux_bold: bool,
    faux_italic: bool,
    color: PremulRgba,
) {
    let glyph = gid.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));
    let Some(outlined) = font.outline_glyph(glyph) else {
        return;
    };
    let bounds = outlined.px_bounds();
    let gw = (bounds.max.x - bounds.min.x).ceil().max(1.0) as usize;
    let gh = (bounds.max.y - bounds.min.y).ceil().max(1.0) as usize;

    if !faux_bold && !faux_italic {
        outlined.draw(|gx, gy, cov| {
            if cov > 0.005 {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                surf.blend_pixel(px, py, color.scale_alpha(cov), BlendMode::Normal);
            }
        });
        return;
    }

    let bold_shift = if faux_bold {
        (px_size * 0.026).clamp(0.65, 2.6)
    } else {
        0.0
    };
    let extra_w = bold_shift.ceil() as usize + 1;
    let stride = gw + extra_w;
    let mut cov_buf = vec![0.0_f32; stride * gh];

    outlined.draw(|gx, gy, cov| {
        let ux = gx as usize;
        let uy = gy as usize;
        if cov > 0.005 && uy < gh && ux < gw {
            let row = uy * stride;
            cov_buf[row + ux] = cov_buf[row + ux].max(cov);
            if faux_bold {
                let s_floor = bold_shift.floor() as usize;
                let s_frac = bold_shift - bold_shift.floor();
                if ux + s_floor < stride {
                    cov_buf[row + ux + s_floor] = cov_buf[row + ux + s_floor].max(cov * (1.0 - s_frac * 0.35));
                }
                if s_frac > 0.05 && ux + s_floor + 1 < stride {
                    cov_buf[row + ux + s_floor + 1] = cov_buf[row + ux + s_floor + 1].max(cov * s_frac);
                }
            }
        }
    });

    for uy in 0..gh {
        let py_f = bounds.min.y + uy as f32;
        let py = py_f as i32;
        let shear_dx = if faux_italic {
            ((baseline_y - py_f) * 0.20).round() as i32
        } else {
            0
        };
        let row = uy * stride;
        for ux in 0..stride {
            let cov = cov_buf[row + ux];
            if cov > 0.005 {
                let px = bounds.min.x as i32 + ux as i32 + shear_dx;
                surf.blend_pixel(px, py, color.scale_alpha(cov.min(1.0)), BlendMode::Normal);
            }
        }
    }
}

fn measure_run_with_fallback<F: Font>(
    pri_scaled: &ab_glyph::PxScaleFont<&F>,
    fb_scaled: Option<&ab_glyph::PxScaleFont<&F>>,
    s: &str,
    want_bold: bool,
    pri_weight: u16,
    letter_spacing: f32,
) -> f32 {
    let mut w = 0.0_f32;
    let mut prev_pri: Option<GlyphId> = None;
    let pri_embolden = if want_bold && pri_weight < 550 {
        (pri_scaled.scale().x * 0.024).clamp(0.4, 2.2)
    } else {
        0.0
    };

    let count = s.chars().count();
    for (idx, ch) in s.chars().enumerate() {
        let gid = pri_scaled.glyph_id(ch);
        if gid.0 != 0 || ch.is_whitespace() || ch.is_control() {
            if let Some(p) = prev_pri {
                w += pri_scaled.kern(p, gid);
            }
            w += pri_scaled.h_advance(gid) + pri_embolden;
            prev_pri = Some(gid);
        } else if let Some(fb) = fb_scaled {
            let fb_gid = fb.glyph_id(ch);
            w += fb.h_advance(fb_gid) + pri_embolden;
            prev_pri = None;
        } else {
            w += pri_scaled.h_advance(gid);
            prev_pri = None;
        }
        if idx + 1 < count {
            w += letter_spacing;
        }
    }
    w
}

fn tokenize_wrappable(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for ch in s.chars() {
        if is_cjk(ch) || ch.is_whitespace() {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            out.push(ch.to_string());
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// Zero-font-dependency vector block fallback for minimal WASM/container environments without system fonts.
fn render_fallback_block(text: &str, size: f32, color: PremulRgba, vertical: bool) -> TextRenderOutput {
    let lines: Vec<&str> = text.split('\n').collect();
    let char_w = (size * if vertical { 1.0 } else { 0.62 }).ceil() as u32;
    let line_h = (size * 1.3).ceil() as u32;
    let max_chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as u32;
    let (w, h) = if vertical {
        ((lines.len() as u32 * line_h + 8).max(16), (max_chars * char_w + 8).max(16))
    } else {
        ((max_chars * char_w + 8).max(16), (lines.len() as u32 * line_h + 8).max(16))
    };
    let mut surf = TileSurface::new(w, h);
    for (li, line) in lines.iter().enumerate() {
        for (ci, ch) in line.chars().enumerate() {
            if ch.is_whitespace() {
                continue;
            }
            let (x0, y0) = if vertical {
                let col_from_right = lines.len().saturating_sub(1 + li) as u32;
                ((4 + col_from_right * line_h) as i32, (4 + ci as u32 * char_w) as i32)
            } else {
                ((4 + ci as u32 * char_w) as i32, (4 + li as u32 * line_h) as i32)
            };
            let gw = (char_w.saturating_sub(2)).max(2) as i32;
            let gh = (size as u32).saturating_sub(2).max(2) as i32;
            for yy in y0..(y0 + gh) {
                for xx in x0..(x0 + gw) {
                    if yy == y0 || yy == y0 + gh - 1 || xx == x0 || (xx + yy + ch as i32) % 3 == 0 {
                        surf.set(xx, yy, color);
                    }
                }
            }
        }
    }
    TextRenderOutput {
        surface: surf,
        line_count: lines.len(),
        resolved_font: Some("VectorBlockFallback".to_string()),
        resolved_psname: Some("NotoSans-Regular".to_string()),
        span_psnames: vec!["NotoSans-Regular".to_string()],
        fallback_note: None,
        missing_glyphs: 0,
    }
}

/// Render a pill-shaped UI badge (`badge_pill`) with centered single-line typography.
pub fn render_badge_pill(
    label: &str,
    bg: PremulRgba,
    fg: PremulRgba,
    stroke: Option<PremulRgba>,
    font_size: f32,
    pad: (u32, u32),
) -> TileSurface {
    let txt = render_text_block(label, "cjk", font_size, 700, fg, None, 1.15, TextAlign::Center);
    let bbox = txt
        .surface
        .content_bbox(0.02)
        .unwrap_or([0, 0, txt.surface.width as i32, txt.surface.height as i32]);
    let tw = bbox[2].max(1) as u32;
    let th = bbox[3].max(1) as u32;
    let pill_w = tw + pad.0 * 2;
    let pill_h = th + pad.1 * 2;
    let sw = if stroke.is_some() { 1.5 } else { 0.0 };
    let mut pill = render_rounded_rect(pill_w, pill_h, pill_h as f32 * 0.5, Some(bg), stroke, sw);
    let ox = (pill.width as i32 - tw as i32) / 2 - bbox[0];
    let oy = (pill.height as i32 - th as i32) / 2 - bbox[1];
    pill.composite_from(&txt.surface, ox, oy, BlendMode::Normal, 1.0);
    pill
}
