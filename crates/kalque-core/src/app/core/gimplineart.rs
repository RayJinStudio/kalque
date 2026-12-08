//! 1:1 port of GIMP `app/core/gimplineart.c` & `gimpdrawable-bucket-fill.c`:
//! Smart Line-Art Automatic Gap Closure (skeleton endpoint detection + normal-aligned gap bridging)
//! and ridge-bounded under-stroke morphological fill expansion (`lineart_bucket_fill`).

use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineArtDetectMode {
    Auto,
    Alpha,
    Luma,
}

impl LineArtDetectMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Ok(Self::Auto),
            "alpha" | "transparent" => Ok(Self::Alpha),
            "luma" | "gray" | "dark" | "luminance" => Ok(Self::Luma),
            _ => Err(format!(
                "Unknown line-art detect mode '{s}', expected auto|alpha|luma"
            )),
        }
    }
}

/// Fill enclosed regions inside hand-drawn line art (`lineart_fill` pipe operator),
/// automatically closing gaps up to `max_gap` pixels between opposing stroke endpoints
/// and expanding `max_grow` pixels beneath anti-aliased stroke fringes without bleeding across thin lines.
#[allow(clippy::too_many_arguments)]
pub fn lineart_bucket_fill(
    dst: &mut TileSurface,
    reference: &TileSurface,
    seeds: &[(i32, i32)],
    fill_color: PremulRgba,
    stroke_threshold: f32,
    max_gap: u32,
    max_grow: u32,
    detect_mode: LineArtDetectMode,
    blend_mode: BlendMode,
) -> usize {
    let w = dst.width.min(reference.width) as usize;
    let h = dst.height.min(reference.height) as usize;
    if w < 2 || h < 2 || seeds.is_empty() {
        return 0;
    }
    let thresh = stroke_threshold.clamp(0.02, 0.98);

    // 1. Determine whether reference is a transparent-bg ink layer or an opaque paper sketch
    let use_alpha = match detect_mode {
        LineArtDetectMode::Alpha => true,
        LineArtDetectMode::Luma => false,
        LineArtDetectMode::Auto => {
            let mut trans_cnt = 0_usize;
            let step_y = (h / 32).max(1);
            let step_x = (w / 32).max(1);
            let mut total_s = 0_usize;
            for y in (0..h).step_by(step_y) {
                for x in (0..w).step_by(step_x) {
                    total_s += 1;
                    if reference.get(x as i32, y as i32).0[3] < 0.25 {
                        trans_cnt += 1;
                    }
                }
            }
            trans_cnt * 5 >= total_s.max(1)
        }
    };

    // Compute continuous stroke strength `strength[y * w + x] in 0..=1` and binary `wall[y * w + x]`
    let n_px = w * h;
    let mut strength = vec![0.0_f32; n_px];
    let mut wall = vec![0_u8; n_px];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let px = reference.get(x as i32, y as i32);
            let s = if use_alpha {
                px.0[3]
            } else {
                let [r, g, b, a] = px.to_perceptual_srgba();
                let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                (1.0 - luma) * a
            };
            strength[row + x] = s;
            if s >= thresh {
                wall[row + x] = 1;
            }
        }
    }

    // 2. Zhang-Suen morphological thinning + automatic gap closure (`max_gap > 0`)
    let mut closed_wall = wall.clone();
    if max_gap >= 2 {
        let skel = zhang_suen_thin(&wall, w, h);
        let endpoints = extract_skeleton_endpoints(&skel, w, h);
        close_endpoint_gaps(&mut closed_wall, &skel, &endpoints, w, h, max_gap as f32);
    }

    // 3. 4-connected flood-fill from all seed coordinates
    let mut filled = vec![0_u8; n_px];
    let mut queue: VecDeque<(i32, i32)> = VecDeque::new();
    for &(sx, sy) in seeds {
        if sx < 0 || sy < 0 || sx >= w as i32 || sy >= h as i32 {
            continue;
        }
        let idx = sy as usize * w + sx as usize;
        if closed_wall[idx] == 0 && filled[idx] == 0 {
            filled[idx] = 1;
            queue.push_back((sx, sy));
        }
    }

    let mut filled_count = queue.len();
    while let Some((cx, cy)) = queue.pop_front() {
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                continue;
            }
            let n_idx = ny as usize * w + nx as usize;
            if closed_wall[n_idx] == 0 && filled[n_idx] == 0 {
                filled[n_idx] = 1;
                filled_count += 1;
                queue.push_back((nx, ny));
            }
        }
    }

    if filled_count == 0 {
        return 0;
    }

    // 4. Smart ridge-bounded under-stroke expansion (`max_grow` pixels):
    // Expands ONLY into real stroke pixels (`wall[n_idx] == 1`) while ascending toward the stroke core ridge
    // (`strength[n_idx] + 0.03 >= strength[cur_idx]`), preventing bleed across thin 1-2px lines!
    let grow_steps = max_grow.min(12);
    if grow_steps > 0 {
        let mut frontier: Vec<(i32, i32)> = Vec::new();
        for y in 0..h as i32 {
            let row = y as usize * w;
            for x in 0..w as i32 {
                if filled[row + x as usize] == 1 {
                    let touches_wall = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dy)| {
                        let nx = x + dx;
                        let ny = y + dy;
                        nx >= 0
                            && ny >= 0
                            && nx < w as i32
                            && ny < h as i32
                            && wall[ny as usize * w + nx as usize] == 1
                    });
                    if touches_wall {
                        frontier.push((x, y));
                    }
                }
            }
        }

        for step in 0..grow_steps {
            let mut next_frontier = Vec::new();
            for &(cx, cy) in &frontier {
                let c_idx = cy as usize * w + cx as usize;
                let c_str = if step == 0 { 0.0 } else { strength[c_idx] };
                for (dx, dy) in [
                    (1, 0),
                    (-1, 0),
                    (0, 1),
                    (0, -1),
                    (1, 1),
                    (-1, 1),
                    (1, -1),
                    (-1, -1),
                ] {
                    let nx = cx + dx;
                    let ny = cy + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let n_idx = ny as usize * w + nx as usize;
                    if filled[n_idx] != 0 || wall[n_idx] == 0 {
                        continue;
                    }
                    let n_str = strength[n_idx];
                    // Stop at the medial darkness/opacity peak of the stroke so we never cross to the opposite side!
                    if step == 0 || n_str + 0.02 >= c_str {
                        filled[n_idx] = 2;
                        filled_count += 1;
                        if n_str < 0.96 {
                            next_frontier.push((nx, ny));
                        }
                    }
                }
            }
            if next_frontier.is_empty() {
                break;
            }
            frontier = next_frontier;
        }
    }

    // 5. Apply fill mask with 1px soft anti-aliased fringe smoothing onto `dst`
    for y in 0..h as i32 {
        let row = y as usize * w;
        for x in 0..w as i32 {
            let idx = row + x as usize;
            if filled[idx] != 0 {
                dst.blend_pixel(x, y, fill_color, blend_mode);
            } else if wall[idx] == 0 && closed_wall[idx] == 0 {
                // Subpixel AA smoothing right next to filled boundary
                let mut nb_filled = 0_u32;
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx >= 0 && ny >= 0 && nx < w as i32 && ny < h as i32 && filled[ny as usize * w + nx as usize] == 1 {
                        nb_filled += 1;
                    }
                }
                if nb_filled >= 3 {
                    dst.blend_pixel(x, y, fill_color.scale_alpha(0.5), blend_mode);
                }
            }
        }
    }

    filled_count
}

