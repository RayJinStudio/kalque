//! 1:1 port of GIMP `app/paint/gimppaintcore-stroke.c` & `app/core/gimpsymmetry.c`:
//! Arc-length polyline resampling, Catmull-Rom / cubic Bezier / circular arc splines, alpha-contour extraction & N-fold symmetry.

use crate::app::core::gimpbuffer::TileSurface;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BrushSpec {
    pub radius: f32,
    pub hardness: f32,
    /// Spacing as a fraction of brush **diameter** (`2 * radius`), matching GIMP (`0.10` = 10% of diameter).
    pub spacing: f32,
    pub aspect: f32,
    pub angle_deg: f32,
    pub jitter: f32,
    pub seed: u64,
}

impl Default for BrushSpec {
    fn default() -> Self {
        Self {
            radius: 14.0,
            hardness: 0.5,
            spacing: 0.10,
            aspect: 1.0,
            angle_deg: 0.0,
            jitter: 0.0,
            seed: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SymmetryMode {
    None,
    MirrorX,
    MirrorY,
    Mandala(u32),
    Tiling,
}

impl SymmetryMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        let low = s.trim().to_ascii_lowercase();
        match low.as_str() {
            "none" | "" => Ok(Self::None),
            "mirror_x" | "x" => Ok(Self::MirrorX),
            "mirror_y" | "y" => Ok(Self::MirrorY),
            "tiling" | "tile" | "wrap" => Ok(Self::Tiling),
            _ if low.starts_with("mandala:") => {
                let n: u32 = low[8..].parse().map_err(|_| format!("Invalid mandala count '{s}'"))?;
                Ok(Self::Mandala(n.clamp(2, 64)))
            }
            _ => Err(format!(
                "Unknown symmetry '{s}', expected none|mirror_x|mirror_y|tiling|mandala:N"
            )),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PaintTelemetry {
    pub dabs_applied: usize,
    pub tear_pixels: usize,
    pub max_seam_rms: f32,
    pub spine_preview: Vec<Vec<(f32, f32)>>,
    pub resolved_font: Option<String>,
    pub font_fallback_note: Option<String>,
    pub missing_glyphs: usize,
}

/// Deterministic Xorshift64* PRNG for 100% byte-identical brush jitter across platforms.
pub(crate) struct Rng64(u64);
impl Rng64 {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub(crate) fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
        (v as f32) / ((1_u32 << 24) as f32)
    }
    pub(crate) fn signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

/// Exact `gauss()` helper from GIMP `app/core/gimpbrushgenerated.c` lines 390–406.
#[inline]
pub(crate) fn gimp_gauss_profile(mut f: f32) -> f32 {
    if f < -0.5 {
        f = -1.0 - f;
        return 2.0 * f * f;
    }
    if f < 0.5 {
        return 1.0 - 2.0 * f * f;
    }
    if f < 1.0 {
        f = 1.0 - f;
        return 2.0 * f * f;
    }
    0.0
}

/// Exact GIMP generated brush mask evaluation (`gimp_brush_generated_calc_lut` + `gimp_brush_generated_calc`,
/// `app/core/gimpbrushgenerated.c` lines 409–560):
/// - `exponent = 0.4 / (1.0 - hardness)` (or `1e6` as `hardness -> 1.0`)
/// - 8x oversampled 1px radial moving-average (`[d - 0.5, d + 0.5]`) for exact 1px anti-aliased hard edges
/// - `tx = c*dx - s*dy`, `ty = |s*dx + c*dy| * aspect_ratio` (`aspect >= 1.0` compresses minor axis `short_radius = r / aspect`).
#[inline]
pub fn brush_mask(dx: f32, dy: f32, r: f32, hardness: f32, aspect: f32, cos_a: f32, sin_a: f32) -> f32 {
    if r <= 0.25 {
        return 0.0;
    }
    let aspect_c = aspect.clamp(1.0, 20.0);
    let tx = dx * cos_a - dy * sin_a;
    let ty = (dx * sin_a + dy * cos_a).abs() * aspect_c;
    let d = tx.hypot(ty);
    if d >= r + 0.5 {
        return 0.0;
    }
    let h = hardness.clamp(0.0, 1.0);
    let exponent = if (1.0 - h) < 4e-7 {
        1_000_000.0
    } else {
        0.4 / (1.0 - h)
    };

    const OVERSAMPLING: usize = 8;
    let mut sum = 0.0_f32;
    for k in 0..OVERSAMPLING {
        let sample_d = (d - 0.5 + (k as f32 + 0.5) / OVERSAMPLING as f32).abs();
        if sample_d <= r {
            sum += gimp_gauss_profile((sample_d / r).powf(exponent));
        }
    }
    (sum / OVERSAMPLING as f32).clamp(0.0, 1.0)
}

#[inline]
pub(crate) fn taper_factor(u: f32, taper: (f32, f32)) -> f32 {
    let tin = taper.0.clamp(0.0, 0.49);
    let tout = taper.1.clamp(0.0, 0.49);
    let mut w = 1.0_f32;
    if tin > 1e-4 && u < tin {
        let t = u / tin;
        w *= t * (2.0 - t);
    }
    if tout > 1e-4 && u > 1.0 - tout {
        let t = (1.0 - u) / tout;
        w *= t * (2.0 - t);
    }
    w.clamp(0.05, 1.0)
}

/// Generate smooth Catmull-Rom spline polyline through control points.
pub fn sample_catmull_rom(pts: &[(f32, f32)], segs_per_span: usize) -> Vec<(f32, f32)> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let segs = segs_per_span.max(8);
    let mut out = Vec::with_capacity((pts.len() - 1) * segs + 1);
    for i in 0..(pts.len() - 1) {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < pts.len() { pts[i + 2] } else { pts[pts.len() - 1] };
        for s in 0..segs {
            let t = s as f32 / segs as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1.0)
                    + (-p0.0 + p2.0) * t
                    + (2.0 * p0.0 - 5.0 * p1.0 + 4.0 * p2.0 - p3.0) * t2
                    + (-p0.0 + 3.0 * p1.0 - 3.0 * p2.0 + p3.0) * t3);
            let y = 0.5
                * ((2.0 * p1.1)
                    + (-p0.1 + p2.1) * t
                    + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                    + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
            out.push((x, y));
        }
    }
    if let Some(&last) = pts.last() {
        out.push(last);
    }
    out
}

pub fn sample_cubic_bezier(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p3: (f32, f32), segs: usize) -> Vec<(f32, f32)> {
    let n = segs.max(12);
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let b0 = u * u * u;
        let b1 = 3.0 * u * u * t;
        let b2 = 3.0 * u * t * t;
        let b3 = t * t * t;
        out.push((
            b0 * p0.0 + b1 * c1.0 + b2 * c2.0 + b3 * p3.0,
            b0 * p0.1 + b1 * c1.1 + b2 * c2.1 + b3 * p3.1,
        ));
    }
    out
}

pub fn sample_arc(center: (f32, f32), r: f32, start_deg: f32, end_deg: f32, segs: usize) -> Vec<(f32, f32)> {
    let n = segs.max(16);
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let ang = (start_deg + (end_deg - start_deg) * t).to_radians();
        out.push((center.0 + r * ang.cos(), center.1 + r * ang.sin()));
    }
    out
}

