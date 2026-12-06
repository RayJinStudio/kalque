//! GIMP-parity Headless Brush (`gimpbrushgenerated.c`), Wet/Dry Smudge (`gimpsmudge.c` + `gimp-gegl-loops.cc`),
//! Perceptual Red-Black SOR Laplace Heal (`gimpheal.c`), Dodge/Burn (`gimpdodgeburn.c`), Convolve (`gimpconvolve.c`), and Texture Brush Engine.

use crate::color::{BlendMode, PremulRgba};
use crate::tile::TileSurface;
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
}

impl SymmetryMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        let low = s.trim().to_ascii_lowercase();
        match low.as_str() {
            "none" | "" => Ok(Self::None),
            "mirror_x" | "x" => Ok(Self::MirrorX),
            "mirror_y" | "y" => Ok(Self::MirrorY),
            _ if low.starts_with("mandala:") => {
                let n: u32 = low[8..].parse().map_err(|_| format!("Invalid mandala count '{s}'"))?;
                Ok(Self::Mandala(n.clamp(2, 64)))
            }
            _ => Err(format!("Unknown symmetry '{s}', expected none|mirror_x|mirror_y|mandala:N")),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PaintTelemetry {
    pub dabs_applied: usize,
    pub tear_pixels: usize,
    pub max_seam_rms: f32,
    pub spine_preview: Vec<Vec<(f32, f32)>>,
}

/// Deterministic Xorshift64* PRNG for 100% byte-identical brush jitter across platforms.
struct Rng64(u64);
impl Rng64 {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
        (v as f32) / ((1_u32 << 24) as f32)
    }
    fn signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

/// Exact `gauss()` helper from GIMP `app/core/gimpbrushgenerated.c` lines 390–406.
#[inline]
fn gimp_gauss_profile(mut f: f32) -> f32 {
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
fn taper_factor(u: f32, taper: (f32, f32)) -> f32 {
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
fn resample_arc_length(poly: &[(f32, f32)], step_px: f32) -> Vec<(f32, f32, f32)> {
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

fn expand_symmetry(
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
            SymmetryMode::None => out.push(ch.clone()),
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

/// Paint brush stroke along curves using GIMP's diameter-based spacing (`2 * r * spacing`) and generated brush LUT.
pub fn paint_stroke(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    color: PremulRgba,
    mode: BlendMode,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let mut rng = Rng64::new(brush.seed);
    let ang = brush.angle_deg.to_radians();
    let (cos_a, sin_a) = (ang.cos(), ang.sin());
    let step = (2.0 * brush.radius * brush.spacing.max(0.01)).max(0.75);

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        for (sx, sy, u) in samples {
            let tf = taper_factor(u, taper);
            let r = (brush.radius * tf * (1.0 + brush.jitter * 0.25 * rng.signed())).max(0.5);
            let cx = sx + brush.jitter * brush.radius * rng.signed();
            let cy = sy + brush.jitter * brush.radius * rng.signed();
            let ir = r.ceil() as i32 + 1;
            let x0 = (cx.floor() as i32 - ir).max(0);
            let x1 = (cx.ceil() as i32 + ir).min(surf.width as i32 - 1);
            let y0 = (cy.floor() as i32 - ir).max(0);
            let y1 = (cy.ceil() as i32 + ir).min(surf.height as i32 - 1);
            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
                for px in x0..=x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let w = brush_mask(dx, dy, r, brush.hardness, brush.aspect, cos_a, sin_a);
                    if w > 1e-4 {
                        surf.blend_pixel(px, py, color.scale_alpha(w * tf), mode);
                    }
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// Exact `gimp_gegl_smudge_with_paint_blend` (`app/gegl/gimp-gegl-loops.cc`):
/// Alpha-weighted straight-linear blend with optional `no_erasing_src2`.
#[inline]
fn gimp_smudge_blend_straight(
    src1: [f32; 4],
    src1_rate: f32,
    src2: [f32; 4],
    src2_rate: f32,
    no_erasing_src2: bool,
) -> [f32; 4] {
    let orig_src2_a = src2[3];
    let a1 = src1_rate * src1[3];
    let a2 = src2_rate * orig_src2_a;
    let mut res_a = a1 + a2;
    if res_a <= 1e-7 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let inv_a = 1.0 / res_a;
    let r = (src1[0] * a1 + src2[0] * a2) * inv_a;
    let g = (src1[1] * a1 + src2[1] * a2) * inv_a;
    let b = (src1[2] * a1 + src2[2] * a2) * inv_a;
    if no_erasing_src2 {
        res_a = res_a.max(orig_src2_a);
    }
    [r, g, b, res_a.clamp(0.0, 1.0)]
}

/// GIMP-parity Wet/Dry Smudge (`app/paint/gimpsmudge.c` + `gimp_gegl_smudge_with_paint` + `gimp:replace`):
/// Operates in straight linear `RGBA float` with exact alpha-weighted blending and `no_erasing` support.
#[allow(clippy::too_many_arguments)]
pub fn paint_smudge(
    surf: &mut TileSurface,
    merged_ref: Option<&TileSurface>,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    rate: f32,
    flow: f32,
    brush_color: Option<PremulRgba>,
    no_erasing: bool,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    let rate_c = rate.clamp(0.0, 1.0);
    let flow_c = flow.clamp(0.0, 1.0);
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let ang = brush.angle_deg.to_radians();
    let (cos_a, sin_a) = (ang.cos(), ang.sin());
    let ir = brush.radius.ceil() as i32 + 1;
    let dim = (ir * 2 + 1) as usize;
    let step = (2.0 * brush.radius * brush.spacing.max(0.01)).max(0.75);
    let bc_straight = brush_color.map(PremulRgba::to_straight_linear);
    let brush_a = bc_straight.map_or(0.0, |c| flow_c * c[3]);

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        if samples.is_empty() {
            continue;
        }
        // Initialize straight-linear RGBA accumulator under initial painthit (`gimp_smudge_start`)
        let mut accum = vec![[0.0_f32; 4]; dim * dim];
        let (sx0, sy0, _) = samples[0];
        let src_pick = merged_ref.unwrap_or(surf);
        for ay in 0..dim {
            let fy = sy0 + (ay as i32 - ir) as f32;
            for ax in 0..dim {
                let fx = sx0 + (ax as i32 - ir) as f32;
                accum[ay * dim + ax] = src_pick.sample_bilinear(fx, fy).to_straight_linear();
            }
        }

        for &(sx, sy, u) in &samples[1..] {
            let tf = taper_factor(u, taper);
            let r = (brush.radius * tf).max(0.5);
            for ay in 0..dim {
                let off_y = (ay as i32 - ir) as f32;
                let py = (sy + off_y).round() as i32;
                if py < 0 || py >= surf.height as i32 {
                    continue;
                }
                for ax in 0..dim {
                    let off_x = (ax as i32 - ir) as f32;
                    let px = (sx + off_x).round() as i32;
                    if px < 0 || px >= surf.width as i32 {
                        continue;
                    }
                    let idx = ay * dim + ax;
                    let under_premul = surf.get(px, py);
                    let canvas_px = if let Some(mref) = merged_ref {
                        mref.get(px, py).to_straight_linear()
                    } else {
                        under_premul.to_straight_linear()
                    };

                    // Step 1: `gimp_gegl_smudge_with_paint_blend(accum, rate, canvas, 1 - rate, accum, no_erasing)`
                    let next_acc = gimp_smudge_blend_straight(
                        accum[idx],
                        rate_c,
                        canvas_px,
                        1.0 - rate_c,
                        no_erasing,
                    );
                    accum[idx] = next_acc;

                    let mask_w = brush_mask(off_x, off_y, r, brush.hardness, brush.aspect, cos_a, sin_a);
                    if mask_w <= 1e-4 {
                        continue;
                    }

                    // Step 2: `gimp_gegl_smudge_with_paint_blend(brush_color, flow, accum, 1 - flow, paint, no_erasing)`
                    let paint_straight = match (bc_straight, brush_a > 1e-6) {
                        (Some(bc), true) => {
                            gimp_smudge_blend_straight(bc, flow_c, next_acc, 1.0 - flow_c, no_erasing)
                        }
                        _ => next_acc,
                    };
                    let paint_premul = PremulRgba::from_straight_linear(
                        paint_straight[0],
                        paint_straight[1],
                        paint_straight[2],
                        paint_straight[3],
                    );

                    // Step 3: `gimp_brush_core_replace_canvas` (`gimp:replace` in UNION mode == premul lerp!)
                    let prev_alpha = under_premul.0[3];
                    let out = under_premul.lerp(paint_premul, (mask_w * tf).clamp(0.0, 1.0));
                    if prev_alpha > 0.95 && out.0[3] < 0.5 {
                        telemetry.tear_pixels += 1;
                    }
                    surf.set(px, py, out);
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// GIMP-parity 2D Laplace Red-Black Gauss-Seidel SOR Healing (`app/paint/gimpheal.c` lines 190–568):
/// - Operates in **perceptual `R'G'B'A float`** (`/* heal should work in perceptual space */`) across all 4 channels
/// - Uses GIMP's exact adaptive SOR factor `w = 0.25 * (2.0 - 1.0 / (0.1575 * sqrt(nmask) + 0.8))`
/// - Uses zero-flux Neumann conditions on patch/canvas edges (`Adiag = 4 - edge_count`) and Dirichlet outside `mask`
/// - Converges at `err < (0.1 / 255.0)^2 * w^2` up to `MAX_ITER = 500`.
pub fn paint_heal_spot(
    surf: &mut TileSurface,
    target: (f32, f32),
    source: (f32, f32),
    radius: f32,
    telemetry: &mut PaintTelemetry,
) {
    let r = radius.clamp(2.0, 128.0);
    let ir = r.ceil() as i32 + 2;
    let tx_min = (target.0.round() as i32 - ir).max(0);
    let ty_min = (target.1.round() as i32 - ir).max(0);
    let tx_max = (target.0.round() as i32 + ir).min(surf.width as i32 - 1);
    let ty_max = (target.1.round() as i32 + ir).min(surf.height as i32 - 1);
    if tx_max <= tx_min || ty_max <= ty_min {
        return;
    }

    let width = (tx_max - tx_min + 1) as usize;
    let height = (ty_max - ty_min + 1) as usize;
    let shift_x = (source.0 - target.0).round() as i32;
    let shift_y = (source.1 - target.1).round() as i32;

    let mut mask = vec![0_u8; width * height];
    let mut soft_mask = vec![0.0_f32; width * height];
    let mut src_patch = vec![[0.0_f32; 4]; width * height];
    // `diff` includes 1 extra zero sentinel slot at index `width * height` matching `gimpheal.c` line 375!
    let zero_slot = width * height;
    let mut diff = vec![[0.0_f32; 4]; width * height + 1];

    for j in 0..height {
        let py = ty_min + j as i32;
        let dy = py as f32 + 0.5 - target.1;
        for i in 0..width {
            let px = tx_min + i as i32;
            let dx = px as f32 + 0.5 - target.0;
            let idx = j * width + i;

            let dest_p = surf.get(px, py).to_perceptual_srgba();
            let src_p = surf
                .get_clamped(px + shift_x, py + shift_y)
                .to_perceptual_srgba();
            src_patch[idx] = src_p;
            diff[idx] = [
                dest_p[0] - src_p[0],
                dest_p[1] - src_p[1],
                dest_p[2] - src_p[2],
                dest_p[3] - src_p[3],
            ];

            // `gimp_brush_core_get_brush_mask(..., GIMP_BRUSH_HARD)` -> `Y u8` mask
            let m = brush_mask(dx, dy, r, 1.0, 1.0, 1.0, 0.0);
            soft_mask[idx] = m;
            mask[idx] = (m * 255.0 + 0.5) as u8;
        }
    }

    // Build Red-Black checkerboard stencil (`gimp_heal_laplace_loop`, lines 383–404)
    let mut a_diag: Vec<f32> = Vec::with_capacity(width * height);
    let mut a_idx: Vec<[usize; 5]> = Vec::with_capacity(width * height);
    for parity in 0..2 {
        for j in 0..height {
            let mut i = (j & 1) ^ parity;
            while i < width {
                let idx = j * width + i;
                if mask[idx] != 0 {
                    let diag = 4
                        - usize::from(j == 0)
                        - usize::from(i == 0)
                        - usize::from(j + 1 == height)
                        - usize::from(i + 1 == width);
                    let n_right = if i + 1 < width { idx + 1 } else { zero_slot };
                    let n_down = if j + 1 < height { idx + width } else { zero_slot };
                    let n_left = if i > 0 { idx - 1 } else { zero_slot };
                    let n_up = if j > 0 { idx - width } else { zero_slot };
                    a_diag.push(diag as f32);
                    a_idx.push([idx, n_right, n_down, n_left, n_up]);
                }
                i += 2;
            }
        }
    }

    let nmask = a_diag.len();
    if nmask == 0 {
        return;
    }

    // Empirically optimal over-relaxation factor from `gimpheal.c` lines 410–413
    let w = (2.0 - 1.0 / (0.1575 * (nmask as f32).sqrt() + 0.8)) * 0.25;
    for d in &mut a_diag {
        *d *= w;
    }
    let eps_sq = (0.1_f32 / 255.0) * (0.1_f32 / 255.0) * w * w;

    for _iter in 0..500 {
        let mut err = 0.0_f32;
        for (m_i, &[j0, j1, j2, j3, j4]) in a_idx.iter().enumerate() {
            let a = a_diag[m_i];
            for k in 0..4 {
                let sum_nb = diff[j1][k] + diff[j2][k] + diff[j3][k] + diff[j4][k];
                let d_step = a * diff[j0][k] - w * sum_nb;
                diff[j0][k] -= d_step;
                err += d_step * d_step;
            }
        }
        if err < eps_sq {
            break;
        }
    }

    let mut seam_sq = 0.0_f32;
    let mut seam_n = 0_usize;
    for j in 0..height {
        let py = ty_min + j as i32;
        let dy = py as f32 + 0.5 - target.1;
        for i in 0..width {
            let px = tx_min + i as i32;
            let dx = px as f32 + 0.5 - target.0;
            let idx = j * width + i;
            let m = soft_mask[idx];
            if m <= 1e-4 {
                continue;
            }
            let orig = surf.get(px, py);
            let healed = PremulRgba::from_perceptual_srgba(
                (src_patch[idx][0] + diff[idx][0]).clamp(0.0, 1.0),
                (src_patch[idx][1] + diff[idx][1]).clamp(0.0, 1.0),
                (src_patch[idx][2] + diff[idx][2]).clamp(0.0, 1.0),
                (src_patch[idx][3] + diff[idx][3]).clamp(0.0, 1.0),
            );
            let out = orig.lerp(healed, m);
            let d = dx.hypot(dy);
            if (r - d).abs() <= 1.5 {
                let jump = (out.relative_luminance() - orig.relative_luminance()).abs();
                seam_sq += jump * jump;
                seam_n += 1;
            }
            surf.set(px, py, out);
        }
    }
    if seam_n > 0 {
        let rms = (seam_sq / seam_n as f32).sqrt();
        telemetry.max_seam_rms = telemetry.max_seam_rms.max(rms);
    }
    telemetry.dabs_applied += 1;
}

/// Heal along a line segment (`heal_line`) by stepping overlapping Laplace patches.
pub fn paint_heal_line(
    surf: &mut TileSurface,
    from: (f32, f32),
    to: (f32, f32),
    offset: (f32, f32),
    radius: f32,
    telemetry: &mut PaintTelemetry,
) {
    telemetry.spine_preview.push(vec![from, to]);
    let samples = resample_arc_length(&[from, to], (radius * 0.50).max(2.0));
    for (x, y, _) in samples {
        paint_heal_spot(surf, (x, y), (x + offset.0, y + offset.1), radius, telemetry);
    }
}

#[inline]
fn odd_powf(x: f32, y: f32) -> f32 {
    if x >= 0.0 {
        x.powf(y)
    } else {
        -((-x).powf(y))
    }
}

/// GIMP-parity Dodge / Burn (`app/paint/gimpdodgeburn.c` + `gimp_gegl_dodgeburn` in `gimp-gegl-loops.cc`):
/// - Operates in **perceptual `R'G'B'A float`**
/// - Uses `GIMP_PAINT_CONSTANT` stroke-level accumulated mask over `orig_image` so overlapping dabs never over-expose
/// - Exact transfer formulas for `Highlights`, `Midtones` (`odd_powf`), and `Shadows`.
pub fn paint_dodge_burn(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    range: &str,
    exposure: f32,
    is_dodge: bool,
    telemetry: &mut PaintTelemetry,
) {
    let step = (2.0 * radius * 0.10).max(1.0);
    let signed_exp = if is_dodge {
        exposure.clamp(0.0, 1.0)
    } else {
        -exposure.clamp(0.0, 1.0)
    };
    let ir = radius.ceil() as i32 + 1;
    let w_img = surf.width as usize;
    let h_img = surf.height as usize;
    let orig_surf = surf.clone();
    let mut stroke_mask = vec![0.0_f32; w_img * h_img];
    let range_low = range.trim().to_ascii_lowercase();

    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            for dy in -ir..=ir {
                let py = sy.round() as i32 + dy;
                if py < 0 || py >= h_img as i32 {
                    continue;
                }
                for dx in -ir..=ir {
                    let px = sx.round() as i32 + dx;
                    if px < 0 || px >= w_img as i32 {
                        continue;
                    }
                    let dab_w = brush_mask(dx as f32, dy as f32, radius, 0.25, 1.0, 1.0, 0.0);
                    if dab_w <= 1e-4 {
                        continue;
                    }
                    let idx = (py as usize) * w_img + (px as usize);
                    // `GIMP_PAINT_CONSTANT` accumulates dab mask in `canvas_buf` up to 1.0
                    let m = (stroke_mask[idx] + dab_w).min(1.0);
                    stroke_mask[idx] = m;

                    let orig = orig_surf.get(px, py);
                    if orig.0[3] <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, a] = orig.to_perceptual_srgba();
                    let map_ch = |s: f32| -> f32 {
                        match range_low.as_str() {
                            "highlights" => s * (1.0 + signed_exp * (1.0 / 3.0)),
                            "shadows" => {
                                let factor = signed_exp.abs() * (1.0 / 3.0);
                                if signed_exp >= 0.0 {
                                    factor + s - factor * s
                                } else if s < factor {
                                    0.0
                                } else {
                                    (s - factor) / (1.0 - factor).max(1e-6)
                                }
                            }
                            _ => {
                                // midtones
                                let factor = if signed_exp < 0.0 {
                                    1.0 - signed_exp * (1.0 / 3.0)
                                } else {
                                    1.0 / (1.0 + signed_exp)
                                };
                                odd_powf(s, factor)
                            }
                        }
                    };
                    let dodged = PremulRgba::from_perceptual_srgba(
                        map_ch(r).clamp(0.0, 1.0),
                        map_ch(g).clamp(0.0, 1.0),
                        map_ch(b).clamp(0.0, 1.0),
                        a,
                    );
                    surf.set(px, py, orig.lerp(dodged, m));
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// GIMP-parity Convolve (`Blur` / `Sharpen` brush, `app/paint/gimpconvolve.c` lines 43–46 & 242–274)
/// and Eraser (`app/paint/gimperaser.c`):
/// - Uses GIMP's exact 3x3 matrix (`MIN_BLUR=64..MAX_BLUR=0.25`, `MIN_SHARPEN=-512..MAX_SHARPEN=-64`),
///   alpha-weighted RGB convolution, and `GIMP_PAINT_INCREMENTAL` per-dab canvas updates.
pub fn paint_convolve_or_erase(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    hardness: f32,
    amount: f32,
    mode: &str,
    telemetry: &mut PaintTelemetry,
) {
    let step = (2.0 * radius * 0.10).max(1.0);
    let ir = radius.ceil() as i32 + 1;
    let is_erase = mode == "erase";
    let is_sharpen = mode == "sharpen";
    let percent = amount.clamp(0.0, 1.0);
    let center_weight = if is_sharpen {
        -512.0 + percent * (-64.0 - (-512.0))
    } else {
        64.0 + percent * (0.25 - 64.0)
    };

    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            let x0 = (sx.round() as i32 - ir).max(0);
            let x1 = (sx.round() as i32 + ir).min(surf.width as i32 - 1);
            let y0 = (sy.round() as i32 - ir).max(0);
            let y1 = (sy.round() as i32 + ir).min(surf.height as i32 - 1);
            if x0 > x1 || y0 > y1 {
                continue;
            }

            if is_erase {
                for py in y0..=y1 {
                    let dy = (py - sy.round() as i32) as f32;
                    for px in x0..=x1 {
                        let dx = (px - sx.round() as i32) as f32;
                        let w = brush_mask(dx, dy, radius, hardness, 1.0, 1.0, 0.0);
                        if w > 1e-4 {
                            let cur = surf.get(px, py);
                            if cur.0[3] > 1e-6 {
                                surf.set(px, py, cur.scale_alpha((1.0 - w * percent).clamp(0.0, 1.0)));
                            }
                        }
                    }
                }
            } else {
                // Copy current dab ROI (`GIMP_PAINT_INCREMENTAL`), convolve with GIMP's 3x3 matrix, then replace!
                let bw = (x1 - x0 + 3) as usize;
                let bh = (y1 - y0 + 3) as usize;
                let mut roi = vec![[0.0_f32; 4]; bw * bh];
                for ry in 0..bh {
                    for rx in 0..bw {
                        roi[ry * bw + rx] = surf
                            .get_clamped(x0 - 1 + rx as i32, y0 - 1 + ry as i32)
                            .to_straight_linear();
                    }
                }

                let divisor_a = 8.0 + center_weight;
                for py in y0..=y1 {
                    let dy = (py - sy.round() as i32) as f32;
                    let ry = (py - y0 + 1) as usize;
                    for px in x0..=x1 {
                        let dx = (px - sx.round() as i32) as f32;
                        let w = brush_mask(dx, dy, radius, hardness, 1.0, 1.0, 0.0);
                        if w <= 1e-4 {
                            continue;
                        }
                        let rx = (px - x0 + 1) as usize;
                        let mut sum_rgb = [0.0_f32; 3];
                        let mut sum_a = 0.0_f32;
                        let mut rgb_div = 0.0_f32;
                        for ky in 0..3 {
                            for kx in 0..3 {
                                let k_w = if kx == 1 && ky == 1 { center_weight } else { 1.0 };
                                let p = roi[(ry + ky - 1) * bw + (rx + kx - 1)];
                                let aw = k_w * p[3];
                                sum_rgb[0] += aw * p[0];
                                sum_rgb[1] += aw * p[1];
                                sum_rgb[2] += aw * p[2];
                                rgb_div += aw;
                                sum_a += k_w * p[3];
                            }
                        }
                        let out_a = (sum_a / divisor_a).clamp(0.0, 1.0);
                        let conv_px = if rgb_div.abs() > 1e-6 && out_a > 1e-6 {
                            PremulRgba::from_straight_linear(
                                (sum_rgb[0] / rgb_div).clamp(0.0, 1.0),
                                (sum_rgb[1] / rgb_div).clamp(0.0, 1.0),
                                (sum_rgb[2] / rgb_div).clamp(0.0, 1.0),
                                out_a,
                            )
                        } else {
                            PremulRgba::TRANSPARENT
                        };
                        let cur = surf.get(px, py);
                        surf.set(px, py, cur.lerp(conv_px, w));
                    }
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// Offset texture Clone Stamp (`clone`) along path.
pub fn paint_clone(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    offset: (f32, f32),
    brush: BrushSpec,
    telemetry: &mut PaintTelemetry,
) {
    let snap = surf.clone();
    let step = (2.0 * brush.radius * brush.spacing.max(0.01)).max(1.0);
    let ir = brush.radius.ceil() as i32 + 1;
    let ang = brush.angle_deg.to_radians();
    let (cos_a, sin_a) = (ang.cos(), ang.sin());
    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            for dy in -ir..=ir {
                let py = sy.round() as i32 + dy;
                for dx in -ir..=ir {
                    let px = sx.round() as i32 + dx;
                    let w = brush_mask(dx as f32, dy as f32, brush.radius, brush.hardness, brush.aspect, cos_a, sin_a);
                    if w > 1e-4 {
                        let sampled = snap.sample_bilinear(px as f32 + offset.0, py as f32 + offset.1);
                        let cur = surf.get(px, py);
                        surf.set(px, py, cur.lerp(sampled, w));
                    }
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// Custom image / SVG / GIMP `.gbr` texture brush stamp specification (`brush_tex`).
#[derive(Debug, Clone)]
pub struct TextureBrushSpec {
    pub tip: std::sync::Arc<TileSurface>,
    pub radius: f32,
    pub spacing: f32,
    pub angle_deg: f32,
    pub follow_tangent: bool,
    pub alpha_mask: bool,
    pub jitter: f32,
    pub seed: u64,
}

/// Paint custom texture/stamp brush dabs along `chains` with optional tangent-angle tracking & alpha-tip tinting.
#[allow(clippy::too_many_arguments)]
pub fn paint_texture_stroke(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    tex: &TextureBrushSpec,
    tint_color: PremulRgba,
    mode: BlendMode,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let mut rng = Rng64::new(tex.seed);
    let step = (tex.radius * 2.0 * tex.spacing.max(0.04)).max(1.0);
    let tip_w = tex.tip.width.max(1) as f32;
    let tip_h = tex.tip.height.max(1) as f32;
    let max_dim = tip_w.max(tip_h);
    let tip_cx = tip_w * 0.5;
    let tip_cy = tip_h * 0.5;

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        for (idx, &(sx, sy, u)) in samples.iter().enumerate() {
            let tf = taper_factor(u, taper);
            let target_diam = (tex.radius * 2.0 * tf * (1.0 + tex.jitter * 0.2 * rng.signed())).max(2.0);
            let scale = target_diam / max_dim;

            let tangent_rad = if tex.follow_tangent && samples.len() >= 2 {
                let p_prev = if idx > 0 { samples[idx - 1] } else { samples[0] };
                let p_next = if idx + 1 < samples.len() { samples[idx + 1] } else { samples[idx] };
                (p_next.1 - p_prev.1).atan2(p_next.0 - p_prev.0)
            } else {
                0.0
            };
            let rot = tangent_rad + tex.angle_deg.to_radians() + tex.jitter * 0.6 * rng.signed();
            let cos_r = rot.cos();
            let sin_r = rot.sin();

            let cx = sx + tex.jitter * tex.radius * rng.signed();
            let cy = sy + tex.jitter * tex.radius * rng.signed();
            let bound_r = (target_diam * 0.72).ceil() as i32 + 1;
            let x0 = (cx.floor() as i32 - bound_r).max(0);
            let x1 = (cx.ceil() as i32 + bound_r).min(surf.width as i32 - 1);
            let y0 = (cy.floor() as i32 - bound_r).max(0);
            let y1 = (cy.ceil() as i32 + bound_r).min(surf.height as i32 - 1);

            let inv_scale = 1.0 / scale.max(1e-4);
            for py in y0..=y1 {
                let dy = py as f32 + 0.5 - cy;
                for px in x0..=x1 {
                    let dx = px as f32 + 0.5 - cx;
                    let tx = (dx * cos_r + dy * sin_r) * inv_scale + tip_cx;
                    let ty = (-dx * sin_r + dy * cos_r) * inv_scale + tip_cy;
                    if tx < 0.0 || ty < 0.0 || tx > tip_w || ty > tip_h {
                        continue;
                    }
                    let sampled = tex.tip.sample_bilinear(tx, ty);
                    if sampled.0[3] <= 1e-4 {
                        continue;
                    }
                    let dab_px = if tex.alpha_mask {
                        tint_color.scale_alpha(sampled.0[3] * tf)
                    } else {
                        sampled.scale_alpha(tf)
                    };
                    surf.blend_pixel(px, py, dab_px, mode);
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}
