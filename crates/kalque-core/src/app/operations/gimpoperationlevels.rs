//! 1:1 port of GIMP `app/operations/gimpoperationlevels.c` (`gimp_operation_levels_map`).

use crate::app::core::gimpbuffer::TileSurface;
use super::layer_modes::gimp_color_space::map_perceptual_srgb;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelsChannel {
    /// Input black point in `0.0..=253.0` (`low-input` in GIMP).
    pub in_floor: f32,
    /// Input white point in `2.0..=255.0` (`high-input` in GIMP).
    pub in_ceil: f32,
    /// Output black point in `0.0..=255.0` (`low-output` in GIMP).
    pub out_floor: f32,
    /// Output white point in `0.0..=255.0` (`high-output` in GIMP).
    pub out_ceil: f32,
    /// Midtone gamma in `0.10..=9.99` (`gamma / 100.0` in PSD `levl`).
    pub gamma: f32,
}

impl Default for LevelsChannel {
    fn default() -> Self {
        Self {
            in_floor: 0.0,
            in_ceil: 255.0,
            out_floor: 0.0,
            out_ceil: 255.0,
            gamma: 1.0,
        }
    }
}

impl LevelsChannel {
    pub fn is_identity(&self) -> bool {
        self.in_floor.abs() < 1e-3
            && (self.in_ceil - 255.0).abs() < 1e-3
            && self.out_floor.abs() < 1e-3
            && (self.out_ceil - 255.0).abs() < 1e-3
            && (self.gamma - 1.0).abs() < 1e-3
    }

    #[inline]
    pub fn eval_01(&self, x: f32) -> f32 {
        let lo_in = (self.in_floor / 255.0).clamp(0.0, 0.996);
        let hi_in = (self.in_ceil / 255.0).clamp(lo_in + 0.002, 1.0);
        let lo_out = (self.out_floor / 255.0).clamp(0.0, 1.0);
        let hi_out = (self.out_ceil / 255.0).clamp(0.0, 1.0);
        let inv_gamma = 1.0 / self.gamma.clamp(0.10, 9.99);

        let mapped = ((x - lo_in) / (hi_in - lo_in)).clamp(0.0, 1.0);
        let curved = if mapped > 0.0 { mapped.powf(inv_gamma) } else { 0.0 };
        (lo_out + curved * (hi_out - lo_out)).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsdLevelsSpec {
    /// `[0] = Master RGB`, `[1] = Red`, `[2] = Green`, `[3] = Blue`.
    pub channels: [LevelsChannel; 4],
}

impl Default for PsdLevelsSpec {
    fn default() -> Self {
        Self {
            channels: [LevelsChannel::default(); 4],
        }
    }
}

/// Exact `gimp_operation_levels_map` (`app/operations/gimpoperationlevels.c` lines 76 & 95–127):
/// Defaults to perceptual sRGB (`GIMP_TRC_NON_LINEAR`) with input & output black/white endpoints.
pub fn apply_levels(src: &TileSurface, black: f32, gamma: f32, white: f32) -> TileSurface {
    apply_levels_full(src, black, gamma, white, 0.0, 255.0)
}

pub fn apply_levels_full(
    src: &TileSurface,
    low_in_255: f32,
    gamma: f32,
    high_in_255: f32,
    low_out_255: f32,
    high_out_255: f32,
) -> TileSurface {
    let low_in = (low_in_255 / 255.0).clamp(0.0, 1.0);
    let high_in = (high_in_255 / 255.0).clamp(0.0, 1.0);
    let low_out = (low_out_255 / 255.0).clamp(0.0, 1.0);
    let high_out = (high_out_255 / 255.0).clamp(0.0, 1.0);
    let inv_gamma = 1.0 / gamma.max(0.01);

    let map_v = |mut v: f32| -> f32 {
        if (high_in - low_in).abs() > 1e-6 {
            v = (v - low_in) / (high_in - low_in);
        } else {
            v -= low_in;
        }
        v = v.clamp(0.0, 1.0);
        if (inv_gamma - 1.0).abs() > 1e-6 && v > 0.0 {
            v = v.powf(inv_gamma);
        }
        if high_out >= low_out {
            v = v * (high_out - low_out) + low_out;
        } else {
            v = low_out - v * (low_out - high_out);
        }
        v.clamp(0.0, 1.0)
    };

    map_perceptual_srgb(src, |[r, g, b]| [map_v(r), map_v(g), map_v(b)])
}

