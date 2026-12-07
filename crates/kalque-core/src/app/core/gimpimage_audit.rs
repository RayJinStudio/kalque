//! Automated visual quality auditor (`audit_scene` & `render_annotated_preview`) checking WCAG contrast,
//! canvas bounds clipping, safe-margin violations, text overlaps, and layer opacity sanity.

use super::gimpbuffer::TileSurface;
use super::gimpimage::CanvasScene;
use super::gimplayer::LayerKind;
use crate::app::operations::layer_modes::{wcag_contrast_ratio, BlendMode, PremulRgba, Srgb8};
use serde::{Deserialize, Serialize};


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerAudit {
    pub name: String,
    pub bbox: [i32; 4],
    pub fill_opacity: f32,
    pub active_styles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    pub overflow_pct: f32,
    pub wcag_ratio: Option<f32>,
    pub wcag_grade: Option<String>,
    pub subject_occlusion_pct: Option<f32>,
    pub tear_pixels: usize,
    pub max_seam_rms: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneLintReport {
    pub canvas_size: [u32; 2],
    pub visible_layers: usize,
    pub max_overflow_pct: f32,
    pub clip_pct: f32,
    pub total_tear_pixels: usize,
    pub max_seam_rms: f32,
    pub warnings: Vec<String>,
    pub layers: Vec<LayerAudit>,
}

impl SceneLintReport {
    pub fn has_strict_violations(&self) -> bool {
        self.max_overflow_pct > 2.0
    }

    /// Format compact ~95-token delta summary for MCP `eval` output.
    pub fn format_compact(&self, elapsed_ms: f64) -> String {
        let status = if self.warnings.is_empty() { "OK" } else { "WARN" };
        let mut out = format!(
            "{status} {elapsed_ms:.1}ms | {}x{} layers={} | OVF={:.1}% CLIP={:.2}% TEAR={} SEAM={:.3}",
            self.canvas_size[0],
            self.canvas_size[1],
            self.visible_layers,
            self.max_overflow_pct,
            self.clip_pct,
            self.total_tear_pixels,
            self.max_seam_rms
        );
        for l in &self.layers {
            out.push_str(&format!(
                "\n  +{} [{},{} {}x{}]",
                l.name, l.bbox[0], l.bbox[1], l.bbox[2], l.bbox[3]
            ));
            if l.overflow_pct > 0.05 {
                out.push_str(&format!(" OVF={:.1}%", l.overflow_pct));
            }
            if let (Some(r), Some(ref g)) = (l.wcag_ratio, &l.wcag_grade) {
                out.push_str(&format!(" WCAG={r:.1}({g})"));
            }
            if let Some(occ) = l.subject_occlusion_pct {
                out.push_str(&format!(" OCC={occ:.1}%"));
            }
            if l.tear_pixels > 0 {
                out.push_str(&format!(" TEAR={}px", l.tear_pixels));
            }
            if (l.fill_opacity - 1.0).abs() > 0.005 {
                out.push_str(&format!(" FILL={:.0}%", l.fill_opacity * 100.0));
            }
            if !l.active_styles.is_empty() {
                out.push_str(&format!(" FX=[{}]", l.active_styles.join(",")));
            }
        }
        for w in &self.warnings {
            out.push_str(&format!("\n  ! {w}"));
        }
        out
    }
}

pub fn audit_scene(scene: &CanvasScene) -> SceneLintReport {
    let st = &scene.current;
    let cw = st.width as i32;
    let ch = st.height as i32;
    let flattened = scene.flatten();

    // 1. Histogram CLIP check on flattened canvas
    let mut clipped_px = 0_usize;
    let total_px = (st.width as usize * st.height as usize).max(1);
    for y in 0..ch {
        for x in 0..cw {
            let [r, g, b, a] = flattened.get(x, y).to_straight_linear();
            if a > 0.5 && ((r >= 0.998 && g >= 0.998 && b >= 0.998) || (r <= 0.001 && g <= 0.001 && b <= 0.001)) {
                clipped_px += 1;
            }
        }
    }
    // Only count highlight overexposure clipping as warning; dark background is often intentional
    let mut hi_clip = 0_usize;
    for y in 0..ch {
        for x in 0..cw {
            let [r, g, b, a] = flattened.get(x, y).to_straight_linear();
            if a > 0.5 && r >= 0.998 && g >= 0.998 && b >= 0.998 {
                hi_clip += 1;
            }
        }
    }
    let _ = clipped_px;
    let clip_pct = (hi_clip as f32 / total_px as f32) * 100.0;

    let mut warnings = Vec::new();
    let mut layer_audits = Vec::new();
    let mut max_overflow_pct = 0.0_f32;
    let mut total_tear = 0_usize;
    let mut max_seam = 0.0_f32;

    // Identify primary raster subjects (`hero` or non-full-bleed raster layers) for OCC collision checks
    let subject_indices: Vec<usize> = st
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            l.visible
                && !l.is_helper
                && matches!(l.kind, LayerKind::Raster)
                && (l.surface.width < st.width || l.surface.height < st.height)
        })
        .map(|(i, _)| i)
        .collect();

    for (idx, layer) in st.layers.iter().enumerate() {
        if !layer.visible || layer.is_helper {
            continue;
        }
        let bbox = layer.canvas_bbox_with_doc(st.width, st.height);
        let is_full_bg = bbox[2] >= cw - 4 && bbox[3] >= ch - 4 && matches!(layer.kind, LayerKind::Raster | LayerKind::Shape | LayerKind::Background);

        // OVF: count non-transparent pixels falling outside `[0..cw, 0..ch]`
        let mut total_opaque = 0_usize;
        let mut out_canvas = 0_usize;
        for ly in 0..layer.surface.height as i32 {
            for lx in 0..layer.surface.width as i32 {
                if layer.surface.get(lx, ly).0[3] > 0.1 {
                    total_opaque += 1;
                    let gx = layer.x + lx;
                    let gy = layer.y + ly;
                    if gx < 0 || gy < 0 || gx >= cw || gy >= ch {
                        out_canvas += 1;
                    }
                }
            }
        }
        let overflow_pct = if !is_full_bg && total_opaque > 0 {
            (out_canvas as f32 / total_opaque as f32) * 100.0
        } else {
            0.0
        };
        max_overflow_pct = max_overflow_pct.max(overflow_pct);
        if overflow_pct > 2.0 {
            warnings.push(format!(
                "overflow({}={overflow_pct:.1}% outside {}x{} canvas)",
                layer.name, cw, ch
            ));
        }

        // WCAG & OCC for Text / Badge layers
        let (wcag_ratio, wcag_grade, occ_pct) = match &layer.kind {
            LayerKind::Text { font_size, .. } => {
                let bg_below = scene.flatten_prefix(idx);
                let mut fg_lum_sum = 0.0_f32;
                let mut fg_n = 0_usize;
                let mut bg_lums = Vec::new();
                for ly in (0..layer.surface.height as i32).step_by(2) {
                    for lx in (0..layer.surface.width as i32).step_by(2) {
                        let px = layer.surface.get(lx, ly);
                        if px.0[3] > 0.45 {
                            fg_lum_sum += px.relative_luminance();
                            fg_n += 1;
                            let gx = layer.x + lx;
                            let gy = layer.y + ly;
                            if gx >= 0 && gy >= 0 && gx < cw && gy < ch {
                                bg_lums.push(bg_below.get(gx, gy).relative_luminance());
                            }
                        }
                    }
                }
                let ratio = if fg_n > 0 && !bg_lums.is_empty() {
                    bg_lums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let fg_lum = fg_lum_sum / fg_n as f32;
                    // Worst-case 20th/80th percentile background luminance against foreground
                    let p20 = bg_lums[bg_lums.len() / 5];
                    let p80 = bg_lums[(bg_lums.len() * 4) / 5];
                    wcag_contrast_ratio(fg_lum, p20).min(wcag_contrast_ratio(fg_lum, p80))
                } else {
                    21.0
                };
                let min_req = if *font_size >= 24.0 { 3.0 } else { 4.5 };
                let grade = if ratio >= 7.0 {
                    "AAA"
                } else if ratio >= min_req {
                    "AA"
                } else {
                    warnings.push(format!(
                        "low_contrast({}={ratio:.2} < {min_req:.1})",
                        layer.name
                    ));
                    "FAIL"
                };

                // Subject occlusion (`OCC`)
                let mut text_box_px = 0_usize;
                let mut hit_subject = 0_usize;
                for gy in bbox[1].max(0)..(bbox[1] + bbox[3]).min(ch) {
                    for gx in bbox[0].max(0)..(bbox[0] + bbox[2]).min(cw) {
                        text_box_px += 1;
                        let overlaps = subject_indices.iter().any(|&si| {
                            let sl = &st.layers[si];
                            sl.surface.get(gx - sl.x, gy - sl.y).0[3] > 0.5
                        });
                        if overlaps {
                            hit_subject += 1;
                        }
                    }
                }
                let occ = if text_box_px > 0 {
                    (hit_subject as f32 / text_box_px as f32) * 100.0
                } else {
                    0.0
                };
                if occ > 15.0 {
                    warnings.push(format!("subject_occlusion({}={occ:.1}%)", layer.name));
                }
                (Some(ratio), Some(grade.to_string()), Some(occ))
            }
            _ => (None, None, None),
        };

        total_tear += layer.telemetry.tear_pixels;
        if layer.telemetry.tear_pixels > 16 {
            warnings.push(format!(
                "smudge_alpha_tear({}={}px)",
                layer.name, layer.telemetry.tear_pixels
            ));
        }
        max_seam = max_seam.max(layer.telemetry.max_seam_rms);
        if layer.telemetry.max_seam_rms > 0.18 {
            warnings.push(format!(
                "heal_seam_jump({}={:.2})",
                layer.name, layer.telemetry.max_seam_rms
            ));
        }

        let mut active_styles = if st.effects_visible {
            layer.styles.active_effect_names()
        } else {
            Vec::new()
        };
        if let LayerKind::Adjustment { ref spec } = layer.kind {
            active_styles.insert(0, spec.summary_tag().to_string());
        }
        if layer.vector_mask.as_ref().is_some_and(|v| !v.disabled) {
            active_styles.push("vmask".to_string());
        }
        collect_font_warnings_recursive(layer, &mut warnings);
        layer_audits.push(LayerAudit {
            name: layer.name.clone(),
            bbox,
            fill_opacity: layer.fill_opacity,
            active_styles,
            font: layer.telemetry.resolved_font.clone(),
            overflow_pct,
            wcag_ratio,
            wcag_grade,
            subject_occlusion_pct: occ_pct,
            tear_pixels: layer.telemetry.tear_pixels,
            max_seam_rms: layer.telemetry.max_seam_rms,
        });
    }

    if clip_pct > 5.0 {
        warnings.push(format!("highlight_clipping({clip_pct:.1}%)"));
    }

    SceneLintReport {
        canvas_size: [st.width, st.height],
        visible_layers: layer_audits.len(),
        max_overflow_pct,
        clip_pct,
        total_tear_pixels: total_tear,
        max_seam_rms: max_seam,
        warnings,
        layers: layer_audits,
    }
}