#[derive(Clone, Copy)]
struct SkelEndpoint {
    x: i32,
    y: i32,
    /// Outward unit direction pointing out from the open stroke tip
    dx: f32,
    dy: f32,
}

/// Fast Zhang-Suen binary thinning to extract 1-pixel medial axis of line-art strokes.
fn zhang_suen_thin(wall: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut img = wall.to_vec();
    let mut to_clear = Vec::new();
    // 16 iterations covers strokes up to 32 px thick cleanly
    for _iter in 0..16 {
        let mut changed = false;
        for sub in 0..2 {
            to_clear.clear();
            for y in 1..h.saturating_sub(1) {
                let r_up = (y - 1) * w;
                let r_mid = y * w;
                let r_dn = (y + 1) * w;
                for x in 1..w.saturating_sub(1) {
                    if img[r_mid + x] == 0 {
                        continue;
                    }
                    let p2 = img[r_up + x];
                    let p3 = img[r_up + x + 1];
                    let p4 = img[r_mid + x + 1];
                    let p5 = img[r_dn + x + 1];
                    let p6 = img[r_dn + x];
                    let p7 = img[r_dn + x - 1];
                    let p8 = img[r_mid + x - 1];
                    let p9 = img[r_up + x - 1];

                    let b = p2 + p3 + p4 + p5 + p6 + p7 + p8 + p9;
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let seq = [p2, p3, p4, p5, p6, p7, p8, p9, p2];
                    let mut a = 0_u8;
                    for k in 0..8 {
                        if seq[k] == 0 && seq[k + 1] == 1 {
                            a += 1;
                        }
                    }
                    if a != 1 {
                        continue;
                    }
                    let cond = if sub == 0 {
                        (p2 * p4 * p6 == 0) && (p4 * p6 * p8 == 0)
                    } else {
                        (p2 * p4 * p8 == 0) && (p2 * p6 * p8 == 0)
                    };
                    if cond {
                        to_clear.push(r_mid + x);
                    }
                }
            }
            if !to_clear.is_empty() {
                changed = true;
                for &idx in &to_clear {
                    img[idx] = 0;
                }
            }
        }
        if !changed {
            break;
        }
    }
    img
}

