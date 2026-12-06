//! 1:1 port of GIMP / `babl` color space conversions (`Srgb8`, linear premultiplied `PremulRgba`,
//! perceptual sRGB transfer functions, HSL, WCAG 2.1 contrast, and Bradford D65->D50 CIE 1976 L*a*b* / LCH).

use crate::app::core::gimpbuffer::{TileSurface, TILE_SIZE};
use serde::{Deserialize, Serialize};
use super::gimp_layer_modes::BlendMode;

pub(crate) const EPSILON: f32 = 1e-6;
pub(crate) const SAFE_DIV_MAX: f32 = 1.0 / EPSILON;

/// Straight sRGB 8-bit color (`#rrggbbaa`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Srgb8(pub [u8; 4]);

/// Linear-light premultiplied RGBA color (`r, g, b <= a` for standard dynamic range).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PremulRgba(pub [f32; 4]);

impl Srgb8 {
    pub const TRANSPARENT: Self = Self([0, 0, 0, 0]);
    pub const BLACK: Self = Self([0, 0, 0, 255]);
    pub const WHITE: Self = Self([255, 255, 255, 255]);

    /// Parse CSS/Hex colors: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or named basics.
    pub fn parse(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "transparent" | "none" => return Ok(Self::TRANSPARENT),
            "black" => return Ok(Self::BLACK),
            "white" => return Ok(Self::WHITE),
            "red" => return Ok(Self([239, 68, 68, 255])),
            "green" => return Ok(Self([34, 197, 94, 255])),
            "blue" => return Ok(Self([59, 130, 246, 255])),
            _ => {}
        }
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        let parse_byte = |slice: &str| -> Result<u8, String> {
            u8::from_str_radix(slice, 16).map_err(|_| format!("Invalid hex color '{s}'"))
        };
        match hex.len() {
            3 => {
                let r = parse_byte(&hex[0..1])? * 17;
                let g = parse_byte(&hex[1..2])? * 17;
                let b = parse_byte(&hex[2..3])? * 17;
                Ok(Self([r, g, b, 255]))
            }
            4 => {
                let r = parse_byte(&hex[0..1])? * 17;
                let g = parse_byte(&hex[1..2])? * 17;
                let b = parse_byte(&hex[2..3])? * 17;
                let a = parse_byte(&hex[3..4])? * 17;
                Ok(Self([r, g, b, a]))
            }
            6 => {
                let r = parse_byte(&hex[0..2])?;
                let g = parse_byte(&hex[2..4])?;
                let b = parse_byte(&hex[4..6])?;
                Ok(Self([r, g, b, 255]))
            }
            8 => {
                let r = parse_byte(&hex[0..2])?;
                let g = parse_byte(&hex[2..4])?;
                let b = parse_byte(&hex[4..6])?;
                let a = parse_byte(&hex[6..8])?;
                Ok(Self([r, g, b, a]))
            }
            _ => Err(format!("Unsupported color format '{s}', expected #RRGGBB or #RRGGBBAA")),
        }
    }

    #[inline]
    pub fn to_premul_linear(self) -> PremulRgba {
        let [r, g, b, a] = self.0;
        if a == 0 {
            return PremulRgba::TRANSPARENT;
        }
        let af = f32::from(a) / 255.0;
        PremulRgba([
            srgb_u8_to_linear(r) * af,
            srgb_u8_to_linear(g) * af,
            srgb_u8_to_linear(b) * af,
            af,
        ])
    }
}

impl PremulRgba {
    pub const TRANSPARENT: Self = Self([0.0, 0.0, 0.0, 0.0]);

    #[inline]
    pub fn from_straight_linear(r: f32, g: f32, b: f32, a: f32) -> Self {
        let ac = a.clamp(0.0, 1.0);
        Self([
            r.clamp(0.0, 1.0) * ac,
            g.clamp(0.0, 1.0) * ac,
            b.clamp(0.0, 1.0) * ac,
            ac,
        ])
    }

    #[inline]
    pub fn from_perceptual_srgba(r_p: f32, g_p: f32, b_p: f32, a: f32) -> Self {
        Self::from_straight_linear(
            srgb_f32_to_linear(r_p),
            srgb_f32_to_linear(g_p),
            srgb_f32_to_linear(b_p),
            a,
        )
    }

