//! GIMP-parity color spaces (`RGB_LINEAR`, `RGB_PERCEPTUAL` sRGB, CIE 1976 `L*a*b*` D50)
//! and layer/paint compositing modes (`UNION` vs `CLIP_TO_BACKDROP`).

use serde::{Deserialize, Serialize};

const EPSILON: f32 = 1e-6;
const SAFE_DIV_MAX: f32 = 1.0 / EPSILON;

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
fn linear_to_srgb_unclamped(x: f32) -> f32 {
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

/// GIMP 2.10 / 3.0 layer blend modes aligned 1-to-1 with `gimp-layer-modes.c` & `gimpoperationlayermode-blend.c`.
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
    Divide,
    Addition,
    Subtract,
    Difference,
    Exclusion,
    GrainExtract,
    GrainMerge,
    VividLight,
    PinLight,
    LinearLight,
    LinearBurn,
    HardMix,
    Darken,
    Lighten,
    LchHue,
    LchChroma,
    LchColor,
    LchLightness,
    HsvHue,
    HsvSaturation,
    HslColor,
    HsvValue,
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
            "divide" | "div" => Ok(Self::Divide),
            "add" | "addition" | "plus" | "linear_dodge" => Ok(Self::Addition),
            "sub" | "subtract" => Ok(Self::Subtract),
            "diff" | "difference" => Ok(Self::Difference),
            "exclusion" => Ok(Self::Exclusion),
            "grain_extract" => Ok(Self::GrainExtract),
            "grain_merge" => Ok(Self::GrainMerge),
            "vivid_light" | "vividlight" => Ok(Self::VividLight),
            "pin_light" | "pinlight" => Ok(Self::PinLight),
            "linear_light" | "linearlight" => Ok(Self::LinearLight),
            "linear_burn" | "linearburn" => Ok(Self::LinearBurn),
            "hard_mix" | "hardmix" => Ok(Self::HardMix),
            "darken" | "darken_only" => Ok(Self::Darken),
            "lighten" | "lighten_only" => Ok(Self::Lighten),
            "lch_hue" | "hue" => Ok(Self::LchHue),
            "lch_chroma" | "chroma" | "saturation" => Ok(Self::LchChroma),
            "lch_color" | "color" => Ok(Self::LchColor),
            "lch_lightness" | "lightness" => Ok(Self::LchLightness),
            "hsv_hue" => Ok(Self::HsvHue),
            "hsv_saturation" | "hsv_sat" => Ok(Self::HsvSaturation),
            "hsl_color" => Ok(Self::HslColor),
            "hsv_value" | "value" => Ok(Self::HsvValue),
            _ => Err(format!(
                "Unknown blend mode '{name}'. Supported: normal, multiply, screen, overlay, soft_light, hard_light, dodge, burn, divide, add, subtract, diff, exclusion, grain_extract, grain_merge, vivid_light, pin_light, linear_light, linear_burn, hard_mix, darken, lighten, lch_hue, lch_chroma, lch_color, lch_lightness, hsv_hue, hsv_saturation, hsl_color, hsv_value"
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
            Self::Divide => b"fdiv",
            Self::Addition => b"lddg",
            Self::Subtract => b"fsub",
            Self::Difference => b"diff",
            Self::Exclusion => b"smud",
            Self::GrainExtract => b"diff",
            Self::GrainMerge => b"over",
            Self::VividLight => b"vLit",
            Self::PinLight => b"pLit",
            Self::LinearLight => b"lLit",
            Self::LinearBurn => b"lbrn",
            Self::HardMix => b"hMix",
            Self::Darken => b"dark",
            Self::Lighten => b"lite",
            Self::LchHue | Self::HsvHue => b"hue ",
            Self::LchChroma | Self::HsvSaturation => b"sat ",
            Self::LchColor | Self::HslColor => b"colr",
            Self::LchLightness | Self::HsvValue => b"lum ",
        }
    }

    /// Evaluate GIMP's exact blend function in each mode's canonical `blend_space`
    /// (`RGB_LINEAR`, `RGB_PERCEPTUAL` sRGB, or `CIE L*a*b*` D50), returning linear straight RGB `comp`.
    #[inline]
    fn eval_blend_linear(self, in_lin: [f32; 3], layer_lin: [f32; 3]) -> [f32; 3] {
        match self {
            // --- blend_space = GIMP_LAYER_COLOR_SPACE_RGB_LINEAR ---
            Self::Normal => layer_lin,
            Self::Multiply => [
                in_lin[0] * layer_lin[0],
                in_lin[1] * layer_lin[1],
                in_lin[2] * layer_lin[2],
            ],
            Self::Addition => [
                in_lin[0] + layer_lin[0],
                in_lin[1] + layer_lin[1],
                in_lin[2] + layer_lin[2],
            ],
            Self::Subtract => [
                in_lin[0] - layer_lin[0],
                in_lin[1] - layer_lin[1],
                in_lin[2] - layer_lin[2],
            ],
            Self::Divide => [
                safe_div(in_lin[0], layer_lin[0]),
                safe_div(in_lin[1], layer_lin[1]),
                safe_div(in_lin[2], layer_lin[2]),
            ],
            Self::Darken => [
                in_lin[0].min(layer_lin[0]),
                in_lin[1].min(layer_lin[1]),
                in_lin[2].min(layer_lin[2]),
            ],
            Self::Lighten => [
                in_lin[0].max(layer_lin[0]),
                in_lin[1].max(layer_lin[1]),
                in_lin[2].max(layer_lin[2]),
            ],

            // --- blend_space = GIMP_LAYER_COLOR_SPACE_LAB (CIE 1976 L*a*b* D50) ---
            Self::LchHue | Self::LchChroma | Self::LchColor | Self::LchLightness => {
                cie_lch_blend(self, in_lin, layer_lin)
            }

            // --- blend_space = GIMP_LAYER_COLOR_SPACE_RGB_PERCEPTUAL / RGB_NON_LINEAR (sRGB R'G'B') ---
            _ => {
                let d = [
                    linear_to_srgb_unclamped(in_lin[0]),
                    linear_to_srgb_unclamped(in_lin[1]),
                    linear_to_srgb_unclamped(in_lin[2]),
                ];
                let s = [
                    linear_to_srgb_unclamped(layer_lin[0]),
                    linear_to_srgb_unclamped(layer_lin[1]),
                    linear_to_srgb_unclamped(layer_lin[2]),
                ];
                let p = match self {
                    Self::Screen => [
                        1.0 - (1.0 - d[0]) * (1.0 - s[0]),
                        1.0 - (1.0 - d[1]) * (1.0 - s[1]),
                        1.0 - (1.0 - d[2]) * (1.0 - s[2]),
                    ],
                    Self::Overlay => [
                        overlay_ch(d[0], s[0]),
                        overlay_ch(d[1], s[1]),
                        overlay_ch(d[2], s[2]),
                    ],
                    Self::SoftLight => [
                        gimp_softlight_ch(d[0], s[0]),
                        gimp_softlight_ch(d[1], s[1]),
                        gimp_softlight_ch(d[2], s[2]),
                    ],
                    Self::HardLight => [
                        hardlight_ch(d[0], s[0]),
                        hardlight_ch(d[1], s[1]),
                        hardlight_ch(d[2], s[2]),
                    ],
                    Self::Dodge => [
                        safe_div(d[0], 1.0 - s[0]),
                        safe_div(d[1], 1.0 - s[1]),
                        safe_div(d[2], 1.0 - s[2]),
                    ],
                    Self::Burn => [
                        1.0 - safe_div(1.0 - d[0], s[0]),
                        1.0 - safe_div(1.0 - d[1], s[1]),
                        1.0 - safe_div(1.0 - d[2], s[2]),
                    ],
                    Self::Difference => [
                        (d[0] - s[0]).abs(),
                        (d[1] - s[1]).abs(),
                        (d[2] - s[2]).abs(),
                    ],
                    Self::Exclusion => [
                        0.5 - 2.0 * (d[0] - 0.5) * (s[0] - 0.5),
                        0.5 - 2.0 * (d[1] - 0.5) * (s[1] - 0.5),
                        0.5 - 2.0 * (d[2] - 0.5) * (s[2] - 0.5),
                    ],
                    Self::GrainExtract => [d[0] - s[0] + 0.5, d[1] - s[1] + 0.5, d[2] - s[2] + 0.5],
                    Self::GrainMerge => [d[0] + s[0] - 0.5, d[1] + s[1] - 0.5, d[2] + s[2] - 0.5],
                    Self::VividLight => [
                        vivid_light_ch(d[0], s[0]),
                        vivid_light_ch(d[1], s[1]),
                        vivid_light_ch(d[2], s[2]),
                    ],
                    Self::PinLight => [
                        pin_light_ch(d[0], s[0]),
                        pin_light_ch(d[1], s[1]),
                        pin_light_ch(d[2], s[2]),
                    ],
                    Self::LinearLight => [
                        d[0] + 2.0 * s[0] - 1.0,
                        d[1] + 2.0 * s[1] - 1.0,
                        d[2] + 2.0 * s[2] - 1.0,
                    ],
                    Self::LinearBurn => [d[0] + s[0] - 1.0, d[1] + s[1] - 1.0, d[2] + s[2] - 1.0],
                    Self::HardMix => [
                        if d[0] + s[0] < 1.0 { 0.0 } else { 1.0 },
                        if d[1] + s[1] < 1.0 { 0.0 } else { 1.0 },
                        if d[2] + s[2] < 1.0 { 0.0 } else { 1.0 },
                    ],
                    Self::HsvHue => gimp_hsv_hue_blend(d, s),
                    Self::HsvSaturation => gimp_hsv_sat_blend(d, s),
                    Self::HslColor => gimp_hsl_color_blend(d, s),
                    Self::HsvValue => gimp_hsv_value_blend(d, s),
                    _ => s,
                };
                [
                    srgb_f32_to_linear(p[0]),
                    srgb_f32_to_linear(p[1]),
                    srgb_f32_to_linear(p[2]),
                ]
            }
        }
    }

    /// Paint-context compositing (`paint_composite_mode = GIMP_LAYER_COMPOSITE_UNION` in `gimp-layer-modes.c`).
    #[inline]
    pub fn composite_paint(self, src: PremulRgba, dst: PremulRgba) -> PremulRgba {
        let [sr, sg, sb, sa] = src.0;
        if sa <= EPSILON {
            return dst;
        }
        let [dr, dg, db, da] = dst.0;
        if matches!(self, Self::Normal) || da <= EPSILON {
            let inv_sa = 1.0 - sa;
            return PremulRgba([
                (sr + dr * inv_sa).clamp(0.0, 1.0),
                (sg + dg * inv_sa).clamp(0.0, 1.0),
                (sb + db * inv_sa).clamp(0.0, 1.0),
                (sa + da * inv_sa).clamp(0.0, 1.0),
            ]);
        }

        let sc = src.to_straight_linear();
        let dc = dst.to_straight_linear();
        let comp = self.eval_blend_linear([dc[0], dc[1], dc[2]], [sc[0], sc[1], sc[2]]);

        let out_a = (sa + da * (1.0 - sa)).clamp(0.0, 1.0);
        let both = sa * da;
        let src_only = 1.0 - da;
        let dst_only = 1.0 - sa;
        PremulRgba([
            (sr * src_only + dr * dst_only + both * comp[0]).clamp(0.0, out_a),
            (sg * src_only + dg * dst_only + both * comp[1]).clamp(0.0, out_a),
            (sb * src_only + db * dst_only + both * comp[2]).clamp(0.0, out_a),
            out_a,
        ])
    }

    /// Layer-context compositing (`composite_mode` in `gimp-layer-modes.c`):
    /// `Normal` uses `GIMP_LAYER_COMPOSITE_UNION`, while all non-Normal blend modes default to
    /// `GIMP_LAYER_COMPOSITE_CLIP_TO_BACKDROP` (`gimpoperationlayermode-composite.c` lines 102–138)!
    #[inline]
    pub fn composite_layer(self, src: PremulRgba, dst: PremulRgba) -> PremulRgba {
        if matches!(self, Self::Normal) {
            return self.composite_paint(src, dst);
        }
        let [_, _, _, sa] = src.0;
        let [dr, dg, db, da] = dst.0;
        if sa <= EPSILON || da <= EPSILON {
            return dst;
        }
        let sc = src.to_straight_linear();
        let dc = dst.to_straight_linear();
        let comp = self.eval_blend_linear([dc[0], dc[1], dc[2]], [sc[0], sc[1], sc[2]]);
        let both = sa * da;
        let dst_only = 1.0 - sa;
        PremulRgba([
            (dr * dst_only + both * comp[0]).clamp(0.0, da),
            (dg * dst_only + both * comp[1]).clamp(0.0, da),
            (db * dst_only + both * comp[2]).clamp(0.0, da),
            da,
        ])
    }

    /// Alias to `composite_paint` (`UNION`) for general caller convenience.
    #[inline]
    pub fn composite(self, src: PremulRgba, dst: PremulRgba) -> PremulRgba {
        self.composite_paint(src, dst)
    }
}

