//! 1:1 port of GIMP `app/core/gimpimage-convert-indexed.c`:
//! CIE 1976 `L*a*b*` weighted perceptual Median-Cut / Box-Cut palette quantization,
//! built-in retro pixel-art palettes, and linear-RGB error-diffusion (`Floyd-Steinberg`, `Reduced-Bleed`, `Atkinson`)
//! + two-closest-color ordered `Bayer` positional dithering (`quantize_indexed`).

use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::gimp_color_space::linear_rgb_to_cielab;
use crate::app::operations::layer_modes::{PremulRgba, Srgb8};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexedDitherMode {
    None,
    FloydSteinberg,
    FloydSteinbergLowBleed,
    Atkinson,
    Bayer4,
    Bayer8,
}

impl IndexedDitherMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "nearest" => Ok(Self::None),
            "floyd_steinberg" | "fs" | "floyd-steinberg" => Ok(Self::FloydSteinberg),
            "fs_low_bleed" | "reduced_bleed" | "low_bleed" => Ok(Self::FloydSteinbergLowBleed),
            "atkinson" | "retro" => Ok(Self::Atkinson),
            "bayer" | "bayer4" | "positioned" | "ordered" => Ok(Self::Bayer4),
            "bayer8" | "ordered8" => Ok(Self::Bayer8),
            _ => Err(format!(
                "Unknown dither mode '{s}', expected none|floyd_steinberg|fs_low_bleed|atkinson|bayer4|bayer8"
            )),
        }
    }
}

/// Built-in classic pixel-art & GIMP indexed palette presets.
pub fn builtin_indexed_palette(name: &str) -> Option<Vec<PremulRgba>> {
    let hexes: &[&str] = match name.trim().to_ascii_lowercase().as_str() {
        "bw" | "mono" | "1bit" => &["#000000", "#ffffff"],
        "gameboy" | "gb" | "dmg" => &["#0f380f", "#306230", "#8bac0f", "#9bbc0f"],
        "cga" => &["#000000", "#55ffff", "#ff55ff", "#ffffff"],
        "pico8" | "pico-8" => &[
            "#000000", "#1d2b53", "#7e2553", "#008751", "#ab5236", "#5f574f", "#c2c3c7", "#fff1e8",
            "#ff004d", "#ffa300", "#ffec27", "#00e436", "#29adff", "#83769c", "#ff77a8", "#ffccaa",
        ],
        "sweetie16" => &[
            "#1a1c2c", "#5d275d", "#b13e53", "#ef7d57", "#ffcd75", "#a7f070", "#38b764", "#257179",
            "#29366f", "#3b5dc9", "#41a6f6", "#73eff7", "#f4f4f4", "#94b0c2", "#566c86", "#333c57",
        ],
        "web" => {
            let mut web = Vec::with_capacity(216);
            for r in [0_u8, 51, 102, 153, 204, 255] {
                for g in [0_u8, 51, 102, 153, 204, 255] {
                    for b in [0_u8, 51, 102, 153, 204, 255] {
                        web.push(Srgb8([r, g, b, 255]).to_premul_linear());
                    }
                }
            }
            return Some(web);
        }
        _ => return None,
    };
    Some(
        hexes
            .iter()
            .filter_map(|h| Srgb8::parse(h).ok())
            .map(Srgb8::to_premul_linear)
            .collect(),
    )
}

#[derive(Clone, Copy)]
struct PalEntry {
    lin: [f32; 3],
    lab: [f32; 3],
}

#[derive(Clone, Copy)]
struct HistSample {
    lin: [f32; 3],
    lab: [f32; 3],
    weight: u32,
}

