//! 1:1 port of GIMP `app/text/gimptextlayout.c` & `gimptextlayout-render.c`:
//! TrueType/OpenType glyph shaping (`ab_glyph`), CJK/Latin mixed line wrapping, and rounded `badge_pill` rendering.

use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdrawable_fill::render_rounded_rect;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use std::path::Path;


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
}

/// Discover a suitable system `.ttf` / `.ttc` / `.otf` font supporting CJK if text has non-ASCII chars.
fn load_best_font(requested: &str, needs_cjk: bool, bold: bool) -> Option<FontVec> {
    if !requested.is_empty() {
        if let Ok(bytes) = crate::app::core::gimpimagefile::read_asset_bytes(Path::new(requested)) {
            if let Ok(f) = FontVec::try_from_vec_and_index(bytes, 0) {
                return Some(f);
            }
        }
    }
    if let Some((font_bytes, idx)) = crate::app::core::gimpimagefile::vfs_get_default_font() {
        if let Ok(f) = FontVec::try_from_vec_and_index(font_bytes.clone(), idx)
            .or_else(|_| FontVec::try_from_vec_and_index(font_bytes, 0))
        {
            return Some(f);
        }
    }

    let cjk_candidates = [
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2_u32), // SC index
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2_u32),
        ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0_u32),
        ("/System/Library/Fonts/PingFang.ttc", 0_u32),
        ("C:/Windows/Fonts/msyh.ttc", 0_u32),
    ];
    let latin_bold = [
        ("/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", 0_u32),
        ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 0_u32),
        ("/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf", 0_u32),
    ];
    let latin_reg = [
        ("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", 0_u32),
        ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0_u32),
        ("/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf", 0_u32),
        ("/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", 0_u32),
    ];

    if needs_cjk || requested.to_ascii_lowercase().contains("cjk") {
        for (p, idx) in cjk_candidates {
            if let Ok(bytes) = std::fs::read(p) {
                if let Ok(f) = FontVec::try_from_vec_and_index(bytes.clone(), idx)
                    .or_else(|_| FontVec::try_from_vec_and_index(bytes, 0))
                {
                    return Some(f);
                }
            }
        }
    }

    let list = if bold { &latin_bold[..] } else { &latin_reg[..] };
    for (p, idx) in list.iter().chain(cjk_candidates.iter()) {
        if let Ok(bytes) = std::fs::read(p) {
            if let Ok(f) = FontVec::try_from_vec_and_index(bytes, *idx) {
                return Some(f);
            }
        }
    }
    None
}

fn is_cjk(ch: char) -> bool {
    let u = ch as u32;
    (0x2E80..=0x9FFF).contains(&u)
        || (0xAC00..=0xD7AF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFF00..=0xFFEF).contains(&u)
        || (0x3000..=0x303F).contains(&u)
}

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
    let size = px_size.max(8.0);
    let needs_cjk = text.chars().any(is_cjk);
    let bold = weight >= 600;

    let Some(font) = load_best_font(font_name, needs_cjk, bold) else {
        return render_fallback_block(text, size, color);
    };

    let scale = PxScale::from(size);
    let scaled = font.as_scaled(scale);
    let line_step = (size * line_height_mult.max(1.0)).ceil();
    let ascent = scaled.ascent();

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
            let tok_w = measure_run(&scaled, &tok);
            if !cur.is_empty() && cur_w + tok_w > limit && !tok.trim().is_empty() {
                lines.push(cur.trim_end().to_string());
                let trimmed = tok.trim_start().to_string();
                cur_w = measure_run(&scaled, &trimmed);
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

    let line_widths: Vec<f32> = lines.iter().map(|l| measure_run(&scaled, l)).collect();
    let block_w = line_widths
        .iter()
        .copied()
        .fold(0.0_f32, f32::max)
        .max(max_width.unwrap_or(0.0).min(
            line_widths.iter().copied().fold(0.0_f32, f32::max),
        ))
        .ceil() as u32
        + 8;
    let block_h = ((lines.len() as f32 * line_step).ceil() as u32 + 8).max(size.ceil() as u32 + 4);
    let mut surf = TileSurface::new(block_w.max(4), block_h.max(4));

    for (idx, line) in lines.iter().enumerate() {
        let lw = line_widths[idx];
        let x_start = match align {
            TextAlign::Left => 2.0,
            TextAlign::Center => ((block_w as f32 - lw) * 0.5).max(2.0),
            TextAlign::Right => (block_w as f32 - lw - 2.0).max(2.0),
        };
        let baseline_y = 2.0 + idx as f32 * line_step + ascent;
        let mut pen_x = x_start;
        let mut prev_gid = None;
        for ch in line.chars() {
            let gid = scaled.glyph_id(ch);
            if let Some(prev) = prev_gid {
                pen_x += scaled.kern(prev, gid);
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    if cov > 0.005 {
                        let px = bounds.min.x as i32 + gx as i32;
                        let py = bounds.min.y as i32 + gy as i32;
                        surf.blend_pixel(px, py, color.scale_alpha(cov), BlendMode::Normal);
                    }
                });
            }
            pen_x += scaled.h_advance(gid);
            prev_gid = Some(gid);
        }
    }

    TextRenderOutput {
        surface: surf,
        line_count: lines.len(),
    }
}

fn measure_run<F: Font>(scaled: &ab_glyph::PxScaleFont<&F>, s: &str) -> f32 {
    let mut w = 0.0_f32;
    let mut prev = None;
    for ch in s.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            w += scaled.kern(p, gid);
        }
        w += scaled.h_advance(gid);
        prev = Some(gid);
    }
    w
}

fn tokenize_wrappable(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for ch in s.chars() {
        if is_cjk(ch) {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            out.push(ch.to_string());
        } else if ch.is_whitespace() {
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