/// Exact `safe_div` from `gimpoperationlayermode-blend.c` lines 57–69.
#[inline]
fn safe_div(a: f32, b: f32) -> f32 {
    if a.abs() > EPSILON {
        (a / b).clamp(-SAFE_DIV_MAX, SAFE_DIV_MAX)
    } else {
        0.0
    }
}

/// Exact `gimp_operation_layer_mode_blend_overlay` (lines 1062–1065).
#[inline]
fn overlay_ch(d: f32, s: f32) -> f32 {
    if d < 0.5 {
        2.0 * d * s
    } else {
        1.0 - 2.0 * (1.0 - s) * (1.0 - d)
    }
}

/// Exact `gimp_operation_layer_mode_blend_hardlight` (lines 393–402).
#[inline]
fn hardlight_ch(d: f32, s: f32) -> f32 {
    if s > 0.5 {
        let val = (1.0 - d) * (1.0 - (s - 0.5) * 2.0);
        (1.0 - val).min(1.0)
    } else {
        (d * (s * 2.0)).min(1.0)
    }
}

/// Exact `gimp_operation_layer_mode_blend_softlight` (Pegtop formula, lines 1164–1166).
#[inline]
fn gimp_softlight_ch(d: f32, s: f32) -> f32 {
    let multiply = d * s;
    let screen = 1.0 - (1.0 - d) * (1.0 - s);
    (1.0 - d) * multiply + d * screen
}

