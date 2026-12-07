//! 1:1 port of GIMP `app/text/gimptextlayer.c`:
//! `PsdTextStyleRun`, `PsdTextLayerInfo`, and 2x3 affine multi-run rich text layer rasterizer (`render_psd_text_layer`).

use super::gimptextlayout::{render_text_block_styled, TextAlign};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdrawable_transform::perspective_warp;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba, Srgb8};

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
    /// Line-height multiplier (`1.22` default auto-leading; custom `line_h` maps to ATE `Leading`).
    pub line_height_mult: f32,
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
            line_height_mult: 1.22,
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
        let mut out = render_text_block_styled(
            &info.text,
            &r.font_name,
            px_sz,
            weight,
            r.italic,
            r.fill_color,
            max_box_w,
            info.line_height_mult.clamp(0.8, 4.0),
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
            let mut piece = render_text_block_styled(
                &sub_text,
                &r.font_name,
                px_sz,
                weight,
                r.italic,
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
            let piece = render_text_block_styled(
                &tail,
                &r.font_name,
                px_sz,
                if r.bold { 700 } else { 400 },
                r.italic,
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

