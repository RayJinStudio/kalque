//! 1:1 port of GIMP `app/text/gimptext-path.c` & `app/path/gimppath-warp.c`:
//! Arc-length curve parameterization, 2x supersampled rotated per-glyph baseline placement (`render_text_along_path`),
//! and continuous Frenet ribbon warping (`warp_surface_along_path`).

use super::gimptextlayout::{
    draw_glyph_styled, is_cjk, resolve_font_bundle, FontBundle, TextAlign, TextRenderOutput,
    TextSpanSpec,
};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::BlendMode;
use ab_glyph::{Font, GlyphId, PxScale, ScaleFont};

pub struct TextOnPathOutput {
    pub output: TextRenderOutput,
    pub offset_x: i32,
    pub offset_y: i32,
}

#[derive(Clone, Copy)]
struct CurveSample {
    s: f32,
    x: f32,
    y: f32,
    tx: f32,
    ty: f32,
}

fn build_arclength_table(poly: &[(f32, f32)]) -> Vec<CurveSample> {
    if poly.is_empty() {
        return Vec::new();
    }
    if poly.len() == 1 {
        return vec![CurveSample {
            s: 0.0,
            x: poly[0].0,
            y: poly[0].1,
            tx: 1.0,
            ty: 0.0,
        }];
    }
    let mut pts = Vec::with_capacity(poly.len());
    pts.push(poly[0]);
    for &p in &poly[1..] {
        let last = *pts.last().unwrap();
        if (p.0 - last.0).hypot(p.1 - last.1) > 1e-4 {
            pts.push(p);
        }
    }
    if pts.len() == 1 {
        return vec![CurveSample {
            s: 0.0,
            x: pts[0].0,
            y: pts[0].1,
            tx: 1.0,
            ty: 0.0,
        }];
    }

    let n = pts.len();
    let mut cum_s = vec![0.0_f32; n];
    for i in 1..n {
        cum_s[i] = cum_s[i - 1] + (pts[i].0 - pts[i - 1].0).hypot(pts[i].1 - pts[i - 1].1);
    }

    let mut table = Vec::with_capacity(n);
    for i in 0..n {
        let p_prev = pts[i.saturating_sub(1)];
        let p_next = pts[(i + 1).min(n - 1)];
        let dx = p_next.0 - p_prev.0;
        let dy = p_next.1 - p_prev.1;
        let len = dx.hypot(dy);
        let (tx, ty) = if len > 1e-5 {
            (dx / len, dy / len)
        } else {
            (1.0, 0.0)
        };
        table.push(CurveSample {
            s: cum_s[i],
            x: pts[i].0,
            y: pts[i].1,
            tx,
            ty,
        });
    }
    table
}

/// Evaluate `(x, y, tx, ty)` along an arc-length table, extrapolating linearly past `[0, total_len]`.
fn eval_curve_at(table: &[CurveSample], s: f32) -> (f32, f32, f32, f32) {
    if table.is_empty() {
        return (0.0, 0.0, 1.0, 0.0);
    }
    if table.len() == 1 {
        let c = table[0];
        return (c.x + s * c.tx, c.y + s * c.ty, c.tx, c.ty);
    }
    let first = table[0];
    if s <= 0.0 {
        return (first.x + s * first.tx, first.y + s * first.ty, first.tx, first.ty);
    }
    let last = *table.last().unwrap();
    if s >= last.s {
        let ds = s - last.s;
        return (last.x + ds * last.tx, last.y + ds * last.ty, last.tx, last.ty);
    }
    let idx = match table.binary_search_by(|c| c.s.partial_cmp(&s).unwrap_or(std::cmp::Ordering::Equal)) {
        Ok(i) => return (table[i].x, table[i].y, table[i].tx, table[i].ty),
        Err(i) => i.saturating_sub(1).min(table.len() - 2),
    };
    let a = table[idx];
    let b = table[idx + 1];
    let span = (b.s - a.s).max(1e-5);
    let t = ((s - a.s) / span).clamp(0.0, 1.0);
    let x = a.x + (b.x - a.x) * t;
    let y = a.y + (b.y - a.y) * t;
    let rtx = a.tx + (b.tx - a.tx) * t;
    let rty = a.ty + (b.ty - a.ty) * t;
    let tlen = rtx.hypot(rty).max(1e-5);
    (x, y, rtx / tlen, rty / tlen)
}

struct PlacedPathGlyph {
    span_idx: usize,
    ch: char,
    center_s: f32,
    advance: f32,
}

