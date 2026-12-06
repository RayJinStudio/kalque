//! 1:1 port of GIMP `app/core/gimpbezierdesc.c` & `gimpscanconvert.c`:
//! Cubic Bezier subpath geometry, boolean path combine modes, and 8x8 sub-pixel anti-aliased scanline rasterizer.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorPathOp {
    /// `0`: Exclude Overlapping Shapes (`XOR`)
    Exclude = 0,
    /// `1`: Combine Shapes (`Union` / `OR`)
    Combine = 1,
    /// `2`: Subtract Front Shape (`AND NOT`)
    Subtract = 2,
    /// `3`: Intersect Shape Areas (`AND`)
    Intersect = 3,
}

impl VectorPathOp {
    pub(crate) fn from_i16(v: i16) -> Self {
        match v {
            0 => Self::Exclude,
            2 => Self::Subtract,
            3 => Self::Intersect,
            _ => Self::Combine,
        }
    }
}

/// Normalized `[0.0, 1.0]` cubic Bézier knot (`x_norm = x_px / doc_w`, `y_norm = y_px / doc_h`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BezierKnot {
    pub in_ctrl: (f64, f64),
    pub anchor: (f64, f64),
    pub out_ctrl: (f64, f64),
    pub linked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BezierSubpath {
    pub closed: bool,
    pub op: VectorPathOp,
    pub knots: Vec<BezierKnot>,
}

pub type PsdBezierSubpath = BezierSubpath;

#[derive(Debug, Clone, PartialEq)]
pub struct PsdVectorMask {
    pub invert: bool,
    pub not_linked: bool,
    pub disabled: bool,
    pub initial_fill_all: bool,
    pub even_odd: bool,
    pub subpaths: Vec<BezierSubpath>,
}

impl Default for PsdVectorMask {
    fn default() -> Self {
        Self {
            invert: false,
            not_linked: false,
            disabled: false,
            initial_fill_all: false,
            even_odd: false,
            subpaths: Vec::new(),
        }
    }
}



fn flatten_cubic_bezier(
    p0: (f64, f64),
    c1: (f64, f64),
    c2: (f64, f64),
    p3: (f64, f64),
    depth: u32,
    out: &mut Vec<(f64, f64)>,
) {
    // Flatness metric: max control-point deviation from chord `p0 -> p3`
    let ux = 3.0 * c1.0 - 2.0 * p0.0 - p3.0;
    let uy = 3.0 * c1.1 - 2.0 * p0.1 - p3.1;
    let vx = 3.0 * c2.0 - 2.0 * p3.0 - p0.0;
    let vy = 3.0 * c2.1 - 2.0 * p3.1 - p0.1;
    let err_sq = (ux * ux).max(vx * vx) + (uy * uy).max(vy * vy);

    if err_sq <= 0.04 || depth >= 10 {
        out.push(p3);
        return;
    }

    let m01 = (0.5 * (p0.0 + c1.0), 0.5 * (p0.1 + c1.1));
    let m12 = (0.5 * (c1.0 + c2.0), 0.5 * (c1.1 + c2.1));
    let m23 = (0.5 * (c2.0 + p3.0), 0.5 * (c2.1 + p3.1));
    let m012 = (0.5 * (m01.0 + m12.0), 0.5 * (m01.1 + m12.1));
    let m123 = (0.5 * (m12.0 + m23.0), 0.5 * (m12.1 + m23.1));
    let mid = (0.5 * (m012.0 + m123.0), 0.5 * (m012.1 + m123.1));

    flatten_cubic_bezier(p0, m01, m012, mid, depth + 1, out);
    flatten_cubic_bezier(mid, m123, m23, p3, depth + 1, out);
}

fn subpath_to_pixel_polygon(sp: &BezierSubpath, doc_w: f64, doc_h: f64) -> Vec<(f64, f64)> {
    if sp.knots.len() < 2 {
        return Vec::new();
    }
    let n = sp.knots.len();
    let mut poly = Vec::with_capacity(n * 8 + 1);
    let first = (sp.knots[0].anchor.0 * doc_w, sp.knots[0].anchor.1 * doc_h);
    poly.push(first);

    let seg_count = if sp.closed { n } else { n - 1 };
    for i in 0..seg_count {
        let k0 = &sp.knots[i];
        let k1 = &sp.knots[(i + 1) % n];
        let p0 = (k0.anchor.0 * doc_w, k0.anchor.1 * doc_h);
        let c1 = (k0.out_ctrl.0 * doc_w, k0.out_ctrl.1 * doc_h);
        let c2 = (k1.in_ctrl.0 * doc_w, k1.in_ctrl.1 * doc_h);
        let p3 = (k1.anchor.0 * doc_w, k1.anchor.1 * doc_h);
        flatten_cubic_bezier(p0, c1, c2, p3, 0, &mut poly);
    }

    if !sp.closed {
        if let Some(&first_pt) = poly.first() {
            poly.push(first_pt);
        }
    }
    poly
}