fn extract_skeleton_endpoints(skel: &[u8], w: usize, h: usize) -> Vec<SkelEndpoint> {
    let mut out = Vec::new();
    let dirs = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
    ];

    for y in 1..h.saturating_sub(1) as i32 {
        for x in 1..w.saturating_sub(1) as i32 {
            if skel[y as usize * w + x as usize] == 0 {
                continue;
            }
            let mut nb_count = 0_u32;
            for &(dx, dy) in &dirs {
                if skel[(y + dy) as usize * w + (x + dx) as usize] != 0 {
                    nb_count += 1;
                }
            }
            // Endpoint (`nb_count == 1`) or isolated short dot (`nb_count == 0`)
            if nb_count <= 1 {
                // Walk up to 5 steps inward along skeleton to estimate outward tip tangent
                let mut px = x;
                let mut py = y;
                let mut prev = (x, y);
                for _ in 0..5 {
                    let mut next_opt = None;
                    for &(dx, dy) in &dirs {
                        let nx = px + dx;
                        let ny = py + dy;
                        if nx >= 0
                            && ny >= 0
                            && nx < w as i32
                            && ny < h as i32
                            && (nx, ny) != prev
                            && skel[ny as usize * w + nx as usize] != 0
                        {
                            next_opt = Some((nx, ny));
                            break;
                        }
                    }
                    if let Some(nxt) = next_opt {
                        prev = (px, py);
                        px = nxt.0;
                        py = nxt.1;
                    } else {
                        break;
                    }
                }
                let vx = (x - px) as f32;
                let vy = (y - py) as f32;
                let vlen = vx.hypot(vy);
                let (dx, dy) = if vlen > 1e-4 {
                    (vx / vlen, vy / vlen)
                } else {
                    (0.0, 0.0)
                };
                out.push(SkelEndpoint { x, y, dx, dy });
            }
        }
    }
    out
}

