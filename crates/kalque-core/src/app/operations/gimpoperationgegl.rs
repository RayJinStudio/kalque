//! Port of GEGL procedural noise (`gegl:noise-perlin`, `gegl:simplex-noise`, `gegl:cell-noise` Worley, Turbulence)
//! and edge-preserving order-statistic rank filter (`gegl:median-blur`).

use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::PremulRgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProceduralNoiseKind {
    Perlin,
    Simplex,
    Worley,
    Turbulence,
    Rgb,
}

impl ProceduralNoiseKind {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "perlin" | "fbm" | "clouds" => Ok(Self::Perlin),
            "simplex" => Ok(Self::Simplex),
            "worley" | "cell" | "voronoi" | "cellular" => Ok(Self::Worley),
            "turbulence" | "marble" | "ridged" => Ok(Self::Turbulence),
            "rgb" | "white" | "uniform" => Ok(Self::Rgb),
            _ => Err(format!(
                "Unknown procedural noise kind '{s}', expected perlin|simplex|worley|turbulence|rgb"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MedianNeighborhood {
    Circle,
    Square,
    Diamond,
}

impl MedianNeighborhood {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "circle" | "round" | "disk" => Ok(Self::Circle),
            "square" | "box" => Ok(Self::Square),
            "diamond" | "cross" => Ok(Self::Diamond),
            _ => Err(format!(
                "Unknown median neighborhood '{s}', expected circle|square|diamond"
            )),
        }
    }
}

/// Generate a standalone procedural noise `TileSurface` (`noise_layer(...)` in `Kalque-Pipe`),
/// interpolating between `low_color` (`0.0`) and `high_color` (`1.0`) with optional periodic seamless `tileable` wrapping!
#[allow(clippy::too_many_arguments)]
pub fn render_procedural_noise_surface(
    w: u32,
    h: u32,
    kind: ProceduralNoiseKind,
    scale: f32,
    octaves: u32,
    persistence: f32,
    lacunarity: f32,
    seed: u64,
    low_color: PremulRgba,
    high_color: PremulRgba,
    tileable: bool,
) -> TileSurface {
    let mut out = TileSurface::new(w.max(1), h.max(1));
    let sc = scale.max(1.0);
    let oct = octaves.clamp(1, 8);
    let pers = persistence.clamp(0.05, 0.95);
    let lac = lacunarity.clamp(1.1, 4.0);
    let base_px = (w.max(1) as f32 / sc).round().max(1.0) as i32;
    let base_py = (h.max(1) as f32 / sc).round().max(1.0) as i32;

    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let (u, v) = if tileable {
                (
                    (x as f32 + 0.5) / w.max(1) as f32 * base_px as f32,
                    (y as f32 + 0.5) / h.max(1) as f32 * base_py as f32,
                )
            } else {
                ((x as f32 + 0.5) / sc, (y as f32 + 0.5) / sc)
            };
            let px_color = if matches!(kind, ProceduralNoiseKind::Rgb) {
                let nr = hash2_01(x, y, seed);
                let ng = hash2_01(x, y, seed.wrapping_add(0x9E37_79B9));
                let nb = hash2_01(x, y, seed.wrapping_add(0x517C_C1B7));
                let [lr, lg, lb, la] = low_color.to_perceptual_srgba();
                let [hr, hg, hb, ha] = high_color.to_perceptual_srgba();
                PremulRgba::from_perceptual_srgba(
                    lr + (hr - lr) * nr,
                    lg + (hg - lg) * ng,
                    lb + (hb - lb) * nb,
                    la + (ha - la) * 0.5,
                )
            } else {
                let period = if tileable { Some((base_px, base_py)) } else { None };
                let n = eval_fbm_2d(u, v, kind, oct, pers, lac, seed, period);
                low_color.lerp(high_color, n)
            };
            if px_color.0[3] > 1e-6 {
                out.set(x, y, px_color);
            }
        }
    }
    out
}

