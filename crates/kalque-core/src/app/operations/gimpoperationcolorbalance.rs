//! 1:1 port of GIMP `app/operations/gimpoperationcolorbalance.c` (`gimp_operation_color_balance_map`).

use crate::app::core::gimpbuffer::TileSurface;
use super::gimpoperationhuesaturation::{hsl_to_srgb, srgb_to_hsl};
use super::layer_modes::gimp_color_space::{hsl_to_rgb, map_perceptual_srgb, rgb_to_hsl};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdColorBalanceSpec {
    pub shadows: [f32; 3],
    pub midtones: [f32; 3],
    pub highlights: [f32; 3],
    pub preserve_luminosity: bool,
}

impl Default for PsdColorBalanceSpec {
    fn default() -> Self {
        Self {
            shadows: [0.0; 3],
            midtones: [0.0; 3],
            highlights: [0.0; 3],
            preserve_luminosity: true,
        }
    }
}

/// Exact GIMP `gimpoperationcolorbalance.c` single-pixel transfer (`a = 0.25, b = 0.333, scale = 0.7`).
pub(crate) fn eval_color_balance_srgb(sr: f32, sg: f32, sb: f32, spec: &PsdColorBalanceSpec) -> [f32; 3] {
    const A: f32 = 0.25;
    const B: f32 = 0.333;
    const SCALE: f32 = 0.7;

    let orig_hsl = srgb_to_hsl(sr, sg, sb);
    let lightness = orig_hsl[2];

    let w_sh = (((lightness - B) / -A + 0.5).clamp(0.0, 1.0)) * SCALE;
    let w_mid = (((lightness - B) / A + 0.5).clamp(0.0, 1.0))
        * (((lightness + B - 1.0) / -A + 0.5).clamp(0.0, 1.0))
        * SCALE;
    let w_hi = (((lightness + B - 1.0) / A + 0.5).clamp(0.0, 1.0)) * SCALE;

    let nr = (sr + spec.shadows[0] * w_sh + spec.midtones[0] * w_mid + spec.highlights[0] * w_hi).clamp(0.0, 1.0);
    let ng = (sg + spec.shadows[1] * w_sh + spec.midtones[1] * w_mid + spec.highlights[1] * w_hi).clamp(0.0, 1.0);
    let nb = (sb + spec.shadows[2] * w_sh + spec.midtones[2] * w_mid + spec.highlights[2] * w_hi).clamp(0.0, 1.0);

    if spec.preserve_luminosity {
        let new_hsl = srgb_to_hsl(nr, ng, nb);
        hsl_to_srgb(new_hsl[0], new_hsl[1], orig_hsl[2])
    } else {
        [nr, ng, nb]
    }
}

/// (`app/operations/gimpoperationcolorbalance.c` lines 95–238):
/// - Operates in perceptual sRGB (`R'G'B'`) with HSL lightness `L = (max + min) / 2`
/// - Complementary masks (`a = 0.25, b = 0.333, scale = 0.7`) whose sum equals `0.7` across `[0, 1]`
/// - `preserve_lum = true` restores exact original sRGB HSL lightness `L`!
#[inline]
fn gimp_color_balance_map_ch(value: f32, lightness: f32, shadows: f32, midtones: f32, highlights: f32) -> f32 {
    const A: f32 = 0.25;
    const B: f32 = 0.333;
    const SCALE: f32 = 0.7;

    let sh = shadows * (((lightness - B) / -A + 0.5).clamp(0.0, 1.0) * SCALE);
    let mid = midtones
        * (((lightness - B) / A + 0.5).clamp(0.0, 1.0)
            * ((lightness + B - 1.0) / -A + 0.5).clamp(0.0, 1.0)
            * SCALE);
    let hi = highlights * (((lightness + B - 1.0) / A + 0.5).clamp(0.0, 1.0) * SCALE);

    (value + sh + mid + hi).clamp(0.0, 1.0)
}

pub fn apply_color_balance(
    src: &TileSurface,
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
    preserve_lum: bool,
) -> TileSurface {
    map_perceptual_srgb(src, |[r, g, b]| {
        let [_, _, l_orig] = rgb_to_hsl([r, g, b]);
        let nr = gimp_color_balance_map_ch(r, l_orig, shadows[0], midtones[0], highlights[0]);
        let ng = gimp_color_balance_map_ch(g, l_orig, shadows[1], midtones[1], highlights[1]);
        let nb = gimp_color_balance_map_ch(b, l_orig, shadows[2], midtones[2], highlights[2]);

        if preserve_lum {
            let [h2, s2, _] = rgb_to_hsl([nr, ng, nb]);
            hsl_to_rgb(h2, s2, l_orig)
        } else {
            [nr, ng, nb]
        }
    })
}