    #[inline]
    pub fn to_straight_linear(self) -> [f32; 4] {
        let [r, g, b, a] = self.0;
        if a <= EPSILON {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            let inv = 1.0 / a;
            [
                (r * inv).clamp(0.0, 1.0),
                (g * inv).clamp(0.0, 1.0),
                (b * inv).clamp(0.0, 1.0),
                a.clamp(0.0, 1.0),
            ]
        }
    }

    /// Convert to straight perceptual sRGB (`R'G'B'A float` in `[0, 1]`), matching GIMP's `babl_format("R'G'B'A float")`.
    #[inline]
    pub fn to_perceptual_srgba(self) -> [f32; 4] {
        let [r, g, b, a] = self.to_straight_linear();
        [
            linear_to_srgb_f32(r),
            linear_to_srgb_f32(g),
            linear_to_srgb_f32(b),
            a,
        ]
    }

    #[inline]
    pub fn to_srgb8_dithered(self, _x: usize, _y: usize) -> Srgb8 {
        let [r_p, g_p, b_p, a] = self.to_perceptual_srgba();
        if a <= 1e-5 {
            return Srgb8::TRANSPARENT;
        }
        let qr = (r_p * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let qg = (g_p * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let qb = (b_p * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let qa = (a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        Srgb8([qr, qg, qb, qa])
    }

    /// WCAG 2.1 relative luminance (assuming composited opaque or straight RGB).
    #[inline]
    pub fn relative_luminance(self) -> f32 {
        let [r, g, b, _] = self.to_straight_linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[inline]
    pub fn scale_alpha(self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self([self.0[0] * f, self.0[1] * f, self.0[2] * f, self.0[3] * f])
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let u = 1.0 - t;
        Self([
            self.0[0] * u + other.0[0] * t,
            self.0[1] * u + other.0[1] * t,
            self.0[2] * u + other.0[2] * t,
            self.0[3] * u + other.0[3] * t,
        ])
    }
}

#[inline]
pub fn wcag_contrast_ratio(lum_a: f32, lum_b: f32) -> f32 {
    let hi = lum_a.max(lum_b).clamp(0.0, 1.0);
    let lo = lum_a.min(lum_b).clamp(0.0, 1.0);
    (hi + 0.05) / (lo + 0.05)
}

#[inline]
pub fn srgb_f32_to_linear(c: f32) -> f32 {
    if c <= 0.0 {
        if c == 0.0 {
            0.0
        } else {
            -srgb_f32_to_linear_pos(-c)
        }
    } else {
        srgb_f32_to_linear_pos(c)
    }
}

#[inline]
fn srgb_f32_to_linear_pos(x: f32) -> f32 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn srgb_u8_to_linear(c: u8) -> f32 {
    srgb_f32_to_linear_pos(f32::from(c) / 255.0)
}

#[inline]
pub fn linear_to_srgb_f32(x: f32) -> f32 {
    let c = x.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
pub(crate) fn linear_to_srgb_unclamped(x: f32) -> f32 {
    if x < 0.0 {
        -linear_to_srgb_pos(-x)
    } else {
        linear_to_srgb_pos(x)
    }
}

#[inline]
fn linear_to_srgb_pos(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}


// ============================================================================
// CIE 1976 L*a*b* (D50 PCS via Bradford D65->D50 matrix, matching babl/GIMP)
// ============================================================================

const D50_X: f32 = 0.964_220;
const D50_Y: f32 = 1.000_000;
const D50_Z: f32 = 0.825_210;
const LAB_EPSILON: f32 = 216.0 / 24_389.0;
const LAB_KAPPA: f32 = 24_389.0 / 27.0;

#[inline]
fn lab_f(t: f32) -> f32 {
    if t > LAB_EPSILON {
        t.cbrt()
    } else {
        (LAB_KAPPA * t + 16.0) / 116.0
    }
}

#[inline]
fn lab_f_inv(ft: f32) -> f32 {
    let ft3 = ft * ft * ft;
    if ft3 > LAB_EPSILON {
        ft3
    } else {
        (116.0 * ft - 16.0) / LAB_KAPPA
    }
}

pub fn linear_rgb_to_cielab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let x = 0.436_074_7 * r + 0.385_064_9 * g + 0.143_080_4 * b;
    let y = 0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b;
    let z = 0.013_932_2 * r + 0.097_104_5 * g + 0.714_173_3 * b;
    let fx = lab_f(x / D50_X);
    let fy = lab_f(y / D50_Y);
    let fz = lab_f(z / D50_Z);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

pub fn cielab_to_linear_rgb(lab: [f32; 3]) -> [f32; 3] {
    let [l, a, b] = lab;
    let fy = (l + 16.0) / 116.0;
    let fx = a / 500.0 + fy;
    let fz = fy - b / 200.0;
    let x = D50_X * lab_f_inv(fx);
    let y = D50_Y * lab_f_inv(fy);
    let z = D50_Z * lab_f_inv(fz);
    [
        3.133_856_1 * x - 1.616_866_7 * y - 0.490_614_6 * z,
        -0.978_768_4 * x + 1.916_141_5 * y + 0.033_454_0 * z,
        0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z,
    ]
}

/// Exact `gimp_operation_layer_mode_blend_lch_{hue,chroma,color,lightness}` (`gimpoperationlayermode-blend.c` lines 636–767).
pub(crate) fn cie_lch_blend(mode: BlendMode, in_lin: [f32; 3], layer_lin: [f32; 3]) -> [f32; 3] {
    let d_lab = linear_rgb_to_cielab(in_lin);
    let s_lab = linear_rgb_to_cielab(layer_lin);
    let out_lab = match mode {
        BlendMode::LchChroma => {
            let c1 = d_lab[1].hypot(d_lab[2]);
            if c1 > EPSILON {
                let c2 = s_lab[1].hypot(s_lab[2]);
                [d_lab[0], c2 * d_lab[1] / c1, c2 * d_lab[2] / c1]
            } else {
                d_lab
            }
        }
        BlendMode::LchHue => {
            let c2 = s_lab[1].hypot(s_lab[2]);
            if c2 > EPSILON {
                let c1 = d_lab[1].hypot(d_lab[2]);
                [d_lab[0], c1 * s_lab[1] / c2, c1 * s_lab[2] / c2]
            } else {
                d_lab
            }
        }
        BlendMode::LchColor => [d_lab[0], s_lab[1], s_lab[2]],
        BlendMode::LchLightness => [s_lab[0], d_lab[1], d_lab[2]],
        _ => d_lab,
    };
    cielab_to_linear_rgb(out_lab)
}

pub(crate) fn rgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let l = (max_c + min_c) * 0.5;
    let d = max_c - min_c;
    if d <= 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 {
        d / (2.0 - max_c - min_c).max(1e-6)
    } else {
        d / (max_c + min_c).max(1e-6)
    };
    let h = if (max_c - r).abs() < 1e-6 {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if (max_c - g).abs() < 1e-6 {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)]
}

#[inline]
pub(crate) fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= 1e-6 {
        return [l, l, l];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0)]
}

pub(crate) fn map_perceptual_srgb<F: Fn([f32; 3]) -> [f32; 3]>(src: &TileSurface, f: F) -> TileSurface {
    let mut out = TileSurface::new(src.width, src.height);
    for ty in 0..src.tiles_y {
        for tx in 0..src.tiles_x {
            let bx = (tx * TILE_SIZE) as i32;
            let by = (ty * TILE_SIZE) as i32;
            let w_lim = (src.width as i32 - bx).min(TILE_SIZE as i32);
            let h_lim = (src.height as i32 - by).min(TILE_SIZE as i32);
            for ly in 0..h_lim {
                for lx in 0..w_lim {
                    let px = src.get(bx + lx, by + ly);
                    if px.0[3] <= 1e-6 {
                        continue;
                    }
                    let [r, g, b, a] = px.to_perceptual_srgba();
                    let [nr, ng, nb] = f([r, g, b]);
                    out.set(bx + lx, by + ly, PremulRgba::from_perceptual_srgba(nr, ng, nb, a));
                }
            }
        }
    }
    out
}
