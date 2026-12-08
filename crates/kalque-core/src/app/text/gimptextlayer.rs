//! 1:1 port of GIMP `app/text/gimptextlayer.c`:
//! `PsdTextStyleRun`, `PsdTextLayerInfo`, and 2x3 affine multi-run rich text layer rasterizer (`render_psd_text_layer`).

use super::gimptextlayout::{render_rich_text_block, TextAlign, TextSpanSpec};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::core::gimpdrawable_transform::perspective_warp;
use crate::app::operations::layer_modes::{PremulRgba, Srgb8};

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
    /// Adobe ATE `Tracking` in 1/1000 em (`letter_spacing_px = (tracking as f32 / 1000.0) * font_size`).
    pub tracking: i32,
}

impl Default for PsdTextStyleRun {
    fn default() -> Self {
        Self {
            char_len: 1,
            font_name: "NotoSans-Regular".to_string(),
            font_size: 24.0,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            fill_color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
            tracking: 0,
        }
    }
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
    /// East Asian vertical writing direction (`Ornt == "Vrtc"` / `WritingDirection == 2`).
    pub vertical: bool,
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
            vertical: false,
        }
    }
}

impl PsdTextLayerInfo {
    pub fn primary_font_size_px(&self) -> f32 {
        let base = self.runs.first().map_or(24.0, |r| r.font_size);
        let sy = self.transform[1].hypot(self.transform[3]) as f32;
        (base * if sy > 1e-4 { sy } else { 1.0 }).max(6.0)
    }

    /// Convert `PsdTextLayerInfo` runs into `Vec<TextSpanSpec>` at a given `pre_scale`.
    pub fn to_span_specs(&self, pre_scale: f32) -> Vec<TextSpanSpec> {
        let chars: Vec<char> = self.text.chars().collect();
        if chars.is_empty() {
            return Vec::new();
        }
        if self.runs.is_empty() {
            return vec![TextSpanSpec {
                text: self.text.clone(),
                font_name: String::new(),
                px_size: (24.0 * pre_scale).clamp(6.0, 512.0),
                weight: 400,
                italic: false,
                underline: false,
                strikethrough: false,
                color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
                letter_spacing: 0.0,
            }];
        }

        let mut spans = Vec::with_capacity(self.runs.len());
        let mut cursor = 0_usize;
        for r in &self.runs {
            if cursor >= chars.len() {
                break;
            }
            let take = r.char_len.min(chars.len() - cursor);
            if take == 0 {
                continue;
            }
            let sub: String = chars[cursor..cursor + take].iter().collect();
            cursor += take;
            if sub.is_empty() {
                continue;
            }
            let px_sz = (r.font_size * pre_scale).clamp(6.0, 512.0);
            let ls_px = (r.tracking as f32 / 1000.0) * px_sz;
            spans.push(TextSpanSpec {
                text: sub,
                font_name: r.font_name.clone(),
                px_size: px_sz,
                weight: if r.bold { 700 } else { 400 },
                italic: r.italic,
                underline: r.underline,
                strikethrough: r.strikethrough,
                color: r.fill_color,
                letter_spacing: ls_px,
            });
        }
        if cursor < chars.len() {
            let tail: String = chars[cursor..].iter().collect();
            let r = self.runs.last().unwrap();
            let px_sz = (r.font_size * pre_scale).clamp(6.0, 512.0);
            let ls_px = (r.tracking as f32 / 1000.0) * px_sz;
            spans.push(TextSpanSpec {
                text: tail,
                font_name: r.font_name.clone(),
                px_size: px_sz,
                weight: if r.bold { 700 } else { 400 },
                italic: r.italic,
                underline: r.underline,
                strikethrough: r.strikethrough,
                color: r.fill_color,
                letter_spacing: ls_px,
            });
        }
        spans
    }
}

/// Reconstruct a crisp rasterized `TileSurface` + canvas `(x, y)` from `PsdTextLayerInfo`
/// (honoring multi-style runs, `Tracking`, vertical writing direction, underline/strikethrough,
/// paragraph justification, and full 2x3 `[xx, xy, yx, yy, tx, ty]` affine transform!).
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
    let sx = xx.hypot(xy).max(1e-4);
    let sy = yx.hypot(yy).max(1e-4);
    let pre_scale = sx.max(sy);

    let max_box_extent = info
        .box_bounds
        .map(|[l, t, r, b]| {
            if info.vertical {
                ((b - t) * sy) as f32
            } else {
                ((r - l) * sx) as f32
            }
        })
        .filter(|&ext| ext > 12.0);

    let spans = info.to_span_specs(pre_scale as f32);
    let out = render_rich_text_block(
        &spans,
        max_box_extent,
        info.line_height_mult.clamp(0.8, 4.0),
        info.align,
        info.vertical,
    );
    let base_surf = out.surface;
    let lines = out.line_count.max(1);

    let primary_ascent = f64::from(info.runs.first().map_or(24.0, |r| r.font_size)) * 0.82;
    let origin_y_local = if info.box_bounds.is_some() || info.vertical {
        0.0
    } else {
        -primary_ascent
    };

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
