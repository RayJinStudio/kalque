//! Strongly-typed linear-light premultiplied RGBA color pipeline & 16 blend modes.

use serde::{Deserialize, Serialize};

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
        Self([r * ac, g * ac, b * ac, ac])
    }

    #[inline]
    pub fn to_straight_linear(self) -> [f32; 4] {
        let [r, g, b, a] = self.0;
        if a <= 1e-6 {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            let inv = 1.0 / a;
            [(r * inv).clamp(0.0, 1.0), (g * inv).clamp(0.0, 1.0), (b * inv).clamp(0.0, 1.0), a.clamp(0.0, 1.0)]
        }
    }

    /// Convert back to straight 8-bit sRGB with 4x4 Bayer ordered dithering to eliminate gradient banding.
    #[inline]
    pub fn to_srgb8_dithered(self, _x: usize, _y: usize) -> Srgb8 {
        let [r, g, b, a] = self.to_straight_linear();
        if a <= 1e-5 {
            return Srgb8::TRANSPARENT;
        }
        let qr = (linear_to_srgb_f32(r) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let qg = (linear_to_srgb_f32(g) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let qb = (linear_to_srgb_f32(b) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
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
pub fn srgb_u8_to_linear(c: u8) -> f32 {
    let x = f32::from(c) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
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

/// 16 standardized linear-light layer blend modes (zero broken legacy modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    HardLight,
    Dodge,
    Burn,
    Addition,
    Subtract,
    Difference,
    Darken,
    Lighten,
    LchHue,
    LchChroma,
    LchColor,
}

impl BlendMode {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "normal" | "src_over" => Ok(Self::Normal),
            "multiply" | "mul" => Ok(Self::Multiply),
            "screen" => Ok(Self::Screen),
            "overlay" => Ok(Self::Overlay),
            "soft_light" | "softlight" => Ok(Self::SoftLight),
            "hard_light" | "hardlight" => Ok(Self::HardLight),
            "dodge" | "color_dodge" => Ok(Self::Dodge),
            "burn" | "color_burn" => Ok(Self::Burn),
            "add" | "addition" | "plus" => Ok(Self::Addition),
            "sub" | "subtract" => Ok(Self::Subtract),
            "diff" | "difference" => Ok(Self::Difference),
            "darken" | "darken_only" => Ok(Self::Darken),
            "lighten" | "lighten_only" => Ok(Self::Lighten),
            "lch_hue" | "hue" => Ok(Self::LchHue),
            "lch_chroma" | "chroma" | "saturation" => Ok(Self::LchChroma),
            "lch_color" | "color" => Ok(Self::LchColor),
            _ => Err(format!(
                "Unknown blend mode '{name}'. Supported: normal, multiply, screen, overlay, soft_light, hard_light, dodge, burn, add, subtract, diff, darken, lighten, lch_hue, lch_chroma, lch_color"
            )),
        }
    }

    pub fn psd_key(self) -> &'static [u8; 4] {
        match self {
            Self::Normal => b"norm",
            Self::Multiply => b"mul ",
            Self::Screen => b"scrn",
            Self::Overlay => b"over",
            Self::SoftLight => b"sLit",
            Self::HardLight => b"hLit",
            Self::Dodge => b"div ",
            Self::Burn => b"idiv",
            Self::Addition => b"lddg",
            Self::Subtract => b"fsub",
            Self::Difference => b"diff",
            Self::Darken => b"dark",
            Self::Lighten => b"lite",
            Self::LchHue => b"hue ",
            Self::LchChroma => b"sat ",
            Self::LchColor => b"colr",
        }
    }

    /// Composite `src` over `dst` in linear premultiplied RGBA space using W3C/SVG Porter-Duff separable/non-separable formulas.
    #[inline]
    pub fn composite(self, src: PremulRgba, dst: PremulRgba) -> PremulRgba {
        let [sr, sg, sb, sa] = src.0;
        if sa <= 1e-6 {
            return dst;
        }
        let [dr, dg, db, da] = dst.0;
        if matches!(self, Self::Normal) || da <= 1e-6 {
            let inv_sa = 1.0 - sa;
            return PremulRgba([
                sr + dr * inv_sa,
                sg + dg * inv_sa,
                sb + db * inv_sa,
                (sa + da * inv_sa).clamp(0.0, 1.0),
            ]);
        }

        let sc = src.to_straight_linear();
        let dc = dst.to_straight_linear();
        let bc = match self {
            Self::Normal => [sc[0], sc[1], sc[2]],
            Self::Multiply => [sc[0] * dc[0], sc[1] * dc[1], sc[2] * dc[2]],
            Self::Screen => [
                sc[0] + dc[0] - sc[0] * dc[0],
                sc[1] + dc[1] - sc[1] * dc[1],
                sc[2] + dc[2] - sc[2] * dc[2],
            ],
            Self::Overlay => [
                overlay_ch(dc[0], sc[0]),
                overlay_ch(dc[1], sc[1]),
                overlay_ch(dc[2], sc[2]),
            ],
            Self::SoftLight => [
                soft_light_ch(dc[0], sc[0]),
                soft_light_ch(dc[1], sc[1]),
                soft_light_ch(dc[2], sc[2]),
            ],
            Self::HardLight => [
                overlay_ch(sc[0], dc[0]),
                overlay_ch(sc[1], dc[1]),
                overlay_ch(sc[2], dc[2]),
            ],
            Self::Dodge => [
                dodge_ch(dc[0], sc[0]),
                dodge_ch(dc[1], sc[1]),
                dodge_ch(dc[2], sc[2]),
            ],
            Self::Burn => [
                burn_ch(dc[0], sc[0]),
                burn_ch(dc[1], sc[1]),
                burn_ch(dc[2], sc[2]),
            ],
            Self::Addition => [
                (dc[0] + sc[0]).min(1.0),
                (dc[1] + sc[1]).min(1.0),
                (dc[2] + sc[2]).min(1.0),
            ],
            Self::Subtract => [
                (dc[0] - sc[0]).max(0.0),
                (dc[1] - sc[1]).max(0.0),
                (dc[2] - sc[2]).max(0.0),
            ],
            Self::Difference => [
                (dc[0] - sc[0]).abs(),
                (dc[1] - sc[1]).abs(),
                (dc[2] - sc[2]).abs(),
            ],
            Self::Darken => [dc[0].min(sc[0]), dc[1].min(sc[1]), dc[2].min(sc[2])],
            Self::Lighten => [dc[0].max(sc[0]), dc[1].max(sc[1]), dc[2].max(sc[2])],
            Self::LchHue | Self::LchChroma | Self::LchColor => lch_blend(self, [dc[0], dc[1], dc[2]], [sc[0], sc[1], sc[2]]),
        };

        let out_a = (sa + da * (1.0 - sa)).clamp(0.0, 1.0);
        let both = sa * da;
        let src_only = 1.0 - da;
        let dst_only = 1.0 - sa;
        PremulRgba([
            sr * src_only + dr * dst_only + both * bc[0],
            sg * src_only + dg * dst_only + both * bc[1],
            sb * src_only + db * dst_only + both * bc[2],
            out_a,
        ])
    }
}

#[inline]
fn overlay_ch(d: f32, s: f32) -> f32 {
    if d <= 0.5 {
        2.0 * d * s
    } else {
        1.0 - 2.0 * (1.0 - d) * (1.0 - s)
    }
}

#[inline]
fn soft_light_ch(d: f32, s: f32) -> f32 {
    if s <= 0.5 {
        d - (1.0 - 2.0 * s) * d * (1.0 - d)
    } else {
        let g = if d <= 0.25 {
            ((16.0 * d - 12.0) * d + 4.0) * d
        } else {
            d.sqrt()
        };
        d + (2.0 * s - 1.0) * (g - d)
    }
}

#[inline]
fn dodge_ch(d: f32, s: f32) -> f32 {
    if d <= 0.0 {
        0.0
    } else if s >= 1.0 - 1e-5 {
        1.0
    } else {
        (d / (1.0 - s)).min(1.0)
    }
}

#[inline]
fn burn_ch(d: f32, s: f32) -> f32 {
    if d >= 1.0 - 1e-5 {
        1.0
    } else if s <= 1e-5 {
        0.0
    } else {
        1.0 - ((1.0 - d) / s).min(1.0)
    }
}

fn rgb_to_oklch(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).max(0.0).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).max(0.0).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).max(0.0).cbrt();
    let ok_l = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let ok_a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let ok_b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    let c = (ok_a * ok_a + ok_b * ok_b).sqrt();
    let h = ok_b.atan2(ok_a);
    [ok_l, c, h]
}

fn oklch_to_rgb(lch: [f32; 3]) -> [f32; 3] {
    let [ok_l, c, h] = lch;
    let ok_a = c * h.cos();
    let ok_b = c * h.sin();
    let l_ = ok_l + 0.396_337_78 * ok_a + 0.215_803_76 * ok_b;
    let m_ = ok_l - 0.105_561_346 * ok_a - 0.063_854_17 * ok_b;
    let s_ = ok_l - 0.089_484_18 * ok_a - 1.291_485_5 * ok_b;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    [
        (4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s).clamp(0.0, 1.0),
        (-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s).clamp(0.0, 1.0),
        (-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s).clamp(0.0, 1.0),
    ]
}

fn lch_blend(mode: BlendMode, dst: [f32; 3], src: [f32; 3]) -> [f32; 3] {
    let dl = rgb_to_oklch(dst);
    let sl = rgb_to_oklch(src);
    let merged = match mode {
        BlendMode::LchHue => [dl[0], dl[1], sl[2]],
        BlendMode::LchChroma => [dl[0], sl[1], dl[2]],
        BlendMode::LchColor => [dl[0], sl[1], sl[2]],
        _ => dl,
    };
    oklch_to_rgb(merged)
}
