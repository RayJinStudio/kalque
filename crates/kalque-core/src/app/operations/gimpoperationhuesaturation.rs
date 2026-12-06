//! 1:1 port of GIMP `app/operations/gimpoperationhuesaturation.c` & `gimpoperationcolorize.c`.

use crate::app::core::gimpbuffer::TileSurface;
use super::layer_modes::gimp_color_space::{hsl_to_rgb, map_perceptual_srgb, rgb_to_hsl};

#[derive(Debug, Clone, PartialEq)]
pub struct PsdHueSatSpec {
    pub is_colorize: bool,
    /// Colorize `[hue_deg (0..360), sat (0..1), lightness (-1..1)]`.
    pub colorize: [f32; 3],
    /// Master `[hue_deg (-180..180), sat (-1..1), lightness (-1..1)]`.
    pub master: [f32; 3],
    /// 6 Hue Ranges (`Reds, Yellows, Greens, Cyans, Blues, Magentas`), each `[hue_deg, sat, lightness]`.
    pub ranges: [[f32; 3]; 6],
    /// Angular ramps `[lo_fade, lo_core, hi_core, hi_fade]` in `0..360°` for each of the 6 ranges.
    pub ramps: [[f32; 4]; 6],
}

pub const DEFAULT_HUE_RAMPS: [[f32; 4]; 6] = [
    [315.0, 345.0, 15.0, 45.0],   // Reds (centered at 0°)
    [15.0, 45.0, 75.0, 105.0],    // Yellows (centered at 60°)
    [75.0, 105.0, 135.0, 165.0],  // Greens (centered at 120°)
    [135.0, 165.0, 195.0, 225.0], // Cyans (centered at 180°)
    [195.0, 225.0, 255.0, 285.0], // Blues (centered at 240°)
    [255.0, 285.0, 315.0, 345.0], // Magentas (centered at 300°)
];

impl Default for PsdHueSatSpec {
    fn default() -> Self {
        Self {
            is_colorize: false,
            colorize: [0.0, 0.25, 0.0],
            master: [0.0, 0.0, 0.0],
            ranges: [[0.0; 3]; 6],
            ramps: DEFAULT_HUE_RAMPS,
        }
    }
}

pub(crate) fn srgb_to_hsl(r: f32, g: f32, b: f32) -> [f32; 3] {
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let l = 0.5 * (max_c + min_c);
    let d = max_c - min_c;
    if d <= 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 {
        d / (2.0 - max_c - min_c).max(1e-6)
    } else {
        d / (max_c + min_c).max(1e-6)
    };
    let mut h = if (max_c - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max_c - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    [h.rem_euclid(1.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)]
}

pub(crate) fn hsl_to_srgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    if s <= 1e-6 {
        return [l, l, l];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| -> f32 {
        t = t.rem_euclid(1.0);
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
    let hn = h.rem_euclid(1.0);
    [
        hue2rgb(hn + 1.0 / 3.0),
        hue2rgb(hn),
        hue2rgb(hn - 1.0 / 3.0),
    ]
}

/// Evaluate Photoshop / GIMP angular feather weight in `[0.0, 1.0]` for hue `h_deg` (`0..360`) inside `[a, b, c, d]`.
pub(crate) fn hue_ramp_weight(h_deg: f32, ramp: [f32; 4]) -> f32 {
    let [a, b, c, d] = ramp;
    let dist_ccw = |from: f32, to: f32| -> f32 { (to - from).rem_euclid(360.0) };
    let total_span = dist_ccw(a, d);
    let rel_h = dist_ccw(a, h_deg);
    if rel_h > total_span {
        return 0.0;
    }
    let rel_b = dist_ccw(a, b);
    let rel_c = dist_ccw(a, c);
    if rel_h < rel_b {
        if rel_b <= 1e-4 {
            1.0
        } else {
            (rel_h / rel_b).clamp(0.0, 1.0)
        }
    } else if rel_h <= rel_c {
        1.0
    } else {
        let fade_out = (total_span - rel_c).max(1e-4);
        ((total_span - rel_h) / fade_out).clamp(0.0, 1.0)
    }
}

/// Exact `gimp_operation_hue_saturation_process` (`app/operations/gimpoperationhuesaturation.c` lines 135–176):
/// - Operates in sRGB HSL (`babl_format("HSLA float")`)
/// - Multiplicative saturation `s' = clamp(s * (1 + sat_delta), 0, 1)`
/// - Piecewise proportional lightness: `v < 0 => l * (1 + v)`, `v >= 0 => l + v * (1 - l)`.
pub fn apply_hsl(src: &TileSurface, hue_deg: f32, sat_delta: f32, light_delta: f32) -> TileSurface {
    let dh = hue_deg / 360.0;
    let vs = sat_delta.clamp(-1.0, 1.0);
    let vl = light_delta.clamp(-1.0, 1.0);
    map_perceptual_srgb(src, |rgb| {
        let [mut h, mut s, mut l] = rgb_to_hsl(rgb);
        if s <= 1e-6 {
            l = if vl < 0.0 { l * (1.0 + vl) } else { l + vl * (1.0 - l) };
            return [l.clamp(0.0, 1.0); 3];
        }
        h = (h + dh).rem_euclid(1.0);
        s = (s * (1.0 + vs)).clamp(0.0, 1.0);
        l = if vl < 0.0 {
            l * (1.0 + vl)
        } else {
            l + vl * (1.0 - l)
        };
        hsl_to_rgb(h, s, l.clamp(0.0, 1.0))
    })
}

