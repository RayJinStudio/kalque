//! 1:1 port of GIMP `app/operations/gimpoperationoffset.c` & GEGL `gegl:displace`:
//! Seamless wrap-around / background-fill / clamp tile offset (`apply_offset`) and
//! Cartesian / Polar bilinear displacement mapping (`apply_displace`).

use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::PremulRgba;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OffsetEdgeMode {
    Wrap,
    Transparent,
    Color(PremulRgba),
    Clamp,
}

impl OffsetEdgeMode {
    pub fn parse(s: &str, fill: Option<PremulRgba>) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "wrap" | "repeat" | "tile" => Ok(Self::Wrap),
            "transparent" | "none" | "clear" => Ok(Self::Transparent),
            "color" | "bg" | "fill" => Ok(Self::Color(fill.unwrap_or(PremulRgba::TRANSPARENT))),
            "clamp" | "smear" | "edge" => Ok(Self::Clamp),
            _ => Err(format!(
                "Unknown edge mode '{s}', expected wrap|transparent|color|clamp"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplaceMode {
    Cartesian,
    Polar,
}

impl DisplaceMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cartesian" | "xy" | "rect" => Ok(Self::Cartesian),
            "polar" | "pinch_whirl" | "radial" => Ok(Self::Polar),
            _ => Err(format!(
                "Unknown displace mode '{s}', expected cartesian|polar"
            )),
        }
    }
}

/// Exact 1:1 port of `gimp:offset` (`gimpoperationoffset.c`):
/// Shifts pixels by `(dx, dy)` with wrap-around modulo tiling, clamp smearing, or fill color.
pub fn apply_offset(src: &TileSurface, dx: i32, dy: i32, mode: OffsetEdgeMode) -> TileSurface {
    let w = src.width as i32;
    let h = src.height as i32;
    if w <= 0 || h <= 0 || (dx == 0 && dy == 0 && matches!(mode, OffsetEdgeMode::Wrap | OffsetEdgeMode::Clamp)) {
        return src.clone();
    }

    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..h {
        let sy = y - dy;
        for x in 0..w {
            let sx = x - dx;
            let px = match mode {
                OffsetEdgeMode::Wrap => src.get(sx.rem_euclid(w), sy.rem_euclid(h)),
                OffsetEdgeMode::Clamp => src.get(sx.clamp(0, w - 1), sy.clamp(0, h - 1)),
                OffsetEdgeMode::Transparent => {
                    if sx >= 0 && sy >= 0 && sx < w && sy < h {
                        src.get(sx, sy)
                    } else {
                        PremulRgba::TRANSPARENT
                    }
                }
                OffsetEdgeMode::Color(fill) => {
                    if sx >= 0 && sy >= 0 && sx < w && sy < h {
                        src.get(sx, sy)
                    } else {
                        fill
                    }
                }
            };
            if px.0[3] > 1e-6 {
                out.set(x, y, px);
            }
        }
    }
    out
}

/// Bilinear sampler on `TileSurface` honoring `OffsetEdgeMode` (`Wrap`, `Clamp`, `Transparent`, `Color`).
#[inline]
fn sample_with_edge(src: &TileSurface, fx: f32, fy: f32, edge: OffsetEdgeMode) -> PremulRgba {
    let w = src.width as f32;
    let h = src.height as f32;
    if w < 1.0 || h < 1.0 {
        return PremulRgba::TRANSPARENT;
    }
    match edge {
        OffsetEdgeMode::Clamp => src.sample_bilinear(fx.clamp(0.5, w - 0.5), fy.clamp(0.5, h - 0.5)),
        OffsetEdgeMode::Transparent | OffsetEdgeMode::Color(_) => {
            let fallback = match edge {
                OffsetEdgeMode::Color(c) => c,
                _ => PremulRgba::TRANSPARENT,
            };
            if fx < 0.0 || fy < 0.0 || fx > w || fy > h {
                fallback
            } else {
                src.sample_bilinear(fx, fy)
            }
        }
        OffsetEdgeMode::Wrap => {
            let wi = src.width as i32;
            let hi = src.height as i32;
            let x = fx - 0.5;
            let y = fy - 0.5;
            let x0 = x.floor() as i32;
            let y0 = y.floor() as i32;
            let tx = x - x0 as f32;
            let ty = y - y0 as f32;
            let p00 = src.get(x0.rem_euclid(wi), y0.rem_euclid(hi));
            let p10 = src.get((x0 + 1).rem_euclid(wi), y0.rem_euclid(hi));
            let p01 = src.get(x0.rem_euclid(wi), (y0 + 1).rem_euclid(hi));
            let p11 = src.get((x0 + 1).rem_euclid(wi), (y0 + 1).rem_euclid(hi));
            p00.lerp(p10, tx).lerp(p01.lerp(p11, tx), ty)
        }
    }
}

/// Port of GEGL `gegl:displace`:
/// Warps `src` using `map`'s Red channel for X/Radial displacement and Green channel for Y/Angular displacement
/// centered around `center` (`0.5` default -> `[-amount, +amount]`).
pub fn apply_displace(
    src: &TileSurface,
    map: &TileSurface,
    amount_x: f32,
    amount_y: f32,
    mode: DisplaceMode,
    edge: OffsetEdgeMode,
    center: f32,
) -> TileSurface {
    let w = src.width;
    let h = src.height;
    if w == 0 || h == 0 || map.width == 0 || map.height == 0 {
        return src.clone();
    }
    let scale_mx = map.width as f32 / w as f32;
    let scale_my = map.height as f32 / h as f32;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let ctr = center.clamp(0.0, 1.0);

    let mut out = TileSurface::new(w, h);
    for y in 0..h as i32 {
        let fy = y as f32 + 0.5;
        let my = fy * scale_my;
        for x in 0..w as i32 {
            let fx = x as f32 + 0.5;
            let mx = fx * scale_mx;
            let m_px = map.sample_bilinear(mx, my);
            let [mr, mg, _mb, ma] = m_px.to_perceptual_srgba();

            let (sx, sy) = match mode {
                DisplaceMode::Cartesian => {
                    let dx = (mr - ctr) * 2.0 * amount_x * ma;
                    let dy = (mg - ctr) * 2.0 * amount_y * ma;
                    (fx + dx, fy + dy)
                }
                DisplaceMode::Polar => {
                    let rx = fx - cx;
                    let ry = fy - cy;
                    let r = rx.hypot(ry);
                    let theta = ry.atan2(rx);
                    let dr = (mr - ctr) * 2.0 * amount_x * ma;
                    let d_ang = ((mg - ctr) * 2.0 * amount_y * ma).to_radians();
                    let nr = (r + dr).max(0.0);
                    let nt = theta + d_ang;
                    (cx + nr * nt.cos(), cy + nr * nt.sin())
                }
            };

            let sampled = sample_with_edge(src, sx, sy, edge);
            if sampled.0[3] > 1e-6 {
                out.set(x, y, sampled);
            }
        }
    }
    out
}