fn collect_font_warnings_recursive(layer: &super::gimplayer::Layer, warnings: &mut Vec<String>) {
    if !layer.visible || layer.is_helper {
        return;
    }
    if let Some(ref note) = layer.telemetry.font_fallback_note {
        warnings.push(format!("font_fallback({}: {note})", layer.name));
    }
    if layer.telemetry.missing_glyphs > 0 {
        warnings.push(format!(
            "missing_glyphs({}={} tofu chars)",
            layer.name, layer.telemetry.missing_glyphs
        ));
    }
    if let LayerKind::Group { ref children, .. } = layer.kind {
        for ch in children {
            collect_font_warnings_recursive(ch, warnings);
        }
    }
}

/// Render non-destructive visual debug overlay (`annotate = true`) showing safe zone, bboxes & brush spines.
pub fn render_annotated_preview(scene: &CanvasScene) -> TileSurface {
    let mut surf = scene.flatten();
    let st = &scene.current;
    let safe = st.safe_margin;
    let cw = st.width as i32;
    let ch = st.height as i32;

    let guide_cyan = Srgb8([56, 189, 248, 190]).to_premul_linear();
    let bbox_amber = Srgb8([251, 191, 36, 180]).to_premul_linear();
    let spine_magenta = Srgb8([244, 114, 182, 220]).to_premul_linear();

    // 1. Safe-zone dashed rectangle & PSD ruler guides (`1032`)
    draw_dashed_rect(&mut surf, safe, safe, cw - safe * 2, ch - safe * 2, guide_cyan);
    for g in &st.guides {
        let p = g.position_px.round() as i32;
        if g.vertical && p >= 0 && p < cw {
            draw_line(&mut surf, p, 0, p, (ch - 1).max(0), guide_cyan);
        } else if !g.vertical && p >= 0 && p < ch {
            draw_line(&mut surf, 0, p, (cw - 1).max(0), p, guide_cyan);
        }
    }

    // 2. Layer bounding boxes & brush stroke/smudge spines
    for layer in &st.layers {
        if !layer.visible || layer.is_helper {
            continue;
        }
        let [bx, by, bw, bh] = layer.canvas_bbox();
        if bw < cw - 8 || bh < ch - 8 {
            draw_dashed_rect(&mut surf, bx, by, bw, bh, bbox_amber);
        }
        for chain in &layer.telemetry.spine_preview {
            for seg in chain.windows(2) {
                draw_line(
                    &mut surf,
                    seg[0].0 as i32 + layer.x,
                    seg[0].1 as i32 + layer.y,
                    seg[1].0 as i32 + layer.x,
                    seg[1].1 as i32 + layer.y,
                    spine_magenta,
                );
            }
        }
    }
    surf
}

fn draw_dashed_rect(surf: &mut TileSurface, x: i32, y: i32, w: i32, h: i32, color: PremulRgba) {
    if w <= 1 || h <= 1 {
        return;
    }
    for i in 0..w {
        if (i / 6) % 2 == 0 {
            surf.blend_pixel(x + i, y, color, BlendMode::Normal);
            surf.blend_pixel(x + i, y + h - 1, color, BlendMode::Normal);
        }
    }
    for j in 0..h {
        if (j / 6) % 2 == 0 {
            surf.blend_pixel(x, y + j, color, BlendMode::Normal);
            surf.blend_pixel(x + w - 1, y + j, color, BlendMode::Normal);
        }
    }
}

fn draw_line(surf: &mut TileSurface, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: PremulRgba) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut step = 0_i32;
    loop {
        if (step / 4) % 2 == 0 {
            surf.blend_pixel(x0, y0, color, BlendMode::Normal);
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
        step += 1;
    }
}