/// Apply procedural multi-octave Perlin / Simplex / Worley / RGB noise onto an existing `TileSurface` (`layer | noise(...)`).
#[allow(clippy::too_many_arguments)]
pub fn apply_procedural_noise(
    src: &TileSurface,
    amount: f32,
    kind: ProceduralNoiseKind,
    scale: f32,
    octaves: u32,
    seed: u64,
    mono: bool,
    tileable: bool,
) -> TileSurface {
    let amt = amount.clamp(0.0, 1.0);
    if amt <= 1e-5 || src.width == 0 || src.height == 0 {
        return src.clone();
    }
    let sc = scale.max(1.0);
    let oct = octaves.clamp(1, 8);
    let base_px = (src.width as f32 / sc).round().max(1.0) as i32;
    let base_py = (src.height as f32 / sc).round().max(1.0) as i32;
    let period = if tileable { Some((base_px, base_py)) } else { None };

    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            let [rp, gp, bp, a] = px.to_perceptual_srgba();
            let (u, v) = if tileable {
                (
                    (x as f32 + 0.5) / src.width as f32 * base_px as f32,
                    (y as f32 + 0.5) / src.height as f32 * base_py as f32,
                )
            } else {
                ((x as f32 + 0.5) / sc, (y as f32 + 0.5) / sc)
            };

            let (dr, dg, db) = if !mono || matches!(kind, ProceduralNoiseKind::Rgb) {
                if matches!(kind, ProceduralNoiseKind::Rgb) {
                    (
                        (hash2_01(x, y, seed) * 2.0 - 1.0) * amt,
                        (hash2_01(x, y, seed.wrapping_add(1013)) * 2.0 - 1.0) * amt,
                        (hash2_01(x, y, seed.wrapping_add(2027)) * 2.0 - 1.0) * amt,
                    )
                } else {
                    let nr = eval_fbm_2d(u, v, kind, oct, 0.5, 2.0, seed, period) * 2.0 - 1.0;
                    let ng = eval_fbm_2d(u, v, kind, oct, 0.5, 2.0, seed.wrapping_add(131), period) * 2.0 - 1.0;
                    let nb = eval_fbm_2d(u, v, kind, oct, 0.5, 2.0, seed.wrapping_add(263), period) * 2.0 - 1.0;
                    (nr * amt, ng * amt, nb * amt)
                }
            } else {
                let n = (eval_fbm_2d(u, v, kind, oct, 0.5, 2.0, seed, period) * 2.0 - 1.0) * amt;
                (n, n, n)
            };

            out.set(
                x,
                y,
                PremulRgba::from_perceptual_srgba(
                    (rp + dr).clamp(0.0, 1.0),
                    (gp + dg).clamp(0.0, 1.0),
                    (bp + db).clamp(0.0, 1.0),
                    a,
                ),
            );
        }
    }
    out
}

