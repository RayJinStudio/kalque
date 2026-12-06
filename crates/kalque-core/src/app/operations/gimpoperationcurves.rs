//! 1:1 port of GIMP `app/operations/gimpoperationcurves.c` & `app/core/gimpcurve.c`.

use crate::app::core::gimpbuffer::TileSurface;
use super::layer_modes::gimp_color_space::map_perceptual_srgb;

#[derive(Debug, Clone, PartialEq)]
pub struct PsdCurvesSpec {
    /// `[0] = Master RGB`, `[1] = Red`, `[2] = Green`, `[3] = Blue`; each stores `(input_0_255, output_0_255)` knots.
    pub curves: [Vec<(f32, f32)>; 4],
}

impl Default for PsdCurvesSpec {
    fn default() -> Self {
        let id = vec![(0.0, 0.0), (255.0, 255.0)];
        Self {
            curves: [id.clone(), id.clone(), id.clone(), id],
        }
    }
}

/// Build a 1024-sample monotone Fritsch-Carlson cubic Hermite LUT over `[0.0, 1.0]` from `(0..255, 0..255)` knots.
pub(crate) fn build_monotone_curve_lut(raw_pts: &[(f32, f32)]) -> [f32; 1024] {
    let mut lut = [0.0_f32; 1024];
    let mut pts: Vec<(f32, f32)> = raw_pts
        .iter()
        .map(|&(x, y)| ((x / 255.0).clamp(0.0, 1.0), (y / 255.0).clamp(0.0, 1.0)))
        .collect();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-4);

    if pts.is_empty() {
        for (i, v) in lut.iter_mut().enumerate() {
            *v = i as f32 / 1023.0;
        }
        return lut;
    }
    if pts.len() == 1 {
        lut.fill(pts[0].1);
        return lut;
    }

    let n = pts.len();
    let mut dx = vec![0.0_f32; n - 1];
    let mut sec = vec![0.0_f32; n - 1];
    for i in 0..n - 1 {
        dx[i] = (pts[i + 1].0 - pts[i].0).max(1e-5);
        sec[i] = (pts[i + 1].1 - pts[i].1) / dx[i];
    }

    let mut m = vec![0.0_f32; n];
    m[0] = sec[0];
    m[n - 1] = sec[n - 2];
    for i in 1..n - 1 {
        if sec[i - 1] * sec[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            m[i] = 0.5 * (sec[i - 1] + sec[i]);
        }
    }
    // Fritsch-Carlson monotonicity clamp (`alpha^2 + beta^2 <= 9`)
    for i in 0..n - 1 {
        if sec[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / sec[i];
            let b = m[i + 1] / sec[i];
            let r2 = a * a + b * b;
            if r2 > 9.0 {
                let tau = 3.0 / r2.sqrt();
                m[i] = tau * a * sec[i];
                m[i + 1] = tau * b * sec[i];
            }
        }
    }

    let mut seg = 0_usize;
    for (idx, out_val) in lut.iter_mut().enumerate() {
        let x = idx as f32 / 1023.0;
        if x <= pts[0].0 {
            *out_val = pts[0].1;
            continue;
        }
        if x >= pts[n - 1].0 {
            *out_val = pts[n - 1].1;
            continue;
        }
        while seg + 1 < n - 1 && x > pts[seg + 1].0 {
            seg += 1;
        }
        let h = dx[seg];
        let t = ((x - pts[seg].0) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        *out_val = (h00 * pts[seg].1 + h10 * h * m[seg] + h01 * pts[seg + 1].1 + h11 * h * m[seg + 1])
            .clamp(0.0, 1.0);
    }
    lut
}

#[inline]
pub(crate) fn sample_lut_1024(lut: &[f32; 1024], x: f32) -> f32 {
    let pos = x.clamp(0.0, 1.0) * 1023.0;
    let idx = pos.floor() as usize;
    if idx >= 1023 {
        lut[1023]
    } else {
        let frac = pos - idx as f32;
        lut[idx] + (lut[idx + 1] - lut[idx]) * frac
    }
}