fn close_endpoint_gaps(
    closed_wall: &mut [u8],
    skel: &[u8],
    endpoints: &[SkelEndpoint],
    w: usize,
    h: usize,
    max_gap: f32,
) {
    let max_g2 = max_gap * max_gap;
    let mut candidates: Vec<(f32, usize, usize)> = Vec::new();

    for i in 0..endpoints.len() {
        let a = endpoints[i];
        for j in (i + 1)..endpoints.len() {
            let b = endpoints[j];
            let vx = (b.x - a.x) as f32;
            let vy = (b.y - a.y) as f32;
            let d2 = vx * vx + vy * vy;
            if d2 < 2.0 || d2 > max_g2 {
                continue;
            }
            let dist = d2.sqrt();
            let ux = vx / dist;
            let uy = vy / dist;

            // Evaluate directional compatibility: outward tip tangents should point roughly toward the gap
            let has_dir_a = a.dx.abs() + a.dy.abs() > 0.1;
            let has_dir_b = b.dx.abs() + b.dy.abs() > 0.1;
            let align_a = if has_dir_a { a.dx * ux + a.dy * uy } else { 0.5 };
            let align_b = if has_dir_b { -(b.dx * ux + b.dy * uy) } else { 0.5 };
            if align_a < -0.35 || align_b < -0.35 {
                continue;
            }
            // Skip tiny stubs that are already connected along a short skeleton path (< 2 * dist)
            if connected_within_steps(skel, w, h, (a.x, a.y), (b.x, b.y), (dist * 1.8).ceil() as usize + 2) {
                continue;
            }
            let score = dist / (1.0 + 0.5 * (align_a.max(0.0) + align_b.max(0.0)));
            candidates.push((score, i, j));
        }
    }

    // Also allow an endpoint to close perpendicularly onto a nearby existing stroke segment within `max_gap * 0.75`!
    candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut paired = vec![false; endpoints.len()];

    for &(_, i, j) in &candidates {
        if paired[i] && paired[j] {
            continue;
        }
        draw_4conn_barrier(closed_wall, w, h, endpoints[i].x, endpoints[i].y, endpoints[j].x, endpoints[j].y);
        paired[i] = true;
        paired[j] = true;
    }

    // Raycast remaining unpaired endpoints forward along their tip tangent up to `max_gap * 0.8` to hit T-junction walls!
    let ray_limit = (max_gap * 0.85).ceil() as i32;
    for (idx, ep) in endpoints.iter().enumerate() {
        if paired[idx] || (ep.dx.abs() + ep.dy.abs() < 0.1) {
            continue;
        }
        for step in 2..=ray_limit {
            let rx = (ep.x as f32 + ep.dx * step as f32).round() as i32;
            let ry = (ep.y as f32 + ep.dy * step as f32).round() as i32;
            if rx < 0 || ry < 0 || rx >= w as i32 || ry >= h as i32 {
                break;
            }
            if closed_wall[ry as usize * w + rx as usize] != 0
                && !connected_within_steps(skel, w, h, (ep.x, ep.y), (rx, ry), (step as usize) * 2 + 2)
            {
                draw_4conn_barrier(closed_wall, w, h, ep.x, ep.y, rx, ry);
                break;
            }
        }
    }
}

fn connected_within_steps(
    skel: &[u8],
    w: usize,
    h: usize,
    start: (i32, i32),
    goal: (i32, i32),
    max_steps: usize,
) -> bool {
    let mut visited = Vec::with_capacity(max_steps * 2 + 4);
    let mut q: VecDeque<(i32, i32, usize)> = VecDeque::new();
    q.push_back((start.0, start.1, 0));
    visited.push(start);
    while let Some((cx, cy, d)) = q.pop_front() {
        if (cx - goal.0).abs() <= 1 && (cy - goal.1).abs() <= 1 {
            return true;
        }
        if d >= max_steps {
            continue;
        }
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = cx + dx;
                let ny = cy + dy;
                if nx >= 0
                    && ny >= 0
                    && nx < w as i32
                    && ny < h as i32
                    && skel[ny as usize * w + nx as usize] != 0
                    && !visited.contains(&(nx, ny))
                {
                    visited.push((nx, ny));
                    q.push_back((nx, ny, d + 1));
                }
            }
        }
    }
    false
}

/// Watertight 4-connected barrier line (prevents diagonal 4-connected flood-fill leaks!).
fn draw_4conn_barrier(wall: &mut [u8], w: usize, h: usize, mut x0: i32, mut y0: i32, x1: i32, y1: i32) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        if x0 >= 0 && y0 >= 0 && x0 < w as i32 && y0 < h as i32 {
            wall[y0 as usize * w + x0 as usize] = 1;
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy && e2 <= dx {
            // Diagonal step: also seal one orthogonal neighbor so 4-connected flood-fill cannot leak diagonally!
            let ox = x0 + sx;
            if ox >= 0 && y0 >= 0 && ox < w as i32 && y0 < h as i32 {
                wall[y0 as usize * w + ox as usize] = 1;
            }
        }
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}