/// Render multi-span rich text along a parametric path (`line`, `spline`, `bezier`, `arc`)
/// using 2x supersampled inverse-bilinear rotated glyph rasterization.
pub fn render_text_along_path(
    spans: &[TextSpanSpec],
    chains: &[Vec<(f32, f32)>],
    align: TextAlign,
    path_offset: f32,
    baseline_shift: f32,
) -> TextOnPathOutput {
    let primary_chain = chains
        .iter()
        .find(|c| c.len() >= 2)
        .or_else(|| chains.first());
    let Some(poly) = primary_chain else {
        let fallback = super::gimptextlayout::render_rich_text_block(spans, None, 1.2, align, false);
        return TextOnPathOutput {
            output: fallback,
            offset_x: 0,
            offset_y: 0,
        };
    };

    let table = build_arclength_table(poly);
    let total_curve_len = table.last().map_or(0.0, |c| c.s);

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

    // Measure sequential glyph centers along path s-coordinate
    let mut placed: Vec<PlacedPathGlyph> = Vec::new();
    let mut pen_s = 0.0_f32;
    let mut missing_glyphs = 0_usize;

    for (s_idx, sp) in spans.iter().enumerate() {
        let Some(ref bundle) = bundles[s_idx] else {
            continue;
        };
        let size = sp.px_size.max(6.0);
        let scale = PxScale::from(size);
        let pri_sc = bundle.primary.vec.as_scaled(scale);
        let fb_sc = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale));
        let want_bold = sp.weight >= 600;
        let embolden = if want_bold && bundle.primary.weight < 550 {
            (size * 0.024).clamp(0.4, 2.2)
        } else {
            0.0
        };

        let mut prev_pri: Option<GlyphId> = None;
        for ch in sp.text.chars() {
            if ch == '\r' || ch == '\n' {
                continue;
            }
            if !placed.is_empty() {
                pen_s += sp.letter_spacing;
            }
            let pri_gid = pri_sc.glyph_id(ch);
            let adv = if pri_gid.0 != 0 || ch.is_whitespace() || ch.is_control() {
                if let Some(p) = prev_pri {
                    pen_s += pri_sc.kern(p, pri_gid);
                }
                prev_pri = Some(pri_gid);
                pri_sc.h_advance(pri_gid) + embolden
            } else if let Some(ref fb) = fb_sc {
                let fg = fb.glyph_id(ch);
                if fg.0 == 0 {
                    missing_glyphs += 1;
                }
                prev_pri = None;
                fb.h_advance(fg) + embolden
            } else {
                missing_glyphs += 1;
                prev_pri = None;
                pri_sc.h_advance(pri_gid)
            };

            placed.push(PlacedPathGlyph {
                span_idx: s_idx,
                ch,
                center_s: pen_s + adv * 0.5,
                advance: adv,
            });
            pen_s += adv;
        }
    }

    let text_total_len = pen_s.max(0.0);
    let align_shift = match align {
        TextAlign::Left => path_offset,
        TextAlign::Center => (total_curve_len - text_total_len) * 0.5 + path_offset,
        TextAlign::Right => (total_curve_len - text_total_len) + path_offset,
    };

    if placed.is_empty() {
        return TextOnPathOutput {
            output: TextRenderOutput {
                surface: TileSurface::new(4, 4),
                line_count: 1,
                resolved_font: first_family,
                resolved_psname: first_psname,
                span_psnames,
                fallback_note: first_fallback_note,
                missing_glyphs,
            },
            offset_x: poly[0].0.round() as i32,
            offset_y: poly[0].1.round() as i32,
        };
    }

    // Compute world-space bounding box across all placed glyphs
    let max_sz = spans
        .iter()
        .map(|s| s.px_size.max(6.0))
        .fold(24.0_f32, f32::max);
    let pad = (max_sz * 1.45 + baseline_shift.abs()).ceil() as i32 + 6;
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    for g in &placed {
        let (cx, cy, _, _) = eval_curve_at(&table, g.center_s + align_shift);
        min_x = min_x.min(cx);
        min_y = min_y.min(cy);
        max_x = max_x.max(cx);
        max_y = max_y.max(cy);
    }

    let ox = min_x.floor() as i32 - pad;
    let oy = min_y.floor() as i32 - pad;
    let surf_w = ((max_x.ceil() as i32 + pad) - ox).max(8) as u32;
    let surf_h = ((max_y.ceil() as i32 + pad) - oy).max(8) as u32;
    let mut surf = TileSurface::new(surf_w, surf_h);

    // Render each glyph at 2x supersampled resolution into a tight temporary buffer and rotate onto `surf`
    for g in &placed {
        if g.ch.is_whitespace() && !spans[g.span_idx].underline && !spans[g.span_idx].strikethrough {
            continue;
        }
        let sp = &spans[g.span_idx];
        let Some(ref bundle) = bundles[g.span_idx] else {
            continue;
        };
        let size = sp.px_size.max(6.0);
        let s2 = size * 2.0;
        let scale_2x = PxScale::from(s2);
        let pri_sc2 = bundle.primary.vec.as_scaled(scale_2x);
        let fb_sc2 = bundle.fallback.as_ref().map(|f| f.vec.as_scaled(scale_2x));
        let want_bold = sp.weight >= 600;

        let pri_gid = pri_sc2.glyph_id(g.ch);
        let (face, gid) = if pri_gid.0 != 0 || g.ch.is_whitespace() {
            (&bundle.primary, pri_gid)
        } else if let (Some(ref fb_f), Some(ref fb_s)) = (&bundle.fallback, &fb_sc2) {
            (fb_f, fb_s.glyph_id(g.ch))
        } else {
            (&bundle.primary, pri_gid)
        };

        let gw2 = (g.advance * 2.0 + s2 * 0.8).ceil().max(8.0) as u32;
        let gh2 = (s2 * 1.8).ceil().max(8.0) as u32;
        let anchor_x2 = gw2 as f32 * 0.5;
        let anchor_y2 = gh2 as f32 * 0.65;
        let mut stamp_2x = TileSurface::new(gw2, gh2);

        if !g.ch.is_whitespace() {
            let faux_b = want_bold && face.weight < 550;
            let faux_i = sp.italic && !face.slant.is_italic();
            draw_glyph_styled(
                &mut stamp_2x,
                face.vec.as_ref(),
                gid,
                scale_2x,
                anchor_x2 - g.advance,
                anchor_y2,
                s2,
                faux_b,
                faux_i,
                sp.color,
            );
        }
        if sp.underline || sp.strikethrough {
            let thick2 = (s2 * 0.065).round().clamp(2.0, 12.0) as i32;
            let x0 = ((anchor_x2 - g.advance - 1.0).floor() as i32).max(0);
            let x1 = ((anchor_x2 + g.advance + 1.0).ceil() as i32).min(gw2 as i32);
            if sp.underline {
                let uy = (anchor_y2 + s2 * 0.11).round() as i32;
                for dy in 0..thick2 {
                    let yy = (uy + dy).clamp(0, gh2 as i32 - 1);
                    for xx in x0..x1 {
                        stamp_2x.blend_pixel(xx, yy, sp.color, BlendMode::Normal);
                    }
                }
            }
            if sp.strikethrough {
                let sy = (anchor_y2 - s2 * 0.30).round() as i32;
                for dy in 0..thick2 {
                    let yy = (sy + dy).clamp(0, gh2 as i32 - 1);
                    for xx in x0..x1 {
                        stamp_2x.blend_pixel(xx, yy, sp.color, BlendMode::Normal);
                    }
                }
            }
        }

        let (px, py, tx, ty) = eval_curve_at(&table, g.center_s + align_shift);
        // Upward normal in screen space (+X right, +Y down) is `(ty, -tx)`; positive `baseline_shift` shifts above curve
        let base_cx = px + ty * baseline_shift - ox as f32;
        let base_cy = py - tx * baseline_shift - oy as f32;

        let rad = (gw2.max(gh2) as f32 * 0.36).ceil() as i32 + 2;
        let ix0 = (base_cx.floor() as i32 - rad).max(0);
        let ix1 = (base_cx.ceil() as i32 + rad).min(surf_w as i32 - 1);
        let iy0 = (base_cy.floor() as i32 - rad).max(0);
        let iy1 = (base_cy.ceil() as i32 + rad).min(surf_h as i32 - 1);

        for dst_y in iy0..=iy1 {
            let dy = dst_y as f32 + 0.5 - base_cy;
            for dst_x in ix0..=ix1 {
                let dx = dst_x as f32 + 0.5 - base_cx;
                // Inverse rotation `R(-theta)`: `gx = dx*tx + dy*ty`, `gy = -dx*ty + dy*tx`
                let local_x = dx * tx + dy * ty;
                let local_y = -dx * ty + dy * tx;
                let u2 = anchor_x2 + local_x * 2.0;
                let v2 = anchor_y2 + local_y * 2.0;
                if u2 >= 0.0 && v2 >= 0.0 && u2 <= gw2 as f32 && v2 <= gh2 as f32 {
                    let sampled = stamp_2x.sample_bilinear(u2, v2);
                    if sampled.0[3] > 1e-4 {
                        surf.blend_pixel(dst_x, dst_y, sampled, BlendMode::Normal);
                    }
                }
            }
        }
    }

    // Tight auto-crop so layer bounding box matches rendered curved glyphs cleanly
    if let Some([bx, by, bw, bh]) = surf.content_bbox(0.005) {
        let cropped = crate::app::core::gimpdrawable_transform::crop_surface(
            &surf,
            bx,
            by,
            bw.max(1) as u32,
            bh.max(1) as u32,
        );
        TextOnPathOutput {
            output: TextRenderOutput {
                surface: cropped,
                line_count: 1,
                resolved_font: first_family,
                resolved_psname: first_psname,
                span_psnames,
                fallback_note: first_fallback_note,
                missing_glyphs,
            },
            offset_x: ox + bx,
            offset_y: oy + by,
        }
    } else {
        TextOnPathOutput {
            output: TextRenderOutput {
                surface: surf,
                line_count: 1,
                resolved_font: first_family,
                resolved_psname: first_psname,
                span_psnames,
                fallback_note: first_fallback_note,
                missing_glyphs,
            },
            offset_x: ox,
            offset_y: oy,
        }
    }
}