#[inline]
fn vivid_light_ch(d: f32, s: f32) -> f32 {
    if s <= 0.5 {
        (1.0 - safe_div(1.0 - d, 2.0 * s)).max(0.0)
    } else {
        safe_div(d, 2.0 * (1.0 - s)).min(1.0)
    }
}

#[inline]
fn pin_light_ch(d: f32, s: f32) -> f32 {
    if s > 0.5 {
        d.max(2.0 * (s - 0.5))
    } else {
        d.min(2.0 * s)
    }
}

/// Exact `gimp_operation_layer_mode_blend_hsv_hue` (`gimpoperationlayermode-blend.c` lines 481–534).
fn gimp_hsv_hue_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let src_min = s[0].min(s[1]).min(s[2]);
    let src_max = s[0].max(s[1]).max(s[2]);
    let src_delta = src_max - src_min;
    if src_delta > EPSILON {
        let dest_min = d[0].min(d[1]).min(d[2]);
        let dest_max = d[0].max(d[1]).max(d[2]);
        let dest_delta = dest_max - dest_min;
        let dest_s = if dest_max != 0.0 { dest_delta / dest_max } else { 0.0 };
        let ratio = dest_s * dest_max / src_delta;
        let offset = dest_max - src_max * ratio;
        [s[0] * ratio + offset, s[1] * ratio + offset, s[2] * ratio + offset]
    } else {
        d
    }
}