/// Edge-preserving order-statistic rank filter (`gegl:median-blur`):
/// `percentile = 0.5` computes exact spatial median via $O(K)$ `select_nth_unstable_by`;
/// `0.0` = morphological minimum, `1.0` = maximum.
pub fn apply_median_blur(
    src: &TileSurface,
    radius: u32,
    percentile: f32,
    neighborhood: MedianNeighborhood,
) -> TileSurface {
    let r = radius.clamp(0, 16) as i32;
    if r == 0 || src.width == 0 || src.height == 0 {
        return src.clone();
    }
    let pct = percentile.clamp(0.0, 1.0);
    let w = src.width as usize;
    let h = src.height as usize;

    // Pre-decode perceptual sRGBA array once to avoid repeated `powf` inside the 2D stencil loop!
    let mut srgba = vec![[0.0_f32; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            srgba[y * w + x] = src.get(x as i32, y as i32).to_perceptual_srgba();
        }
    }

    let mut offsets: Vec<(i32, i32)> = Vec::new();
    let r2 = r * r;
    for dy in -r..=r {
        for dx in -r..=r {
            let keep = match neighborhood {
                MedianNeighborhood::Square => true,
                MedianNeighborhood::Circle => dx * dx + dy * dy <= r2,
                MedianNeighborhood::Diamond => dx.abs() + dy.abs() <= r,
            };
            if keep {
                offsets.push((dx, dy));
            }
        }
    }

    let k_len = offsets.len();
    let mut ch_r = Vec::with_capacity(k_len);
    let mut ch_g = Vec::with_capacity(k_len);
    let mut ch_b = Vec::with_capacity(k_len);
    let mut ch_a = Vec::with_capacity(k_len);

    let mut out = TileSurface::new(src.width, src.height);
    let wi = w as i32;
    let hi = h as i32;

    for y in 0..hi {
        for x in 0..wi {
            ch_r.clear();
            ch_g.clear();
            ch_b.clear();
            ch_a.clear();

            for &(dx, dy) in &offsets {
                let sx = (x + dx).clamp(0, wi - 1) as usize;
                let sy = (y + dy).clamp(0, hi - 1) as usize;
                let p = srgba[sy * w + sx];
                ch_a.push(p[3]);
                if p[3] > 1e-5 {
                    ch_r.push(p[0]);
                    ch_g.push(p[1]);
                    ch_b.push(p[2]);
                }
            }

            let out_a = select_percentile(&mut ch_a, pct);
            if out_a <= 1e-5 || ch_r.is_empty() {
                continue;
            }
            let out_r = select_percentile(&mut ch_r, pct);
            let out_g = select_percentile(&mut ch_g, pct);
            let out_b = select_percentile(&mut ch_b, pct);
            out.set(x, y, PremulRgba::from_perceptual_srgba(out_r, out_g, out_b, out_a));
        }
    }
    out
}

#[inline]
fn select_percentile(vals: &mut [f32], pct: f32) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    let idx = ((vals.len() - 1) as f32 * pct).round() as usize;
    let (_, &mut val, _) = vals.select_nth_unstable_by(idx, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    val
}

