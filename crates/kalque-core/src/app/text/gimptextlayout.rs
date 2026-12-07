//! 1:1 port of GIMP `app/text/gimptextlayout.c` & `gimptextlayout-render.c`:
//! TrueType/OpenType glyph shaping (`ab_glyph`), `GimpFontFactory` resolution, Pango-style per-glyph CJK fallback,
//! synthetic Faux Bold / Faux Italic, CJK/Latin mixed line wrapping, and rounded `badge_pill` rendering.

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
            "left" | "start" => Ok(Self::Left),
            "center" | "middle" => Ok(Self::Center),
            "right" | "end" => Ok(Self::Right),
            _ => Err(format!("Unknown text align '{s}', expected left|center|right")),
        }
    }
}

pub struct TextRenderOutput {
    pub surface: TileSurface,
    pub line_count: usize,
    pub resolved_font: Option<String>,
    pub resolved_psname: Option<String>,
    pub fallback_note: Option<String>,
    pub missing_glyphs: usize,
}

#[derive(Clone)]
struct LoadedFace {
    vec: Arc<FontVec>,
    family: String,
    psname: String,
    weight: u16,
    slant: FontSlant,
}

struct FontBundle {
    primary: LoadedFace,
    fallback: Option<LoadedFace>,
    fallback_note: Option<String>,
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
    // Minimal container fallback paths if directory scan had limited permissions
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
fn resolve_font_bundle(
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

    // 1. Explicit `.ttf`/`.otf`/`.ttc` file path or VFS asset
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

    // 2. `GimpFontFactory` system/virtual catalog resolution (`gimp_font_find_font` + `match_font`)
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

    // 3. In-memory WASM `VIRTUAL_DEFAULT_FONT` (when running in pure browser WASM without host catalog or unstaged file)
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

    // 4. Emergency direct path fallback for chroot/container environments
    load_cjk_fallback_face(weight, italic).map(|primary| FontBundle {
        primary,
        fallback: None,
        fallback_note: None,
    })
}

fn is_cjk(ch: char) -> bool {
    let u = ch as u32;
    (0x2E80..=0x9FFF).contains(&u)
        || (0x3400..=0x4DBF).contains(&u)
        || (0xAC00..=0xD7AF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFF00..=0xFFEF).contains(&u)
        || (0x3000..=0x30FF).contains(&u)
        || (0x20000..=0x2CEAF).contains(&u)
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
    let size = px_size.max(8.0);
    let needs_cjk = text.chars().any(is_cjk);
    let want_bold = weight >= 600;

    let Some(bundle) = resolve_font_bundle(font_name, weight, italic, needs_cjk) else {
        return render_fallback_block(text, size, color);
    };

    let scale = PxScale::from(size);
    let pri_scaled = bundle.primary.vec.as_scaled(scale);
    let fb_scaled = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale));

    let line_step = (size * line_height_mult.max(1.0)).ceil();
    let ascent = fb_scaled
        .as_ref()
        .filter(|_| needs_cjk)
        .map_or_else(|| pri_scaled.ascent(), |fb| pri_scaled.ascent().max(fb.ascent()));

    // Break paragraphs & greedy wrap supporting both Latin spaces and CJK per-character breaks.
    let mut lines: Vec<String> = Vec::new();
    for raw_para in text.split('\n') {
        if raw_para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let Some(limit) = max_width else {
            lines.push(raw_para.to_string());
            continue;
        };
        let mut cur = String::new();
        let mut cur_w = 0.0_f32;
        for tok in tokenize_wrappable(raw_para) {
            let tok_w = measure_run_with_fallback(&pri_scaled, fb_scaled.as_ref(), &tok, want_bold, bundle.primary.weight);
            if !cur.is_empty() && cur_w + tok_w > limit && !tok.trim().is_empty() {
                lines.push(cur.trim_end().to_string());
                let trimmed = tok.trim_start().to_string();
                cur_w = measure_run_with_fallback(&pri_scaled, fb_scaled.as_ref(), &trimmed, want_bold, bundle.primary.weight);
                cur = trimmed;
            } else {
                cur.push_str(&tok);
                cur_w += tok_w;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }

    let line_widths: Vec<f32> = lines
        .iter()
        .map(|l| measure_run_with_fallback(&pri_scaled, fb_scaled.as_ref(), l, want_bold, bundle.primary.weight))
        .collect();
    let max_lw = line_widths.iter().copied().fold(0.0_f32, f32::max);
    let italic_pad = if italic { (size * 0.25).ceil() as u32 } else { 0 };
    let block_w = max_lw.max(max_width.unwrap_or(0.0).min(max_lw)).ceil() as u32 + 8 + italic_pad;
    let block_h = ((lines.len() as f32 * line_step).ceil() as u32 + 8).max(size.ceil() as u32 + 4);
    let mut surf = TileSurface::new(block_w.max(4), block_h.max(4));

    let mut missing_glyphs = 0_usize;

    for (idx, line) in lines.iter().enumerate() {
        let lw = line_widths[idx];
        let x_start = match align {
            TextAlign::Left => 2.0,
            TextAlign::Center => ((block_w as f32 - lw) * 0.5).max(2.0),
            TextAlign::Right => (block_w as f32 - lw - 2.0).max(2.0),
        };
        let baseline_y = 2.0 + idx as f32 * line_step + ascent;
        let mut pen_x = x_start;
        let mut prev_pri_gid: Option<GlyphId> = None;

        for ch in line.chars() {
            let pri_gid = pri_scaled.glyph_id(ch);
            let use_primary = pri_gid.0 != 0 || ch.is_whitespace() || ch.is_control();

            if use_primary {
                if let Some(prev) = prev_pri_gid {
                    pen_x += pri_scaled.kern(prev, pri_gid);
                }
                let faux_b = want_bold && bundle.primary.weight < 550;
                let faux_i = italic && !bundle.primary.slant.is_italic();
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
                    color,
                );
                let embolden_adv = if faux_b { (size * 0.024).clamp(0.4, 2.2) } else { 0.0 };
                pen_x += pri_scaled.h_advance(pri_gid) + embolden_adv;
                prev_pri_gid = Some(pri_gid);
            } else if let (Some(ref fb_face), Some(ref fb_sc)) = (&bundle.fallback, &fb_scaled) {
                let fb_gid = fb_sc.glyph_id(ch);
                if fb_gid.0 == 0 {
                    missing_glyphs += 1;
                }
                let faux_b = want_bold && fb_face.weight < 550;
                let faux_i = italic && !fb_face.slant.is_italic();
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
                    color,
                );
                let embolden_adv = if faux_b { (size * 0.024).clamp(0.4, 2.2) } else { 0.0 };
                pen_x += fb_sc.h_advance(fb_gid) + embolden_adv;
                prev_pri_gid = None;
            } else {
                missing_glyphs += 1;
                let faux_b = want_bold && bundle.primary.weight < 550;
                let faux_i = italic && !bundle.primary.slant.is_italic();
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
                    color,
                );
                pen_x += pri_scaled.h_advance(pri_gid);
                prev_pri_gid = None;
            }
        }
    }

    TextRenderOutput {
        surface: surf,
        line_count: lines.len(),
        resolved_font: Some(bundle.primary.family),
        resolved_psname: Some(bundle.primary.psname),
        fallback_note: bundle.fallback_note,
        missing_glyphs,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_styled(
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

    // Synthetic Faux Bold (fractional horizontal dilation with max-coverage union so translucent strokes never double-darken!)
    // & Synthetic Faux Italic (0.20x vertical shear anchored at baseline_y).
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
) -> f32 {
    let mut w = 0.0_f32;
    let mut prev_pri: Option<GlyphId> = None;
    let pri_embolden = if want_bold && pri_weight < 550 {
        (pri_scaled.scale().x * 0.024).clamp(0.4, 2.2)
    } else {
        0.0
    };

    for ch in s.chars() {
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
fn render_fallback_block(text: &str, size: f32, color: PremulRgba) -> TextRenderOutput {
    let lines: Vec<&str> = text.split('\n').collect();
    let char_w = (size * 0.62).ceil() as u32;
    let line_h = (size * 1.3).ceil() as u32;
    let max_chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as u32;
    let w = (max_chars * char_w + 8).max(16);
    let h = (lines.len() as u32 * line_h + 8).max(16);
    let mut surf = TileSurface::new(w, h);
    for (li, line) in lines.iter().enumerate() {
        for (ci, ch) in line.chars().enumerate() {
            if ch.is_whitespace() {
                continue;
            }
            let x0 = (4 + ci as u32 * char_w) as i32;
            let y0 = (4 + li as u32 * line_h) as i32;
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
