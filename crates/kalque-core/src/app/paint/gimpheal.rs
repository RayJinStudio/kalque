//! 1:1 port of GIMP `app/paint/gimpheal.c` & `gimpclone.c`:
//! 500-iteration adaptive-SOR Poisson Discrete Laplace solver in perceptual `R'G'B'A` (`paint_heal_spot` / `paint_heal_line`) & Clone Stamp.

use super::gimppaintcore_stroke::{brush_mask, resample_arc_length, BrushSpec, PaintTelemetry};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::PremulRgba;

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