/// Extract ordered alpha-boundary contour tracks (`along_alpha`) for edge softening or rim-light strokes.
pub fn extract_alpha_contours(surf: &TileSurface, side: &str, normal_offset: f32) -> Vec<Vec<(f32, f32)>> {
    let w = surf.width as i32;
    let h = surf.height as i32;
    let side_low = side.trim().to_ascii_lowercase();
    let mut boundary_pts: Vec<(f32, f32, f32)> = Vec::new();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let a = surf.get(x, y).0[3];
            if a < 0.45 {
                continue;
            }
            let a_l = surf.get(x - 1, y).0[3];
            let a_r = surf.get(x + 1, y).0[3];
            let a_u = surf.get(x, y - 1).0[3];
            let a_d = surf.get(x, y + 1).0[3];
            if a_l >= 0.45 && a_r >= 0.45 && a_u >= 0.45 && a_d >= 0.45 {
                continue;
            }
            let gx = a_r - a_l;
            let gy = a_d - a_u;
            let glen = (gx * gx + gy * gy).sqrt();
            if glen < 1e-4 {
                continue;
            }
            let nx = -gx / glen;
            let ny = -gy / glen;
            let keep = match side_low.as_str() {
                "all" | "" => true,
                "top_left" => nx + ny < -0.25,
                "top_right" => nx - ny > 0.25,
                "bottom_left" => -nx + ny > 0.25,
                "bottom_right" => nx + ny > 0.25,
                "top" => ny < -0.35,
                "bottom" => ny > 0.35,
                "left" => nx < -0.35,
                "right" => nx > 0.35,
                _ => true,
            };
            if keep {
                let px = x as f32 + 0.5 + nx * normal_offset;
                let py = y as f32 + 0.5 + ny * normal_offset;
                let theta = (py - cy).atan2(px - cx);
                boundary_pts.push((theta, px, py));
            }
        }
    }
    if boundary_pts.is_empty() {
        return Vec::new();
    }
    boundary_pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut chains: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut cur: Vec<(f32, f32)> = Vec::new();
    for (_, px, py) in boundary_pts {
        if let Some(&(lx, ly)) = cur.last() {
            let dist = (px - lx).hypot(py - ly);
            if dist < 2.2 {
                continue;
            }
            if dist > 16.0 {
                if cur.len() >= 3 {
                    chains.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            }
        }
        cur.push((px, py));
    }
    if cur.len() >= 3 {
        chains.push(cur);
    }
    chains
}