/// Exact `gimp_curve_calculate` + `gimp_curve_plot` (`app/core/gimpcurve.c` lines 1130–1315):
/// Evaluates a 1024-sample cubic Bézier spline in perceptual sRGB (`R'G'B'`) using GIMP's exact
/// 4-point neighbor chord-parallel tangent formulas!
pub fn apply_curves(src: &TileSurface, points: &[(f32, f32)]) -> TileSurface {
    const N_SAMPLES: usize = 1024;
    let mut pts: Vec<(f64, f64)> = points
        .iter()
        .map(|&(x, y)| ((f64::from(x) / 255.0).clamp(0.0, 1.0), (f64::from(y) / 255.0).clamp(0.0, 1.0)))
        .collect();
    if pts.is_empty() {
        return src.clone();
    }
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut lut = vec![0.0_f32; N_SAMPLES];
    let scale = (N_SAMPLES - 1) as f64;

    // Boundary flat extensions before first control point & after last control point (`gimpcurve.c` lines 1152–1162)
    let first_idx = (pts[0].0 * scale).round() as usize;
    for item in lut.iter_mut().take(first_idx.min(N_SAMPLES)) {
        *item = pts[0].1 as f32;
    }
    let last_pt = pts[pts.len() - 1];
    let last_idx = (last_pt.0 * scale).round() as usize;
    for item in lut.iter_mut().skip(last_idx.min(N_SAMPLES)) {
        *item = last_pt.1 as f32;
    }

    // Plot each interior span `[p2, p3]` with neighbor context `(p1, p4)` (`gimp_curve_plot`)
    for i in 0..pts.len().saturating_sub(1) {
        let p1 = i.saturating_sub(1);
        let p2 = i;
        let p3 = i + 1;
        let p4 = (i + 2).min(pts.len() - 1);

        let (x0, y0) = pts[p2];
        let (x3, y3) = pts[p3];
        let dx = x3 - x0;
        let dy = y3 - y0;
        if dx <= 1e-6 {
            let idx = (x0 * scale).round() as usize;
            if idx < N_SAMPLES {
                lut[idx] = y3 as f32;
            }
            continue;
        }

        let (y1, y2) = if p1 == p2 && p3 == p4 {
            (y0 + dy / 3.0, y0 + dy * 2.0 / 3.0)
        } else if p1 == p2 && p3 != p4 {
            let slope = (pts[p4].1 - y0) / (pts[p4].0 - x0).max(1e-6);
            let y2_v = y3 - slope * dx / 3.0;
            let y1_v = y0 + (y2_v - y0) / 2.0;
            (y1_v, y2_v)
        } else if p1 != p2 && p3 == p4 {
            let slope = (y3 - pts[p1].1) / (x3 - pts[p1].0).max(1e-6);
            let y1_v = y0 + slope * dx / 3.0;
            let y2_v = y3 + (y1_v - y3) / 2.0;
            (y1_v, y2_v)
        } else {
            let s_left = (y3 - pts[p1].1) / (x3 - pts[p1].0).max(1e-6);
            let s_right = (pts[p4].1 - y0) / (pts[p4].0 - x0).max(1e-6);
            (y0 + s_left * dx / 3.0, y3 - s_right * dx / 3.0)
        };

        let steps = (dx * scale).round() as usize;
        let base_idx = (x0 * scale).round() as usize;
        for step in 0..=steps {
            let t = (step as f64) / (dx * scale);
            let u = 1.0 - t;
            let y = y0 * u * u * u + 3.0 * y1 * u * u * t + 3.0 * y2 * u * t * t + y3 * t * t * t;
            let idx = base_idx + step;
            if idx < N_SAMPLES {
                lut[idx] = y.clamp(0.0, 1.0) as f32;
            }
        }
    }
    for &(x, y) in &pts {
        let idx = (x * scale).round() as usize;
        if idx < N_SAMPLES {
            lut[idx] = y as f32;
        }
    }

    let eval_lut = |v: f32| -> f32 {
        let pos = (v.clamp(0.0, 1.0) * (N_SAMPLES - 1) as f32).clamp(0.0, (N_SAMPLES - 1) as f32);
        let i0 = pos.floor() as usize;
        let i1 = (i0 + 1).min(N_SAMPLES - 1);
        let f = pos - i0 as f32;
        lut[i0] * (1.0 - f) + lut[i1] * f
    };

    map_perceptual_srgb(src, |[r, g, b]| [eval_lut(r), eval_lut(g), eval_lut(b)])
}