/// Quantize `src` to an adaptive CIE `L*a*b*` palette of `max_colors` (`2..=256`) or an explicit `custom_palette`,
/// applying GIMP 3's linear-RGB error diffusion or Bayer positional two-color dithering.
pub fn quantize_indexed(
    src: &TileSurface,
    max_colors: usize,
    custom_palette: Option<&[PremulRgba]>,
    dither: IndexedDitherMode,
    dither_amount: f32,
    alpha_threshold: Option<f32>,
) -> TileSurface {
    let w = src.width as usize;
    let h = src.height as usize;
    if w == 0 || h == 0 {
        return src.clone();
    }
    let target_k = max_colors.clamp(2, 256);
    let strength = dither_amount.clamp(0.0, 1.0);

    let palette: Vec<PalEntry> = if let Some(pal) = custom_palette.filter(|p| !p.is_empty()) {
        pal.iter()
            .map(|c| {
                let [r, g, b, _] = c.to_straight_linear();
                PalEntry {
                    lin: [r, g, b],
                    lab: linear_rgb_to_cielab([r, g, b]),
                }
            })
            .collect()
    } else {
        build_cielab_mediancut_palette(src, target_k)
    };

    if palette.is_empty() {
        return src.clone();
    }

    let mut out = TileSurface::new(src.width, src.height);

    match dither {
        IndexedDitherMode::None => {
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let px = src.get(x, y);
                    let out_a = resolve_alpha(px.0[3], alpha_threshold);
                    if out_a <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, _] = px.to_straight_linear();
                    let best = nearest_lab_entry(&palette, [r, g, b]);
                    let c = palette[best].lin;
                    out.set(x, y, PremulRgba::from_straight_linear(c[0], c[1], c[2], out_a));
                }
            }
        }
        IndexedDitherMode::Bayer4 | IndexedDitherMode::Bayer8 => {
            let is_8 = matches!(dither, IndexedDitherMode::Bayer8);
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let px = src.get(x, y);
                    let out_a = resolve_alpha(px.0[3], alpha_threshold);
                    if out_a <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, _] = px.to_straight_linear();
                    let (i1, i2, mix_t) = best_two_color_mix(&palette, [r, g, b]);
                    let bayer_thr = if is_8 {
                        bayer8_threshold(x as usize, y as usize)
                    } else {
                        bayer4_threshold(x as usize, y as usize)
                    };
                    let eff_t = mix_t * strength;
                    let chosen = if eff_t > bayer_thr { i2 } else { i1 };
                    let c = palette[chosen].lin;
                    out.set(x, y, PremulRgba::from_straight_linear(c[0], c[1], c[2], out_a));
                }
            }
        }
        IndexedDitherMode::FloydSteinberg
        | IndexedDitherMode::FloydSteinbergLowBleed
        | IndexedDitherMode::Atkinson => {
            // GIMP 2024 algorithm: diffuse quantization error in straight linear RGB, match in CIE Lab!
            let bleed = match dither {
                IndexedDitherMode::FloydSteinberg => strength,
                IndexedDitherMode::FloydSteinbergLowBleed => strength * 0.72,
                IndexedDitherMode::Atkinson => strength,
                _ => strength,
            };
            let mut buf = vec![[0.0_f32; 3]; w * h];
            let mut alphas = vec![0.0_f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let px = src.get(x as i32, y as i32);
                    let oa = resolve_alpha(px.0[3], alpha_threshold);
                    alphas[y * w + x] = oa;
                    if oa > 1e-6 {
                        let [r, g, b, _] = px.to_straight_linear();
                        buf[y * w + x] = [r, g, b];
                    }
                }
            }

            let is_atkinson = matches!(dither, IndexedDitherMode::Atkinson);
            for y in 0..h {
                let reverse = !is_atkinson && (y % 2 == 1);
                for step_x in 0..w {
                    let x = if reverse { w - 1 - step_x } else { step_x };
                    let idx = y * w + x;
                    let oa = alphas[idx];
                    if oa <= 1e-6 {
                        continue;
                    }
                    let cur = [
                        buf[idx][0].clamp(0.0, 1.0),
                        buf[idx][1].clamp(0.0, 1.0),
                        buf[idx][2].clamp(0.0, 1.0),
                    ];
                    let best = nearest_lab_entry(&palette, cur);
                    let q = palette[best].lin;
                    out.set(
                        x as i32,
                        y as i32,
                        PremulRgba::from_straight_linear(q[0], q[1], q[2], oa),
                    );

                    let err = [
                        (cur[0] - q[0]) * bleed,
                        (cur[1] - q[1]) * bleed,
                        (cur[2] - q[2]) * bleed,
                    ];

                    let dir: isize = if reverse { -1 } else { 1 };
                    if is_atkinson {
                        // Atkinson 6-neighbor 1/8 kernel
                        for (dx, dy) in [(1_isize, 0_isize), (2, 0), (-1, 1), (0, 1), (1, 1), (0, 2)] {
                            add_err(&mut buf, &alphas, w, h, x as isize + dx, y as isize + dy, err, 1.0 / 8.0);
                        }
                    } else {
                        // Serpentine Floyd-Steinberg (7/16, 3/16, 5/16, 1/16)
                        add_err(&mut buf, &alphas, w, h, x as isize + dir, y as isize, err, 7.0 / 16.0);
                        add_err(&mut buf, &alphas, w, h, x as isize - dir, y as isize + 1, err, 3.0 / 16.0);
                        add_err(&mut buf, &alphas, w, h, x as isize, y as isize + 1, err, 5.0 / 16.0);
                        add_err(&mut buf, &alphas, w, h, x as isize + dir, y as isize + 1, err, 1.0 / 16.0);
                    }
                }
            }
        }
    }

    out
}

