//! 1:1 port of GIMP `app/operations/gimpoperationthreshold.c` & `gimpoperationposterize.c`:
//! Perceptual sRGB binary/band thresholding (`apply_threshold`) and N-level tonal quantization (`apply_posterize`).

use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::PremulRgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThresholdChannel {
    Value,
    Luminance,
    Red,
    Green,
    Blue,
    Alpha,
    RgbMin,
}

impl ThresholdChannel {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "value" | "val" | "v" | "max" => Ok(Self::Value),
            "luminance" | "luma" | "lum" | "y" => Ok(Self::Luminance),
            "red" | "r" => Ok(Self::Red),
            "green" | "g" => Ok(Self::Green),
            "blue" | "b" => Ok(Self::Blue),
            "alpha" | "a" => Ok(Self::Alpha),
            "rgb" | "min" => Ok(Self::RgbMin),
            _ => Err(format!(
                "Unknown threshold channel '{s}', expected value|luminance|red|green|blue|alpha|rgb"
            )),
        }
    }
}

#[inline]
fn normalize_01_or_255(v: f32) -> f32 {
    if v > 1.001 {
        (v / 255.0).clamp(0.0, 1.0)
    } else {
        v.clamp(0.0, 1.0)
    }
}

/// Exact 1:1 port of `gimp_operation_threshold_process` (`gimpoperationthreshold.c` lines 188-248).
/// Accepts thresholds in `0.0..=1.0` (or `0..=255`, normalized automatically if `> 1.0`).
pub fn apply_threshold(
    src: &TileSurface,
    low: f32,
    high: f32,
    channel: ThresholdChannel,
) -> TileSurface {
    let lo = normalize_01_or_255(low);
    let hi = if high > 1.001 || low > 1.001 {
        normalize_01_or_255(high)
    } else {
        high.clamp(0.0, 1.0)
    };
    let (t_lo, t_hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };

    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 && !matches!(channel, ThresholdChannel::Alpha) {
                continue;
            }
            let [rp, gp, bp, a] = px.to_perceptual_srgba();
            let val = match channel {
                ThresholdChannel::Value => rp.max(gp).max(bp),
                ThresholdChannel::Luminance => px.relative_luminance(),
                ThresholdChannel::Red => rp,
                ThresholdChannel::Green => gp,
                ThresholdChannel::Blue => bp,
                ThresholdChannel::Alpha => a,
                ThresholdChannel::RgbMin => rp.min(gp).min(bp),
            };
            let hit = if val >= t_lo && val <= t_hi { 1.0 } else { 0.0 };
            if matches!(channel, ThresholdChannel::Alpha) {
                if hit > 0.5 {
                    out.set(x, y, PremulRgba::from_perceptual_srgba(rp, gp, bp, 1.0));
                }
            } else if a > 1e-6 {
                out.set(x, y, PremulRgba::from_perceptual_srgba(hit, hit, hit, a));
            }
        }
    }
    out
}

/// Exact 1:1 port of `gimp_operation_posterize_process` (`gimpoperationposterize.c` lines 153-180).
/// Quantizes straight perceptual sRGB channels into `levels` (`2..=256`) discrete steps.
pub fn apply_posterize(src: &TileSurface, levels: u32, quantize_alpha: bool) -> TileSurface {
    let lv = levels.clamp(2, 256);
    let steps = (lv - 1) as f32;
    let inv = 1.0 / steps;

    let mut out = TileSurface::new(src.width, src.height);
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            let px = src.get(x, y);
            if px.0[3] <= 1e-6 {
                continue;
            }
            let [rp, gp, bp, a] = px.to_perceptual_srgba();
            let qr = (rp * steps).round() * inv;
            let qg = (gp * steps).round() * inv;
            let qb = (bp * steps).round() * inv;
            let qa = if quantize_alpha {
                (a * steps).round() * inv
            } else {
                a
            };
            if qa > 1e-6 {
                out.set(x, y, PremulRgba::from_perceptual_srgba(qr, qg, qb, qa));
            }
        }
    }
    out
}
