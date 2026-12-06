//! 1:1 port of GIMP `app/operations/layer-modes/gimpoperationlayermode-blend.c`:
//! Exact per-channel, HSV, and HSL non-separable blend math functions (`safe_div`, Pegtop Soft Light, Vivid/Pin Light).

use super::gimp_color_space::{EPSILON, SAFE_DIV_MAX};

/// Exact `safe_div` from `gimpoperationlayermode-blend.c` lines 57–69.
#[inline]
pub(crate) fn safe_div(a: f32, b: f32) -> f32 {
    if a.abs() > EPSILON {
        (a / b).clamp(-SAFE_DIV_MAX, SAFE_DIV_MAX)
    } else {
        0.0
    }
}

/// Exact `gimp_operation_layer_mode_blend_overlay` (lines 1062–1065).
#[inline]
pub(crate) fn overlay_ch(d: f32, s: f32) -> f32 {
    if d < 0.5 {
        2.0 * d * s
    } else {
        1.0 - 2.0 * (1.0 - s) * (1.0 - d)
    }
}

/// Exact `gimp_operation_layer_mode_blend_hardlight` (lines 393–402).
#[inline]
pub(crate) fn hardlight_ch(d: f32, s: f32) -> f32 {
    if s > 0.5 {
        let val = (1.0 - d) * (1.0 - (s - 0.5) * 2.0);
        (1.0 - val).min(1.0)
    } else {
        (d * (s * 2.0)).min(1.0)
    }
}

/// Exact `gimp_operation_layer_mode_blend_softlight` (Pegtop formula, lines 1164–1166).
#[inline]
pub(crate) fn gimp_softlight_ch(d: f32, s: f32) -> f32 {
    let multiply = d * s;
    let screen = 1.0 - (1.0 - d) * (1.0 - s);
    (1.0 - d) * multiply + d * screen
}

#[inline]
pub(crate) fn vivid_light_ch(d: f32, s: f32) -> f32 {
    if s <= 0.5 {
        (1.0 - safe_div(1.0 - d, 2.0 * s)).max(0.0)
    } else {
        safe_div(d, 2.0 * (1.0 - s)).min(1.0)
    }
}

#[inline]
pub(crate) fn pin_light_ch(d: f32, s: f32) -> f32 {
    if s > 0.5 {
        d.max(2.0 * (s - 0.5))
    } else {
        d.min(2.0 * s)
    }
}

/// Exact `gimp_operation_layer_mode_blend_hsv_hue` (`gimpoperationlayermode-blend.c` lines 481–534).
pub(crate) fn gimp_hsv_hue_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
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
pub(crate) fn gimp_hsv_sat_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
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
pub(crate) fn gimp_hsl_color_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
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
pub(crate) fn gimp_hsv_value_blend(d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let dest_v = d[0].max(d[1]).max(d[2]);
    let src_v = s[0].max(s[1]).max(s[2]);
    if dest_v.abs() > EPSILON {
        let ratio = src_v / dest_v;
        [d[0] * ratio, d[1] * ratio, d[2] * ratio]
    } else {
        [src_v, src_v, src_v]
    }
}