/// Warp an arbitrary raster `TileSurface` along a parametric curve (`layer | on_path(...)` fallback for non-text layers).
pub fn warp_surface_along_path(
    src: &TileSurface,
    chains: &[Vec<(f32, f32)>],
    align: TextAlign,
    path_offset: f32,
    baseline_shift: f32,
) -> (TileSurface, i32, i32) {
    let Some(poly) = chains.iter().find(|c| c.len() >= 2) else {
        return (src.clone(), 0, 0);
    };
    let table = build_arclength_table(poly);
    let total_len = table.last().map_or(0.0, |c| c.s);
    let sw = src.width as f32;
    let sh = src.height as f32;
    let start_s = match align {
        TextAlign::Left => path_offset,
        TextAlign::Center => (total_len - sw) * 0.5 + path_offset,
        TextAlign::Right => (total_len - sw) + path_offset,
    };

    let half_h = sh * 0.5;
    let pad = (half_h + baseline_shift.abs()).ceil() as i32 + 6;
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    let steps = (sw.ceil() as usize).max(8);
    for i in 0..=steps {
        let s = start_s + (i as f32 / steps as f32) * sw;
        let (cx, cy, _, _) = eval_curve_at(&table, s);
        min_x = min_x.min(cx);
        min_y = min_y.min(cy);
        max_x = max_x.max(cx);
        max_y = max_y.max(cy);
    }

    let ox = min_x.floor() as i32 - pad;
    let oy = min_y.floor() as i32 - pad;
    let dw = ((max_x.ceil() as i32 + pad) - ox).max(4) as u32;
    let dh = ((max_y.ceil() as i32 + pad) - oy).max(4) as u32;
    let mut dst = TileSurface::new(dw, dh);

    // Forward-splat dense 0.5px samples from `src` onto `dst` using bilinear splatting or closest-point projection
    let n_samples = table.len();
    for py in 0..dh as i32 {
        let wy = oy as f32 + py as f32 + 0.5;
        for px in 0..dw as i32 {
            let wx = ox as f32 + px as f32 + 0.5;
            // Find closest segment on `table`
            let mut best_d2 = f32::MAX;
            let mut best_s = 0.0_f32;
            let mut best_n = 0.0_f32;
            for seg in 0..n_samples.saturating_sub(1) {
                let a = table[seg];
                let b = table[seg + 1];
                let vx = b.x - a.x;
                let vy = b.y - a.y;
                let seg_l2 = vx * vx + vy * vy;
                let t = if seg_l2 > 1e-6 {
                    (((wx - a.x) * vx + (wy - a.y) * vy) / seg_l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let qx = a.x + vx * t;
                let qy = a.y + vy * t;
                let dx = wx - qx;
                let dy = wy - qy;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_s = a.s + (b.s - a.s) * t;
                    let tx = a.tx + (b.tx - a.tx) * t;
                    let ty = a.ty + (b.ty - a.ty) * t;
                    let tl = tx.hypot(ty).max(1e-5);
                    best_n = -dx * (ty / tl) + dy * (tx / tl);
                }
            }
            let u = best_s - start_s;
            let v = half_h + best_n + baseline_shift;
            if u >= 0.0 && u <= sw && v >= 0.0 && v <= sh {
                let sampled = src.sample_bilinear(u, v);
                if sampled.0[3] > 1e-4 {
                    dst.set(px, py, sampled);
                }
            }
        }
    }

    if let Some([bx, by, bw, bh]) = dst.content_bbox(0.005) {
        let cropped = crate::app::core::gimpdrawable_transform::crop_surface(
            &dst,
            bx,
            by,
            bw.max(1) as u32,
            bh.max(1) as u32,
        );
        (cropped, ox + bx, oy + by)
    } else {
        (dst, ox, oy)
    }
}