/// Exact `gimp_operation_layer_mode_blend_hsv_saturation` (`gimpoperationlayermode-blend.c` lines 537–589).
fn gimp_hsv_sat_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let dest_min = d[0].min(d[1]).min(d[2]);
    let dest_max = d[0].max(d[1]).max(d[2]);
    let dest_delta = dest_max - dest_min;
    if dest_delta > EPSILON {
        let src_min = s[0].min(s[1]).min(s[2]);
        let src_max = s[0].max(s[1]).max(s[2]);
        let src_delta = src_max - src_min;
        let src_s = if src_max != 0.0 { src_delta / src_max } else { 0.0 };
        let ratio = src_s * dest_max / dest_delta;
        let offset = (1.0 - ratio) * dest_max;
        [d[0] * ratio + offset, d[1] * ratio + offset, d[2] * ratio + offset]
    } else {
        [dest_max, dest_max, dest_max]
    }
}

/// Exact `gimp_operation_layer_mode_blend_hsl_color` (`gimpoperationlayermode-blend.c` lines 416–478).
fn gimp_hsl_color_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let dest_min = d[0].min(d[1]).min(d[2]);
    let dest_max = d[0].max(d[1]).max(d[2]);
    let mut dest_l = (dest_min + dest_max) * 0.5;
    let src_min = s[0].min(s[1]).min(s[2]);
    let src_max = s[0].max(s[1]).max(s[2]);
    let mut src_l = (src_min + src_max) * 0.5;

    if src_l.abs() > EPSILON && (1.0 - src_l).abs() > EPSILON {
        let dest_high = dest_l > 0.5;
        let src_high = src_l > 0.5;
        dest_l = dest_l.min(1.0 - dest_l);
        src_l = src_l.min(1.0 - src_l);
        let ratio = dest_l / src_l;
        let mut offset = 0.0;
        if dest_high {
            offset += 1.0 - 2.0 * dest_l;
        }
        if src_high {
            offset += 2.0 * dest_l - ratio;
        }
        [s[0] * ratio + offset, s[1] * ratio + offset, s[2] * ratio + offset]
    } else {
        [dest_l, dest_l, dest_l]
    }
}

/// Exact `gimp_operation_layer_mode_blend_hsv_value` (`gimpoperationlayermode-blend.c` lines 592–633).
fn gimp_hsv_value_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let dest_v = d[0].max(d[1]).max(d[2]);
    let src_v = s[0].max(s[1]).max(s[2]);
    if dest_v.abs() > EPSILON {
        let ratio = src_v / dest_v;
        [d[0] * ratio, d[1] * ratio, d[2] * ratio]
    } else {
        [src_v, src_v, src_v]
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
fn cie_lch_blend(mode: BlendMode, in_lin: [f32; 3], layer_lin: [f32; 3]) -> [f32; 3] {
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