/// Rasterize a single closed polygon onto an `[f32]` coverage buffer (`w * h` at `(ox, oy)` document offset)
/// using 8x vertical supersampling + analytic sub-pixel horizontal span integration!
fn rasterize_polygon_aa(
    poly: &[(f64, f64)],
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
    even_odd: bool,
) -> Vec<f32> {
    let mut cov = vec![0.0_f32; w * h];
    if poly.len() < 3 || w == 0 || h == 0 {
        return cov;
    }

    const SUB_Y: usize = 8;
    let inv_sub = 1.0_f32 / (SUB_Y as f32);
    let mut crossings: Vec<(f64, i32)> = Vec::with_capacity(32);

    for py in 0..h {
        let row_off = py * w;
        let doc_y_base = (oy + py as i32) as f64;

        for sy in 0..SUB_Y {
            let scan_y = doc_y_base + (sy as f64 + 0.5) / (SUB_Y as f64);
            crossings.clear();

            for seg in poly.windows(2) {
                let (x0, y0) = seg[0];
                let (x1, y1) = seg[1];
                if (y0 <= scan_y && y1 > scan_y) || (y1 <= scan_y && y0 > scan_y) {
                    let dir = if y1 > y0 { 1 } else { -1 };
                    let t = (scan_y - y0) / (y1 - y0);
                    let ix = x0 + t * (x1 - x0) - (ox as f64);
                    crossings.push((ix, dir));
                }
            }
            if crossings.len() < 2 {
                continue;
            }
            crossings.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

            if even_odd {
                for pair in crossings.chunks_exact(2) {
                    accumulate_span(&mut cov[row_off..row_off + w], w, pair[0].0, pair[1].0, inv_sub);
                }
            } else {
                let mut winding = 0_i32;
                let mut span_start = 0.0_f64;
                for &(ix, dir) in &crossings {
                    let prev = winding;
                    winding += dir;
                    if prev == 0 && winding != 0 {
                        span_start = ix;
                    } else if prev != 0 && winding == 0 {
                        accumulate_span(&mut cov[row_off..row_off + w], w, span_start, ix, inv_sub);
                    }
                }
            }
        }
    }

    cov
}

#[inline]
fn accumulate_span(row: &mut [f32], w: usize, x_left: f64, x_right: f64, weight: f32) {
    let xl = x_left.max(0.0);
    let xr = x_right.min(w as f64);
    if xr <= xl {
        return;
    }
    let i0 = xl.floor() as usize;
    let i1 = xr.floor() as usize;
    if i0 == i1 {
        if i0 < w {
            row[i0] += ((xr - xl) as f32) * weight;
        }
    } else {
        if i0 < w {
            row[i0] += (((i0 + 1) as f64 - xl) as f32) * weight;
        }
        for slot in row.iter_mut().take(i1.min(w)).skip(i0 + 1) {
            *slot += weight;
        }
        if i1 < w {
            let rem = (xr - i1 as f64) as f32;
            if rem > 0.0 {
                row[i1] += rem * weight;
            }
        }
    }
}