#[inline]
fn resolve_alpha(a: f32, threshold: Option<f32>) -> f32 {
    match threshold {
        Some(t) => {
            if a >= t {
                1.0
            } else {
                0.0
            }
        }
        None => a,
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn add_err(
    buf: &mut [[f32; 3]],
    alphas: &[f32],
    w: usize,
    h: usize,
    nx: isize,
    ny: isize,
    err: [f32; 3],
    weight: f32,
) {
    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
        let n_idx = ny as usize * w + nx as usize;
        if alphas[n_idx] > 1e-6 {
            buf[n_idx][0] = (buf[n_idx][0] + err[0] * weight).clamp(-0.15, 1.15);
            buf[n_idx][1] = (buf[n_idx][1] + err[1] * weight).clamp(-0.15, 1.15);
            buf[n_idx][2] = (buf[n_idx][2] + err[2] * weight).clamp(-0.15, 1.15);
        }
    }
}

#[inline]
fn nearest_lab_entry(palette: &[PalEntry], lin: [f32; 3]) -> usize {
    let lab = linear_rgb_to_cielab(lin);
    let mut best_i = 0_usize;
    let mut best_d = f32::MAX;
    for (i, p) in palette.iter().enumerate() {
        let dl = lab[0] - p.lab[0];
        let da = lab[1] - p.lab[1];
        let db = lab[2] - p.lab[2];
        // Luminance weighted slightly higher matching GIMP CPercep perceptual salience
        let d2 = 1.25 * dl * dl + da * da + db * db;
        if d2 < best_d {
            best_d = d2;
            best_i = i;
        }
    }
    best_i
}

/// GIMP two-closest-color projection for artifact-free Bayer positional dithering.
fn best_two_color_mix(palette: &[PalEntry], lin: [f32; 3]) -> (usize, usize, f32) {
    let i1 = nearest_lab_entry(palette, lin);
    if palette.len() <= 1 {
        return (i1, i1, 0.0);
    }
    let c1 = palette[i1].lin;
    let rx = lin[0] - c1[0];
    let ry = lin[1] - c1[1];
    let rz = lin[2] - c1[2];
    let r_norm2 = rx * rx + ry * ry + rz * rz;
    if r_norm2 < 1e-6 {
        return (i1, i1, 0.0);
    }

    let mut best_i2 = i1;
    let mut best_t = 0.0_f32;
    let mut best_err = r_norm2;

    for (i2, p2) in palette.iter().enumerate() {
        if i2 == i1 {
            continue;
        }
        let vx = p2.lin[0] - c1[0];
        let vy = p2.lin[1] - c1[1];
        let vz = p2.lin[2] - c1[2];
        let v_norm2 = vx * vx + vy * vy + vz * vz;
        if v_norm2 < 1e-6 {
            continue;
        }
        let t = ((rx * vx + ry * vy + rz * vz) / v_norm2).clamp(0.0, 0.5);
        if t <= 1e-3 {
            continue;
        }
        let ex = rx - vx * t;
        let ey = ry - vy * t;
        let ez = rz - vz * t;
        // Penalize wide brightness jumps slightly so Bayer patterns stay smooth & low-contrast
        let jump_penalty = 0.12 * v_norm2 * t;
        let err = ex * ex + ey * ey + ez * ez + jump_penalty;
        if err < best_err {
            best_err = err;
            best_i2 = i2;
            best_t = t;
        }
    }

    // Canonicalize pair ordering `(min_idx, max_idx)` so checkerboard phase never flips arbitrarily!
    if best_i2 < i1 {
        (best_i2, i1, 1.0 - best_t)
    } else {
        (i1, best_i2, best_t)
    }
}

fn bayer4_threshold(x: usize, y: usize) -> f32 {
    const M4: [[u8; 4]; 4] = [
        [0, 8, 2, 10],
        [12, 4, 14, 6],
        [3, 11, 1, 9],
        [15, 7, 13, 5],
    ];
    (f32::from(M4[y & 3][x & 3]) + 0.5) / 16.0
}

fn bayer8_threshold(x: usize, y: usize) -> f32 {
    const M8: [[u8; 8]; 8] = [
        [0, 32, 8, 40, 2, 34, 10, 42],
        [48, 16, 56, 24, 50, 18, 58, 26],
        [12, 44, 4, 36, 14, 46, 6, 38],
        [60, 28, 52, 20, 62, 30, 54, 22],
        [3, 35, 11, 43, 1, 33, 9, 41],
        [51, 19, 59, 27, 49, 17, 57, 25],
        [15, 47, 7, 39, 13, 45, 5, 37],
        [63, 31, 55, 23, 61, 29, 53, 21],
    ];
    (f32::from(M8[y & 7][x & 7]) + 0.5) / 64.0
}

/// Build an adaptive palette of up to `target_k` colors using population-weighted perceptual variance splitting in CIE `L*a*b*`.
fn build_cielab_mediancut_palette(src: &TileSurface, target_k: usize) -> Vec<PalEntry> {
    // 15-bit RGB555 histogram (`32x32x32 = 32,768` bins) for fast O(N) exact/approximate color counting
    let mut counts = vec![0_u32; 32_768];
    let mut lin_sums = vec![[0.0_f64; 3]; 32_768];

    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 0.02 {
                continue;
            }
            let [rp, gp, bp, _] = px.to_perceptual_srgba();
            let [rl, gl, bl, _] = px.to_straight_linear();
            let qr = ((rp * 31.0).round() as usize).min(31);
            let qg = ((gp * 31.0).round() as usize).min(31);
            let qb = ((bp * 31.0).round() as usize).min(31);
            let bin = (qr << 10) | (qg << 5) | qb;
            counts[bin] += 1;
            lin_sums[bin][0] += f64::from(rl);
            lin_sums[bin][1] += f64::from(gl);
            lin_sums[bin][2] += f64::from(bl);
        }
    }

    let mut samples: Vec<HistSample> = Vec::new();
    for (bin, &cnt) in counts.iter().enumerate() {
        if cnt == 0 {
            continue;
        }
        let inv = 1.0 / f64::from(cnt);
        let lin = [
            (lin_sums[bin][0] * inv) as f32,
            (lin_sums[bin][1] * inv) as f32,
            (lin_sums[bin][2] * inv) as f32,
        ];
        samples.push(HistSample {
            lin,
            lab: linear_rgb_to_cielab(lin),
            weight: cnt,
        });
    }

    if samples.is_empty() {
        return vec![PalEntry {
            lin: [0.0, 0.0, 0.0],
            lab: [0.0, 0.0, 0.0],
        }];
    }

    if samples.len() <= target_k {
        return samples
            .into_iter()
            .map(|s| PalEntry {
                lin: s.lin,
                lab: s.lab,
            })
            .collect();
    }

    let mut boxes: Vec<Vec<HistSample>> = vec![samples];
    while boxes.len() < target_k {
        // Pick the box with the highest weighted perceptual CIE Lab variance along any single axis
        let mut best_box_idx = None;
        let mut best_axis = 0_usize;
        let mut best_var = 0.0_f64;
        let mut best_mean = 0.0_f32;

        for (bi, b) in boxes.iter().enumerate() {
            if b.len() <= 1 {
                continue;
            }
            let total_w: f64 = b.iter().map(|s| f64::from(s.weight)).sum();
            if total_w <= 0.0 {
                continue;
            }
            for axis in 0..3 {
                let axis_scale = if axis == 0 { 1.25 } else { 1.0 };
                let mean = (b
                    .iter()
                    .map(|s| f64::from(s.lab[axis]) * f64::from(s.weight))
                    .sum::<f64>()
                    / total_w) as f32;
                let var: f64 = b
                    .iter()
                    .map(|s| {
                        let d = f64::from(s.lab[axis] - mean);
                        d * d * f64::from(s.weight) * axis_scale
                    })
                    .sum();
                if var > best_var {
                    best_var = var;
                    best_box_idx = Some(bi);
                    best_axis = axis;
                    best_mean = mean;
                }
            }
        }

        let Some(split_idx) = best_box_idx else {
            break;
        };
        let mut target_box = boxes.swap_remove(split_idx);
        target_box.sort_by(|a, b| {
            a.lab[best_axis]
                .partial_cmp(&b.lab[best_axis])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let split_pos = target_box
            .iter()
            .position(|s| s.lab[best_axis] > best_mean)
            .unwrap_or(target_box.len() / 2)
            .clamp(1, target_box.len() - 1);

        let right = target_box.split_off(split_pos);
        boxes.push(target_box);
        boxes.push(right);
    }

    boxes
        .into_iter()
        .map(|b| {
            let total_w: f64 = b.iter().map(|s| f64::from(s.weight)).sum::<f64>().max(1.0);
            let mut sum_lin = [0.0_f64; 3];
            for s in &b {
                let w = f64::from(s.weight);
                sum_lin[0] += f64::from(s.lin[0]) * w;
                sum_lin[1] += f64::from(s.lin[1]) * w;
                sum_lin[2] += f64::from(s.lin[2]) * w;
            }
            let mut lin = [
                (sum_lin[0] / total_w) as f32,
                (sum_lin[1] / total_w) as f32,
                (sum_lin[2] / total_w) as f32,
            ];
            // GIMP endpoint snap: snap near-pure black/white centroids cleanly
            if lin[0] < 0.0015 && lin[1] < 0.0015 && lin[2] < 0.0015 {
                lin = [0.0, 0.0, 0.0];
            } else if lin[0] > 0.995 && lin[1] > 0.995 && lin[2] > 0.995 {
                lin = [1.0, 1.0, 1.0];
            }
            PalEntry {
                lin,
                lab: linear_rgb_to_cielab(lin),
            }
        })
        .collect()
}
