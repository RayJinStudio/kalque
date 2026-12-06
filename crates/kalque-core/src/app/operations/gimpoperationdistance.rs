//! Exact $O(W \cdot H)$ Felzenszwalb-Huttenlocher 2D Euclidean Distance Transform & separable scalar blur
//! (powers non-destructive stroke/glow/bevel/satin distance fields, analogous to GEGL `gegl:distance-transform`).

pub(crate) const EDT_INF: f32 = 1.0e18;

/// 1D squared Euclidean Distance Transform via Felzenszwalb & Huttenlocher lower envelope of parabolas.
pub(crate) fn edt_1d(f: &[f32], n: usize, v: &mut [usize], z: &mut [f32], out: &mut [f32]) {
    if n == 0 {
        return;
    }
    let mut k = 0_usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let fq = f[q];
        if fq >= EDT_INF * 0.5 {
            continue;
        }
        let mut s;
        loop {
            let vk = v[k];
            let fvk = f[vk];
            if fvk >= EDT_INF * 0.5 {
                s = f32::NEG_INFINITY;
            } else {
                let q_f = q as f32;
                let vk_f = vk as f32;
                s = ((fq + q_f * q_f) - (fvk + vk_f * vk_f)) / (2.0 * (q_f - vk_f));
            }
            if s <= z[k] {
                if k == 0 {
                    break;
                }
                k -= 1;
            } else {
                break;
            }
        }
        if f[v[k]] < EDT_INF * 0.5 {
            k += 1;
        }
        v[k] = q;
        z[k] = s.max(z[k.saturating_sub(1)]);
        if k == 0 {
            z[0] = f32::NEG_INFINITY;
        }
        z[k + 1] = f32::INFINITY;
    }

    if f[v[0]] >= EDT_INF * 0.5 {
        for d in out.iter_mut().take(n) {
            *d = EDT_INF;
        }
        return;
    }

    let mut cur_k = 0_usize;
    for (q, d_out) in out.iter_mut().enumerate().take(n) {
        while z[cur_k + 1] < q as f32 {
            cur_k += 1;
        }
        let dx = q as f32 - v[cur_k] as f32;
        *d_out = dx * dx + f[v[cur_k]];
    }
}

/// Exact 2D Euclidean distance (`sqrt(d^2)`) to the nearest seed (`seed_cost[i] == 0.0`, non-seed `EDT_INF`, or sub-pixel seeded!).
pub(crate) fn edt_2d_sqrt(seed_cost: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut tmp = vec![EDT_INF; w * h];
    let max_dim = w.max(h);
    let mut v = vec![0_usize; max_dim + 1];
    let mut z = vec![0.0_f32; max_dim + 2];
    let mut line_in = vec![0.0_f32; max_dim];
    let mut line_out = vec![0.0_f32; max_dim];

    // Pass 1: columns
    for x in 0..w {
        for y in 0..h {
            line_in[y] = seed_cost[y * w + x];
        }
        edt_1d(&line_in[..h], h, &mut v, &mut z, &mut line_out[..h]);
        for y in 0..h {
            tmp[y * w + x] = line_out[y];
        }
    }

    // Pass 2: rows + sqrt
    let mut dist = vec![0.0_f32; w * h];
    for y in 0..h {
        let row = &tmp[y * w..(y + 1) * w];
        edt_1d(row, w, &mut v, &mut z, &mut line_out[..w]);
        for x in 0..w {
            let d2 = line_out[x];
            dist[y * w + x] = if d2 >= EDT_INF * 0.25 {
                1.0e6
            } else {
                d2.max(0.0).sqrt()
            };
        }
    }
    dist
}

/// Compute sub-pixel outward distance `d_out` (`0` inside shape, `>0` outside) and inward distance `d_in` (`0` outside, `>0` inside).
pub(crate) fn compute_signed_distances(alpha: &[f32], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let n = w * h;
    let mut seed_inside = vec![EDT_INF; n];
    let mut seed_outside = vec![EDT_INF; n];
    for i in 0..n {
        let a = alpha[i].clamp(0.0, 1.0);
        if a >= 0.5 {
            // Sub-pixel boundary offset `(0.5..1.0 -> 0.5..0.0)`
            let sub = (1.0 - a).max(0.0);
            seed_inside[i] = sub * sub;
        }
        if a <= 0.5 {
            let sub = a.max(0.0);
            seed_outside[i] = sub * sub;
        }
    }
    let mut d_out = edt_2d_sqrt(&seed_inside, w, h);
    let mut d_in = edt_2d_sqrt(&seed_outside, w, h);
    for i in 0..n {
        d_out[i] = if alpha[i] >= 0.5 { 0.0 } else { (d_out[i] - 0.5).max(0.0) };
        d_in[i] = if alpha[i] <= 0.5 { 0.0 } else { (d_in[i] - 0.5).max(0.0) };
    }
    (d_out, d_in)
}

/// Fast separable 2-pass Gaussian blur on a flat `f32` alpha buffer (`size` = Photoshop blur px, `sigma = size * 0.42`).
pub(crate) fn blur_scalar_buffer(src: &[f32], w: usize, h: usize, ps_size: f32) -> Vec<f32> {
    if ps_size <= 0.25 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let sigma = (ps_size * 0.45).max(0.35);
    let r = (sigma * 2.8).ceil() as isize;
    let klen = (2 * r + 1) as usize;
    let mut kernel = Vec::with_capacity(klen);
    let mut ksum = 0.0_f32;
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    for i in -r..=r {
        let wt = (-(i as f32 * i as f32) * inv_2s2).exp();
        kernel.push(wt);
        ksum += wt;
    }
    for wt in &mut kernel {
        *wt /= ksum;
    }

    let mut horiz = vec![0.0_f32; w * h];
    let w_i = w as isize;
    let h_i = h as isize;
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let mut acc = 0.0_f32;
            for (ki, &wt) in kernel.iter().enumerate() {
                let sx = x as isize + (ki as isize - r);
                if sx >= 0 && sx < w_i {
                    acc += src[row_off + sx as usize] * wt;
                }
            }
            horiz[row_off + x] = acc;
        }
    }

    let mut out = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0_f32;
            for (ki, &wt) in kernel.iter().enumerate() {
                let sy = y as isize + (ki as isize - r);
                if sy >= 0 && sy < h_i {
                    acc += horiz[(sy as usize) * w + x] * wt;
                }
            }
            out[y * w + x] = acc;
        }
    }
    out
}