/// Resample polyline at uniform arc-length intervals `step_px`, returning `(x, y, normalized_u)`.
pub(crate) fn resample_arc_length(poly: &[(f32, f32)], step_px: f32) -> Vec<(f32, f32, f32)> {
    if poly.is_empty() {
        return Vec::new();
    }
    if poly.len() == 1 {
        return vec![(poly[0].0, poly[0].1, 0.5)];
    }
    let mut cum = Vec::with_capacity(poly.len());
    cum.push(0.0_f32);
    for w in poly.windows(2) {
        let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        cum.push(cum.last().copied().unwrap_or(0.0) + d);
    }
    let total = cum.last().copied().unwrap_or(0.0);
    if total < 1e-4 {
        return vec![(poly[0].0, poly[0].1, 0.5)];
    }
    let step = step_px.max(0.5);
    let n_steps = (total / step).ceil() as usize;
    let mut out = Vec::with_capacity(n_steps + 1);
    let mut seg = 0_usize;
    for i in 0..=n_steps {
        let target_s = (i as f32 * step).min(total);
        while seg + 1 < cum.len() - 1 && cum[seg + 1] < target_s {
            seg += 1;
        }
        let s0 = cum[seg];
        let s1 = cum[seg + 1];
        let t = if s1 > s0 { (target_s - s0) / (s1 - s0) } else { 0.0 };
        let x = poly[seg].0 + (poly[seg + 1].0 - poly[seg].0) * t;
        let y = poly[seg].1 + (poly[seg + 1].1 - poly[seg].1) * t;
        out.push((x, y, target_s / total));
    }
    out
}

pub(crate) fn expand_symmetry(
    chains: &[Vec<(f32, f32)>],
    w: u32,
    h: u32,
    sym: SymmetryMode,
) -> Vec<Vec<(f32, f32)>> {
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let mut out = Vec::new();
    for ch in chains {
        match sym {
            SymmetryMode::None | SymmetryMode::Tiling => out.push(ch.clone()),
            SymmetryMode::MirrorX => {
                out.push(ch.clone());
                out.push(ch.iter().map(|&(x, y)| (w as f32 - x, y)).collect());
            }
            SymmetryMode::MirrorY => {
                out.push(ch.clone());
                out.push(ch.iter().map(|&(x, y)| (x, h as f32 - y)).collect());
            }
            SymmetryMode::Mandala(n) => {
                for k in 0..n {
                    let ang = std::f32::consts::TAU * (k as f32) / (n as f32);
                    let ca = ang.cos();
                    let sa = ang.sin();
                    out.push(
                        ch.iter()
                            .map(|&(x, y)| {
                                let dx = x - cx;
                                let dy = y - cy;
                                (cx + dx * ca - dy * sa, cy + dx * sa + dy * ca)
                            })
                            .collect(),
                    );
                }
            }
        }
    }
    out
}

/// Compute per-sample `(cumulative_dist_px, normalized_velocity_0_1, tangent_rad)` for `PaintDynamicsSpec`.
/// Simulated velocity slows down naturally around high-curvature bends and accelerates along straight runs.
pub(crate) fn compute_sample_kinematics(
    samples: &[(f32, f32, f32)],
    raw_chain: &[(f32, f32)],
) -> Vec<(f32, f32, f32)> {
    let n = samples.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        let ang = if raw_chain.len() >= 2 {
            (raw_chain[1].1 - raw_chain[0].1).atan2(raw_chain[1].0 - raw_chain[0].0)
        } else {
            0.0
        };
        return vec![(0.0, 0.5, ang)];
    }

    let mut cum_dist = vec![0.0_f32; n];
    for i in 1..n {
        cum_dist[i] = cum_dist[i - 1]
            + (samples[i].0 - samples[i - 1].0).hypot(samples[i].1 - samples[i - 1].1);
    }

    let mut tangents = vec![0.0_f32; n];
    for i in 0..n {
        let p0 = samples[i.saturating_sub(1)];
        let p1 = samples[(i + 1).min(n - 1)];
        tangents[i] = (p1.1 - p0.1).atan2(p1.0 - p0.0);
    }

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let i_prev = i.saturating_sub(2);
        let i_next = (i + 2).min(n - 1);
        let ds = (cum_dist[i_next] - cum_dist[i_prev]).max(1e-3);
        let mut d_ang = (tangents[i_next] - tangents[i_prev]).abs();
        if d_ang > std::f32::consts::PI {
            d_ang = std::f32::consts::TAU - d_ang;
        }
        let curvature = d_ang / ds; // rad / px
        // Low curvature -> fast stroke velocity (~0.9); tight turn -> slower velocity (~0.2)
        let corner_slowdown = (-curvature * 14.0).exp();
        let u = samples[i].2;
        let end_accel = (4.0 * u * (1.0 - u)).sqrt().clamp(0.35, 1.0);
        let vel = (0.15 + 0.85 * corner_slowdown * end_accel).clamp(0.0, 1.0);
        out.push((cum_dist[i], vel, tangents[i]));
    }
    out
}