#[allow(clippy::too_many_arguments)]
fn eval_fbm_2d(
    mut u: f32,
    mut v: f32,
    kind: ProceduralNoiseKind,
    octaves: u32,
    persistence: f32,
    lacunarity: f32,
    seed: u64,
    mut period: Option<(i32, i32)>,
) -> f32 {
    let mut amp = 1.0_f32;
    let mut sum = 0.0_f32;
    let mut norm = 0.0_f32;

    for oct in 0..octaves {
        let oct_seed = seed.wrapping_add((oct as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let sample = match kind {
            ProceduralNoiseKind::Perlin => perlin2_signed(u, v, oct_seed, period) * 0.5 + 0.5,
            ProceduralNoiseKind::Turbulence => perlin2_signed(u, v, oct_seed, period).abs(),
            ProceduralNoiseKind::Simplex => simplex2_signed(u, v, oct_seed) * 0.5 + 0.5,
            ProceduralNoiseKind::Worley => worley2_01(u, v, oct_seed, period),
            ProceduralNoiseKind::Rgb => 0.5,
        };
        sum += sample * amp;
        norm += amp;
        amp *= persistence;
        u *= lacunarity;
        v *= lacunarity;
        if let Some((px, py)) = period {
            period = Some((
                ((px as f32 * lacunarity).round() as i32).max(1),
                ((py as f32 * lacunarity).round() as i32).max(1),
            ));
        }
    }

    (sum / norm.max(1e-5)).clamp(0.0, 1.0)
}

#[inline]
fn hash_grid(mut ix: i32, mut iy: i32, seed: u64, period: Option<(i32, i32)>) -> u64 {
    if let Some((px, py)) = period {
        ix = ix.rem_euclid(px.max(1));
        iy = iy.rem_euclid(py.max(1));
    }
    let mut h = seed
        ^ ((ix as i64 as u64).wrapping_mul(0x517C_C1B7_2722_0A95))
        ^ ((iy as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

#[inline]
fn hash2_01(ix: i32, iy: i32, seed: u64) -> f32 {
    let h = hash_grid(ix, iy, seed, None);
    ((h >> 40) as u32 as f32) / ((1_u32 << 24) as f32)
}

#[inline]
fn quintic(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn grad2(ix: i32, iy: i32, dx: f32, dy: f32, seed: u64, period: Option<(i32, i32)>) -> f32 {
    const GRADS: [(f32, f32); 8] = [
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (0.707_106_77, 0.707_106_77),
        (-0.707_106_77, 0.707_106_77),
        (0.707_106_77, -0.707_106_77),
        (-0.707_106_77, -0.707_106_77),
    ];
    let g = GRADS[(hash_grid(ix, iy, seed, period) & 7) as usize];
    g.0 * dx + g.1 * dy
}

fn perlin2_signed(x: f32, y: f32, seed: u64, period: Option<(i32, i32)>) -> f32 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let u = quintic(fx);
    let v = quintic(fy);

    let n00 = grad2(x0, y0, fx, fy, seed, period);
    let n10 = grad2(x0 + 1, y0, fx - 1.0, fy, seed, period);
    let n01 = grad2(x0, y0 + 1, fx, fy - 1.0, seed, period);
    let n11 = grad2(x0 + 1, y0 + 1, fx - 1.0, fy - 1.0, seed, period);

    let nx0 = n00 + u * (n10 - n00);
    let nx1 = n01 + u * (n11 - n01);
    ((nx0 + v * (nx1 - nx0)) * 1.4142).clamp(-1.0, 1.0)
}

fn simplex2_signed(x: f32, y: f32, seed: u64) -> f32 {
    const F2: f32 = 0.366_025_42; // 0.5 * (sqrt(3) - 1)
    const G2: f32 = 0.211_324_87; // (3 - sqrt(3)) / 6

    let s = (x + y) * F2;
    let i = (x + s).floor() as i32;
    let j = (y + s).floor() as i32;
    let t = (i + j) as f32 * G2;
    let x0 = x - (i as f32 - t);
    let y0 = y - (j as f32 - t);

    let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
    let x1 = x0 - i1 as f32 + G2;
    let y1 = y0 - j1 as f32 + G2;
    let x2 = x0 - 1.0 + 2.0 * G2;
    let y2 = y0 - 1.0 + 2.0 * G2;

    let contrib = |gi: i32, gj: i32, dx: f32, dy: f32| -> f32 {
        let att = 0.5 - dx * dx - dy * dy;
        if att <= 0.0 {
            0.0
        } else {
            let a2 = att * att;
            a2 * a2 * grad2(gi, gj, dx, dy, seed, None)
        }
    };

    let val = 70.0 * (contrib(i, j, x0, y0) + contrib(i + i1, j + j1, x1, y1) + contrib(i + 1, j + 1, x2, y2));
    val.clamp(-1.0, 1.0)
}

/// 2D Worley (Voronoi cellular) distance `F1` normalized to `[0, 1]`.
fn worley2_01(x: f32, y: f32, seed: u64, period: Option<(i32, i32)>) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let mut min_d2 = f32::MAX;

    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let h = hash_grid(cx, cy, seed, period);
            let jx = ((h & 0xFFFF) as f32) / 65535.0;
            let jy = (((h >> 16) & 0xFFFF) as f32) / 65535.0;
            let px = cx as f32 + jx;
            let py = cy as f32 + jy;
            let d2 = (x - px) * (x - px) + (y - py) * (y - py);
            if d2 < min_d2 {
                min_d2 = d2;
            }
        }
    }
    min_d2.sqrt().clamp(0.0, 1.0)
}
