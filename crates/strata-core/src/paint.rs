//! Clean-room headless Brush, Wet/Dry Smudge, Red-Black SOR Laplace Heal, Dodge/Burn, Convolve & Contour Engine.

use crate::color::{BlendMode, PremulRgba};
use crate::tile::TileSurface;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BrushSpec {
    pub radius: f32,
    pub hardness: f32,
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
            spacing: 0.12,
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

/// Evaluate brush dab falloff weight in `[0, 1]` at offset `(dx, dy)` from dab center.
#[inline]
fn brush_mask(dx: f32, dy: f32, r: f32, hardness: f32, aspect: f32, cos_a: f32, sin_a: f32) -> f32 {
    if r <= 0.25 {
        return 0.0;
    }
    let rx = (dx * cos_a + dy * sin_a) / r;
    let ry = ((-dx * sin_a + dy * cos_a) * aspect.max(0.1)) / r;
    let d = (rx * rx + ry * ry).sqrt();
    if d >= 1.0 {
        return 0.0;
    }
    let h = hardness.clamp(0.0, 0.999);
    if d <= h {
        1.0
    } else {
        let t = (d - h) / (1.0 - h);
        // Smooth cubic Hermite falloff matching studio soft airbrush profile
        1.0 - t * t * (3.0 - 2.0 * t)
    }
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
    if pts.len() < 2 {
        return pts.to_vec();
    }
    if pts.len() == 2 {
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
            // Outward normal points opposite to alpha gradient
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

    // Split into contiguous chains whenever jump > 12 px and subsample cleanly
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

/// Paint brush stroke along one or more curves with pressure taper, jitter, symmetry, and blend mode.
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
    let step = (brush.radius * brush.spacing).max(0.75);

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

/// Clean-room Wet/Dry Smudge Accumulator:
/// `Accum_t = rate * Accum_{t-1} + (1 - rate) * I_under`
/// `Paint_t = (1 - flow) * Accum_t + flow * C_brush`
#[allow(clippy::too_many_arguments)]
pub fn paint_smudge(
    surf: &mut TileSurface,
    merged_ref: Option<&TileSurface>,
    chains: &[Vec<(f32, f32)>],
    brush: BrushSpec,
    rate: f32,
    flow: f32,
    brush_color: Option<PremulRgba>,
    taper: (f32, f32),
    sym: SymmetryMode,
    telemetry: &mut PaintTelemetry,
) {
    let rate_c = rate.clamp(0.01, 0.995);
    let flow_c = flow.clamp(0.0, 1.0);
    let all_chains = expand_symmetry(chains, surf.width, surf.height, sym);
    let ang = brush.angle_deg.to_radians();
    let (cos_a, sin_a) = (ang.cos(), ang.sin());
    let ir = brush.radius.ceil() as i32 + 1;
    let dim = (ir * 2 + 1) as usize;
    let step = (brush.radius * brush.spacing).max(0.75);

    for ch in &all_chains {
        telemetry.spine_preview.push(ch.clone());
        let samples = resample_arc_length(ch, step);
        if samples.is_empty() {
            continue;
        }
        // Initialize floating-point accumulator centered on initial painthit
        let mut accum = vec![PremulRgba::TRANSPARENT; dim * dim];
        let (sx0, sy0, _) = samples[0];
        let src_pick = merged_ref.unwrap_or(surf);
        for ay in 0..dim {
            let fy = sy0 + (ay as i32 - ir) as f32;
            for ax in 0..dim {
                let fx = sx0 + (ax as i32 - ir) as f32;
                accum[ay * dim + ax] = src_pick.sample_bilinear(fx, fy);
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
                    let under = surf.get(px, py);
                    let next_acc = under.lerp(accum[idx], rate_c);
                    accum[idx] = next_acc;

                    let mask_w = brush_mask(off_x, off_y, r, brush.hardness, brush.aspect, cos_a, sin_a);
                    if mask_w <= 1e-4 {
                        continue;
                    }
                    let paint = match (brush_color, flow_c > 1e-4) {
                        (Some(bc), true) => next_acc.lerp(bc, flow_c),
                        _ => next_acc,
                    };
                    let prev_alpha = under.0[3];
                    let out = under.lerp(paint, (mask_w * tf).clamp(0.0, 1.0));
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

/// Clean-room 2D Laplace Red-Black Gauss-Seidel SOR seamless spot healing (`\nabla^2 R = 0`).
pub fn paint_heal_spot(
    surf: &mut TileSurface,
    target: (f32, f32),
    source: (f32, f32),
    radius: f32,
    telemetry: &mut PaintTelemetry,
) {
    let r = radius.clamp(2.0, 128.0);
    let ir = r.ceil() as i32 + 2;
    let dim = (ir * 2 + 1) as usize;
    let tx0 = target.0.round() as i32 - ir;
    let ty0 = target.1.round() as i32 - ir;
    let sx0 = source.0.round() as i32 - ir;
    let sy0 = source.1.round() as i32 - ir;

    let mut inside = vec![false; dim * dim];
    let mut src_patch = vec![[0.0_f32; 4]; dim * dim];
    let mut diff = vec![[0.0_f32; 3]; dim * dim];

    for j in 0..dim {
        let dy = (j as i32 - ir) as f32;
        for i in 0..dim {
            let dx = (i as i32 - ir) as f32;
            let idx = j * dim + i;
            let d = dx.hypot(dy);
            let t_px = surf.get_clamped(tx0 + i as i32, ty0 + j as i32).to_straight_linear();
            let s_px = surf.get_clamped(sx0 + i as i32, sy0 + j as i32).to_straight_linear();
            src_patch[idx] = [s_px[0], s_px[1], s_px[2], t_px[3]];
            diff[idx] = [t_px[0] - s_px[0], t_px[1] - s_px[1], t_px[2] - s_px[2]];
            if d < r && j > 0 && j + 1 < dim && i > 0 && i + 1 < dim {
                inside[idx] = true;
            }
        }
    }

    // Solve Laplace equation \Delta diff = 0 via Red-Black Gauss-Seidel SOR (omega = 1.78)
    let omega = 1.78_f32;
    for _iter in 0..80 {
        let mut max_delta = 0.0_f32;
        for parity in 0..2 {
            for j in 1..(dim - 1) {
                for i in 1..(dim - 1) {
                    if (i + j) % 2 != parity {
                        continue;
                    }
                    let idx = j * dim + i;
                    if !inside[idx] {
                        continue;
                    }
                    for c in 0..3 {
                        let avg = 0.25
                            * (diff[idx - 1][c]
                                + diff[idx + 1][c]
                                + diff[idx - dim][c]
                                + diff[idx + dim][c]);
                        let next = diff[idx][c] + omega * (avg - diff[idx][c]);
                        max_delta = max_delta.max((next - diff[idx][c]).abs());
                        diff[idx][c] = next;
                    }
                }
            }
        }
        if max_delta < 1e-3 {
            break;
        }
    }

    let mut seam_sq = 0.0_f32;
    let mut seam_n = 0_usize;
    for j in 1..(dim - 1) {
        let dy = (j as i32 - ir) as f32;
        for i in 1..(dim - 1) {
            let dx = (i as i32 - ir) as f32;
            let idx = j * dim + i;
            if !inside[idx] {
                continue;
            }
            let d = dx.hypot(dy);
            let feather = ((r - d) / (r * 0.15).max(1.5)).clamp(0.0, 1.0);
            let px = tx0 + i as i32;
            let py = ty0 + j as i32;
            let orig = surf.get(px, py);
            let healed_rgb = [
                (src_patch[idx][0] + diff[idx][0]).clamp(0.0, 1.0),
                (src_patch[idx][1] + diff[idx][1]).clamp(0.0, 1.0),
                (src_patch[idx][2] + diff[idx][2]).clamp(0.0, 1.0),
            ];
            let healed = PremulRgba::from_straight_linear(
                healed_rgb[0],
                healed_rgb[1],
                healed_rgb[2],
                src_patch[idx][3],
            );
            let out = orig.lerp(healed, feather);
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
    let samples = resample_arc_length(&[from, to], (radius * 0.65).max(2.0));
    for (x, y, _) in samples {
        paint_heal_spot(surf, (x, y), (x + offset.0, y + offset.1), radius, telemetry);
    }
}

/// Local Dodge (`dodge = true`) or Burn (`dodge = false`) sculpting over shadows/midtones/highlights.
pub fn paint_dodge_burn(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    range: &str,
    exposure: f32,
    is_dodge: bool,
    telemetry: &mut PaintTelemetry,
) {
    let step = (radius * 0.18).max(1.0);
    let exp = exposure.clamp(0.02, 1.0);
    let ir = radius.ceil() as i32 + 1;
    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            for dy in -ir..=ir {
                let py = sy.round() as i32 + dy;
                for dx in -ir..=ir {
                    let px = sx.round() as i32 + dx;
                    let w = brush_mask(dx as f32, dy as f32, radius, 0.25, 1.0, 1.0, 0.0);
                    if w <= 1e-4 {
                        continue;
                    }
                    let cur = surf.get(px, py);
                    if cur.0[3] <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, a] = cur.to_straight_linear();
                    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let tonal_w = match range.to_ascii_lowercase().as_str() {
                        "shadows" => (1.0 - lum * 1.5).clamp(0.0, 1.0),
                        "highlights" => ((lum - 0.35) * 1.5).clamp(0.0, 1.0),
                        _ => 1.0 - (lum - 0.5).abs() * 1.6, // midtones
                    };
                    let strength = w * tonal_w * exp * 0.18;
                    let gain = if is_dodge { 1.0 + strength } else { (1.0 - strength).max(0.0) };
                    surf.set(
                        px,
                        py,
                        PremulRgba::from_straight_linear(
                            (r * gain).clamp(0.0, 1.0),
                            (g * gain).clamp(0.0, 1.0),
                            (b * gain).clamp(0.0, 1.0),
                            a,
                        ),
                    );
                }
            }
            telemetry.dabs_applied += 1;
        }
    }
}

/// Local Blur/Sharpen brush (`convolve`) or soft Eraser (`erase`).
pub fn paint_convolve_or_erase(
    surf: &mut TileSurface,
    chains: &[Vec<(f32, f32)>],
    radius: f32,
    hardness: f32,
    amount: f32,
    mode: &str,
    telemetry: &mut PaintTelemetry,
) {
    let step = (radius * 0.22).max(1.0);
    let ir = radius.ceil() as i32 + 1;
    let is_erase = mode == "erase";
    let is_sharpen = mode == "sharpen";
    let snap = if !is_erase { Some(surf.clone()) } else { None };

    for ch in chains {
        telemetry.spine_preview.push(ch.clone());
        for (sx, sy, _) in resample_arc_length(ch, step) {
            for dy in -ir..=ir {
                let py = sy.round() as i32 + dy;
                for dx in -ir..=ir {
                    let px = sx.round() as i32 + dx;
                    let w = brush_mask(dx as f32, dy as f32, radius, hardness, 1.0, 1.0, 0.0);
                    if w <= 1e-4 {
                        continue;
                    }
                    let cur = surf.get(px, py);
                    if cur.0[3] <= 1e-6 {
                        continue;
                    }
                    if is_erase {
                        surf.set(px, py, cur.scale_alpha(1.0 - w * amount.clamp(0.0, 1.0)));
                    } else if let Some(ref ref_surf) = snap {
                        // 3x3 neighborhood local average
                        let mut avg = [0.0_f32; 4];
                        for ky in -1..=1 {
                            for kx in -1..=1 {
                                let p = ref_surf.get_clamped(px + kx, py + ky).0;
                                for c in 0..4 {
                                    avg[c] += p[c] * (1.0 / 9.0);
                                }
                            }
                        }
                        let k = (w * amount.clamp(0.05, 1.0) * 0.45).clamp(0.0, 1.0);
                        let target = if is_sharpen {
                            PremulRgba([
                                (cur.0[0] + (cur.0[0] - avg[0]) * 1.5).clamp(0.0, cur.0[3]),
                                (cur.0[1] + (cur.0[1] - avg[1]) * 1.5).clamp(0.0, cur.0[3]),
                                (cur.0[2] + (cur.0[2] - avg[2]) * 1.5).clamp(0.0, cur.0[3]),
                                cur.0[3],
                            ])
                        } else {
                            PremulRgba(avg)
                        };
                        surf.set(px, py, cur.lerp(target, k));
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
    let step = (brush.radius * brush.spacing).max(1.0);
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
                    // Inverse rotate + scale into tip coordinates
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
