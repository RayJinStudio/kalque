//! 1:1 port of GIMP `app/core/gimpdrawable-fill.c` & `gimpdrawable-gradient.c`:
//! Analytic anti-aliased SDF rounded rectangles, ellipses, and linear/radial multi-stop gradients.

use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};

/// Render an anti-aliased rounded rectangle with optional border stroke.
pub fn render_rounded_rect(
    w: u32,
    h: u32,
    radius: f32,
    fill: Option<PremulRgba>,
    stroke: Option<PremulRgba>,
    stroke_width: f32,
) -> TileSurface {
    let pad = stroke_width.ceil().max(1.0) as u32 + 1;
    let total_w = w + pad * 2;
    let total_h = h + pad * 2;
    let mut surf = TileSurface::new(total_w, total_h);

    let hw = w as f32 * 0.5;
    let hh = h as f32 * 0.5;
    let cx = total_w as f32 * 0.5;
    let cy = total_h as f32 * 0.5;
    let r = radius.clamp(0.0, hw.min(hh));
    let half_sw = stroke_width.max(0.0) * 0.5;

    for y in 0..total_h as i32 {
        let py = (y as f32 + 0.5 - cy).abs();
        for x in 0..total_w as i32 {
            let px = (x as f32 + 0.5 - cx).abs();
            let qx = px - (hw - r);
            let qy = py - (hh - r);
            let out_dist = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r;

            let mut out_px = PremulRgba::TRANSPARENT;
            if let Some(fc) = fill {
                let fill_cov = (0.5 - out_dist).clamp(0.0, 1.0);
                if fill_cov > 0.0 {
                    out_px = fc.scale_alpha(fill_cov);
                }
            }
            if let (Some(sc), true) = (stroke, half_sw > 0.0) {
                let s_dist = out_dist.abs() - half_sw;
                let s_cov = (0.5 - s_dist).clamp(0.0, 1.0);
                if s_cov > 0.0 {
                    out_px = BlendMode::Normal.composite(sc.scale_alpha(s_cov), out_px);
                }
            }
            if out_px.0[3] > 1e-6 {
                surf.set(x, y, out_px);
            }
        }
    }
    surf
}

/// Render an anti-aliased ellipse (`rx`, `ry`).
pub fn render_ellipse(rx: f32, ry: f32, fill: PremulRgba) -> TileSurface {
    let rx = rx.max(1.0);
    let ry = ry.max(1.0);
    let w = (rx * 2.0).ceil() as u32 + 2;
    let h = (ry * 2.0).ceil() as u32 + 2;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let mut surf = TileSurface::new(w, h);
    for y in 0..h as i32 {
        let dy = (y as f32 + 0.5 - cy) / ry;
        for x in 0..w as i32 {
            let dx = (x as f32 + 0.5 - cx) / rx;
            let norm_d = (dx * dx + dy * dy).sqrt();
            let px_scale = rx.min(ry);
            let sdf = (norm_d - 1.0) * px_scale;
            let cov = (0.5 - sdf).clamp(0.0, 1.0);
            if cov > 0.0 {
                surf.set(x, y, fill.scale_alpha(cov));
            }
        }
    }
    surf
}

/// Render a linear or radial multi-stop gradient into `(w, h)`.
pub fn render_gradient(
    w: u32,
    h: u32,
    radial: bool,
    from: (f32, f32),
    to: (f32, f32),
    stops: &[(f32, PremulRgba)],
) -> TileSurface {
    let mut surf = TileSurface::new(w, h);
    if stops.is_empty() {
        return surf;
    }
    let mut sorted = stops.to_vec();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len_sq = (dx * dx + dy * dy).max(1e-5);
    let rad_len = len_sq.sqrt();

    for y in 0..h as i32 {
        let py = y as f32 + 0.5;
        for x in 0..w as i32 {
            let px = x as f32 + 0.5;
            let t = if radial {
                ((px - from.0).hypot(py - from.1) / rad_len).clamp(0.0, 1.0)
            } else {
                (((px - from.0) * dx + (py - from.1) * dy) / len_sq).clamp(0.0, 1.0)
            };
            let color = sample_stops(&sorted, t);
            if color.0[3] > 1e-6 {
                surf.set(x, y, color);
            }
        }
    }
    surf
}

fn sample_stops(stops: &[(f32, PremulRgba)], t: f32) -> PremulRgba {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for pair in stops.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            return c0.lerp(c1, (t - t0) / span);
        }
    }
    last.1
}