/// Rasterize `PsdVectorMask` across window `(ox, oy, w, h)` relative to a `(doc_w, doc_h)` canvas!
/// Supports all 4 Photoshop Pathfinder boolean ops (`Combine`, `Subtract`, `Intersect`, `Exclude`),
/// `initial_fill_all` (`PSD_PATH_FILL_INIT`), and `invert` (`flags & 1`)!
pub fn rasterize_vector_mask_window(
    vmask: &PsdVectorMask,
    doc_w: u32,
    doc_h: u32,
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
) -> Vec<f32> {
    let n = w * h;
    if vmask.disabled {
        return vec![1.0_f32; n];
    }
    let init_val = if vmask.initial_fill_all { 1.0_f32 } else { 0.0_f32 };
    let mut acc = vec![init_val; n];

    for (sp_idx, sp) in vmask.subpaths.iter().enumerate() {
        let poly = subpath_to_pixel_polygon(sp, f64::from(doc_w.max(1)), f64::from(doc_h.max(1)));
        if poly.len() < 3 {
            continue;
        }
        let shape = rasterize_polygon_aa(&poly, ox, oy, w, h, vmask.even_odd);
        for i in 0..n {
            let a = acc[i];
            let b = shape[i].clamp(0.0, 1.0);
            acc[i] = match sp.op {
                VectorPathOp::Combine => a + b - a * b,
                VectorPathOp::Subtract => {
                    if sp_idx == 0 && !vmask.initial_fill_all {
                        // In Photoshop, when the very first subpath is `Subtract` and `initial_fill == 0`, canvas implicitly starts at `1.0`!
                        1.0 - b
                    } else {
                        a * (1.0 - b)
                    }
                }
                VectorPathOp::Intersect => {
                    if sp_idx == 0 && !vmask.initial_fill_all {
                        b
                    } else {
                        a * b
                    }
                }
                VectorPathOp::Exclude => a + b - 2.0 * a * b,
            };
        }
    }

    if vmask.invert {
        for v in &mut acc {
            *v = (1.0 - *v).clamp(0.0, 1.0);
        }
    }
    acc
}

/// Compute tight pixel bounding box `[x, y, w, h]` of a `PsdVectorMask` on a `(doc_w, doc_h)` canvas.
pub fn vector_mask_pixel_bbox(vmask: &PsdVectorMask, doc_w: u32, doc_h: u32) -> [i32; 4] {
    if vmask.disabled || vmask.invert || vmask.initial_fill_all || vmask.subpaths.is_empty() {
        return [0, 0, doc_w.max(1) as i32, doc_h.max(1) as i32];
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for sp in &vmask.subpaths {
        let poly = subpath_to_pixel_polygon(sp, f64::from(doc_w.max(1)), f64::from(doc_h.max(1)));
        for &(px, py) in &poly {
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }
    if !min_x.is_finite() || max_x <= min_x || max_y <= min_y {
        return [0, 0, doc_w.max(1) as i32, doc_h.max(1) as i32];
    }
    let x0 = (min_x.floor() as i32 - 2).clamp(0, doc_w as i32);
    let y0 = (min_y.floor() as i32 - 2).clamp(0, doc_h as i32);
    let x1 = (max_x.ceil() as i32 + 2).clamp(x0 + 1, doc_w.max(1) as i32);
    let y1 = (max_y.ceil() as i32 + 2).clamp(y0 + 1, doc_h.max(1) as i32);
    [x0, y0, x1 - x0, y1 - y0]
}

/// Construct a circular/elliptical `BezierSubpath` using exact 4-arc cubic Bézier kappa (`0.5522847498`).
pub fn bezier_ellipse_subpath(
    cx_norm: f64,
    cy_norm: f64,
    rx_norm: f64,
    ry_norm: f64,
    op: VectorPathOp,
) -> BezierSubpath {
    const K: f64 = 0.552_284_749_830_793_6;
    let kx = rx_norm * K;
    let ky = ry_norm * K;
    let knots = vec![
        BezierKnot {
            in_ctrl: (cx_norm - kx, cy_norm - ry_norm),
            anchor: (cx_norm, cy_norm - ry_norm),
            out_ctrl: (cx_norm + kx, cy_norm - ry_norm),
            linked: true,
        },
        BezierKnot {
            in_ctrl: (cx_norm + rx_norm, cy_norm - ky),
            anchor: (cx_norm + rx_norm, cy_norm),
            out_ctrl: (cx_norm + rx_norm, cy_norm + ky),
            linked: true,
        },
        BezierKnot {
            in_ctrl: (cx_norm + kx, cy_norm + ry_norm),
            anchor: (cx_norm, cy_norm + ry_norm),
            out_ctrl: (cx_norm - kx, cy_norm + ry_norm),
            linked: true,
        },
        BezierKnot {
            in_ctrl: (cx_norm - rx_norm, cy_norm + ky),
            anchor: (cx_norm - rx_norm, cy_norm),
            out_ctrl: (cx_norm - rx_norm, cy_norm - ky),
            linked: true,
        },
    ];
    BezierSubpath {
        closed: true,
        op,
        knots,
    }
}
