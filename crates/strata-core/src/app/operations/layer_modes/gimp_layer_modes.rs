//! 1:1 port of GIMP `app/operations/layer-modes/gimp-layer-modes.c` & `gimpoperationnormal.c`:
//! `BlendMode` definitions, blend-space routing, and Porter-Duff alpha compositing.

use serde::{Deserialize, Serialize};
use super::gimp_color_space::{
    cie_lch_blend, linear_to_srgb_unclamped, srgb_f32_to_linear, PremulRgba, EPSILON,
};
use super::gimpoperationlayermode_blend::{
    gimp_hsl_color_blend, gimp_hsv_hue_blend, gimp_hsv_sat_blend, gimp_hsv_value_blend,
    gimp_softlight_ch, hardlight_ch, overlay_ch, pin_light_ch, safe_div, vivid_light_ch,
};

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

