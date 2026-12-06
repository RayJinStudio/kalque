//! 1:1 port of GIMP `app/core/gimppattern.c` & `gimpdrawable-bucket-fill.c`:
//! `PatternBitmap`, `PsdPattern`, `PsdPatternFillSpec`, `PatternOverlayStyle`, and periodic bilinear/MIP pattern sampler.

use super::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use crate::plug_ins::file_psd::psd::PsdColorMode;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct PatternBitmap(pub Arc<TileSurface>);

impl PartialEq for PatternBitmap {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        self.0.width == other.0.width
            && self.0.height == other.0.height
            && self.0.allocated_tile_count() == other.0.allocated_tile_count()
    }
}

/// Decoded Photoshop Pattern entry from Global or Per-Layer `Patt` / `Pat2` / `Pat3` tagged blocks.
#[derive(Debug, Clone)]
pub struct PsdPattern {
    pub name: String,
    pub pattern_id: String,
    pub width: u32,
    pub height: u32,
    pub image_mode: PsdColorMode,
    pub surface: TileSurface,
}

impl PsdPattern {
    /// Construct a `PsdPattern` from any `TileSurface`, generating a deterministic UUID-formatted `pattern_id` if omitted.
    pub fn from_surface(name: impl Into<String>, pattern_id: Option<&str>, surface: TileSurface) -> Self {
        let name_s = name.into();
        let w = surface.width.max(1);
        let h = surface.height.max(1);
        let pid = match pattern_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_string(),
            None => deterministic_pattern_uuid(&name_s, w, h, &surface),
        };
        Self {
            name: name_s,
            pattern_id: pid,
            width: w,
            height: h,
            image_mode: PsdColorMode::Rgb,
            surface,
        }
    }
}

/// Generate a standard 36-char UUID (`xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx`) from pattern name & pixel content.
pub fn deterministic_pattern_uuid(name: &str, w: u32, h: u32, surf: &TileSurface) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in name.as_bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
    }
    for v in [w, h] {
        for b in v.to_le_bytes() {
            h2 ^= u64::from(b);
            h2 = h2.wrapping_mul(0x0100_0000_01b3);
        }
    }
    let step_y = (h / 8).max(1);
    let step_x = (w / 8).max(1);
    let mut sy = 0;
    while sy < h {
        let mut sx = 0;
        while sx < w {
            let c = surf.get(sx as i32, sy as i32).to_srgb8_dithered(0, 0).0;
            for b in c {
                h1 ^= u64::from(b);
                h1 = h1.wrapping_mul(0x0100_0000_01b3);
                h2 = h2.rotate_left(5) ^ h1;
            }
            sx += step_x;
        }
        sy += step_y;
    }
    let a = (h1 >> 32) as u32;
    let b = ((h1 >> 16) as u16) & 0xffff;
    let c = ((h1 as u16) & 0x0fff) | 0x4000;
    let d = (((h2 >> 48) as u16) & 0x3fff) | 0x8000;
    let e = h2 & 0x0000_ffff_ffff_ffff;
    format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{e:012x}")
}

/// Non-destructive Pattern Fill specification (`PtFl` Fill Layer, `vscg` Pattern Shape Fill, `FrFX` Pattern Stroke, & `lfx2` `patternFill`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsdPatternFillSpec {
    pub pattern_id: String,
    pub pattern_name: String,
    /// Scale percentage (`1.0..=1000.0`, default `100.0`).
    pub scale_pct: f32,
    /// Rotation angle in degrees (`"Angl"`, default `0.0`).
    pub angle_deg: f32,
    /// `"Algn"`: Align pattern origin with layer / reference point (`true` default).
    pub align_with_layer: bool,
    /// `"Lnkd"`: Link pattern phase with layer translation (`true` default).
    pub linked: bool,
    /// `"phase"`: Horizontal & Vertical pixel offset `(Hrzn, Vrtc)`.
    pub phase: (f32, f32),
    /// Resolved pattern tile surface (`Arc<TileSurface>`) for direct rendering.
    pub bitmap: Option<PatternBitmap>,
}

impl Default for PsdPatternFillSpec {
    fn default() -> Self {
        Self {
            pattern_id: String::new(),
            pattern_name: String::new(),
            scale_pct: 100.0,
            angle_deg: 0.0,
            align_with_layer: true,
            linked: true,
            phase: (0.0, 0.0),
            bitmap: None,
        }
    }
}

impl PsdPatternFillSpec {
    /// Resolve `self.bitmap` against a slice of `PsdPattern`s:
    /// 1. Prefer exact `pattern_id` match (`Idnt`);
    /// 2. Fallback to `pattern_name` (`Nm  `) or localized `$$$/...=DisplayName` suffix!
    pub fn resolve_from_patterns(&mut self, patterns: &[PsdPattern]) -> bool {
        if let Some(pat) = lookup_psd_pattern(patterns, &self.pattern_id, &self.pattern_name) {
            if self.pattern_id.is_empty() {
                self.pattern_id = pat.pattern_id.clone();
            }
            if self.pattern_name.is_empty() {
                self.pattern_name = pat.name.clone();
            }
            self.bitmap = Some(PatternBitmap(Arc::new(pat.surface.clone())));
            true
        } else {
            false
        }
    }

    /// Convert into a `PsdPattern` entry if `bitmap` is available (for automatic `Patt` registration on export).
    pub fn to_psd_pattern(&self) -> Option<PsdPattern> {
        let bm = self.bitmap.as_ref()?;
        let nm = if self.pattern_name.is_empty() {
            "Pattern".to_string()
        } else {
            self.pattern_name.clone()
        };
        Some(PsdPattern::from_surface(
            nm,
            if self.pattern_id.is_empty() {
                None
            } else {
                Some(self.pattern_id.as_str())
            },
            (*bm.0).clone(),
        ))
    }
}

/// Photoshop Layer Style `PatternOverlay` (`lfx2` `"patternFill"` / `"patternFillMulti"`).
#[derive(Debug, Clone, PartialEq)]
pub struct PatternOverlayStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub spec: PsdPatternFillSpec,
}

/// Match a pattern by `pattern_id` first, then by `pattern_name` (supporting Adobe's `"$$$/Presets/...=Name"` localization strings).
pub fn lookup_psd_pattern<'a>(
    patterns: &'a [PsdPattern],
    pattern_id: &str,
    pattern_name: &str,
) -> Option<&'a PsdPattern> {
    let clean_id = pattern_id.trim_end_matches('\0').trim();
    if !clean_id.is_empty() {
        if let Some(p) = patterns
            .iter()
            .find(|p| p.pattern_id.trim_end_matches('\0').trim() == clean_id)
        {
            return Some(p);
        }
        if let Some(p) = patterns
            .iter()
            .find(|p| p.pattern_id.trim_end_matches('\0').trim().eq_ignore_ascii_case(clean_id))
        {
            return Some(p);
        }
    }

    let clean_name = pattern_name.trim_end_matches('\0').trim();
    if !clean_name.is_empty() {
        let tail_name = clean_name
            .rsplit_once('=')
            .map_or(clean_name, |(_, right)| right.trim());
        if let Some(p) = patterns.iter().find(|p| {
            let pn = p.name.trim_end_matches('\0').trim();
            pn == clean_name || pn == tail_name
        }) {
            return Some(p);
        }
    }
    None
}



#[inline]
fn sample_periodic_bilinear(surf: &TileSurface, pw: i32, ph: i32, u: f32, v: f32) -> PremulRgba {
    let wu = u.rem_euclid(pw as f32);
    let wv = v.rem_euclid(ph as f32);
    let x0 = wu.floor() as i32;
    let y0 = wv.floor() as i32;
    let fx = wu - (x0 as f32);
    let fy = wv - (y0 as f32);
    if fx <= 1e-6 && fy <= 1e-6 {
        return surf.get(x0.rem_euclid(pw), y0.rem_euclid(ph));
    }
    let i0 = x0.rem_euclid(pw);
    let i1 = (x0 + 1).rem_euclid(pw);
    let j0 = y0.rem_euclid(ph);
    let j1 = (y0 + 1).rem_euclid(ph);

    let c00 = surf.get(i0, j0).0;
    let c10 = surf.get(i1, j0).0;
    let c01 = surf.get(i0, j1).0;
    let c11 = surf.get(i1, j1).0;

    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    PremulRgba([
        c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11,
        c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11,
        c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11,
        c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11,
    ])
}

/// Sample `spec` at integer/fractional document pixel coordinate `(doc_x, doc_y)` with tiling origin `(anchor_x, anchor_y)`.
/// - At `scale == 100%` and `angle == 0°`, rounds anchor to integer pixels (`floor(anchor + 0.5)`) for exact 1:1 texel parity with Photoshop & `psd-tools`.
/// - Above `50%` scale, evaluates seamless periodic bilinear interpolation across tile wrap boundaries.
/// - At or below `50%` scale, supersamples the pixel footprint to prevent minification aliasing.
pub fn sample_pattern_at(
    spec: &PsdPatternFillSpec,
    doc_x: f32,
    doc_y: f32,
    anchor_x: f32,
    anchor_y: f32,
) -> PremulRgba {
    let Some(ref bm) = spec.bitmap else {
        return PremulRgba::TRANSPARENT;
    };
    let surf = &*bm.0;
    let pw = surf.width.max(1) as i32;
    let ph = surf.height.max(1) as i32;

    let raw_scale = (spec.scale_pct / 100.0).max(1e-4);
    let sx = raw_scale.max(1.0 / (pw as f32));
    let sy = raw_scale.max(1.0 / (ph as f32));

    let (ax, ay) = if (raw_scale - 1.0).abs() < 1e-5 && spec.angle_deg.abs() < 1e-5 {
        ((anchor_x + 0.5).floor(), (anchor_y + 0.5).floor())
    } else {
        (anchor_x, anchor_y)
    };

    let has_rot = spec.angle_deg.abs() > 1e-4;
    let (cos_a, sin_a) = if has_rot {
        let rad = (-spec.angle_deg).to_radians();
        (rad.cos(), rad.sin())
    } else {
        (1.0_f32, 0.0_f32)
    };

    if raw_scale > 0.5 {
        let dx = doc_x - ax;
        let dy = doc_y - ay;
        let (rx, ry) = if has_rot {
            (dx * cos_a - dy * sin_a, dx * sin_a + dy * cos_a)
        } else {
            (dx, dy)
        };
        sample_periodic_bilinear(surf, pw, ph, rx / sx, ry / sy)
    } else {
        // Multi-tap box filter over `[doc_x .. doc_x + 1, doc_y .. doc_y + 1]` matching Photoshop's <=50% area average!
        let taps = ((1.0 / raw_scale).ceil() as usize).clamp(2, 8);
        let inv_taps = 1.0 / (taps as f32);
        let mut acc = [0.0_f32; 4];
        for ty in 0..taps {
            let oy = (ty as f32 + 0.5) * inv_taps - 0.5;
            for tx in 0..taps {
                let ox = (tx as f32 + 0.5) * inv_taps - 0.5;
                let dx = (doc_x + ox) - ax;
                let dy = (doc_y + oy) - ay;
                let (rx, ry) = if has_rot {
                    (dx * cos_a - dy * sin_a, dx * sin_a + dy * cos_a)
                } else {
                    (dx, dy)
                };
                let c = sample_periodic_bilinear(surf, pw, ph, rx / sx, ry / sy).0;
                acc[0] += c[0];
                acc[1] += c[1];
                acc[2] += c[2];
                acc[3] += c[3];
            }
        }
        let norm = 1.0 / ((taps * taps) as f32);
        PremulRgba([acc[0] * norm, acc[1] * norm, acc[2] * norm, acc[3] * norm])
    }
}

/// Render a `PsdPatternFillSpec` over viewport `(viewport_x, viewport_y, width, height)` in document coordinates.
pub fn render_pattern_fill_surface(
    width: u32,
    height: u32,
    viewport_x: i32,
    viewport_y: i32,
    reference_point: Option<(f64, f64)>,
    spec: &PsdPatternFillSpec,
) -> TileSurface {
    let w = width.max(1) as i32;
    let h = height.max(1) as i32;
    let mut out = TileSurface::new(width.max(1), height.max(1));
    if spec.bitmap.is_none() {
        return out;
    }

    let (base_ax, base_ay) = if spec.align_with_layer {
        if let Some((rx, ry)) = reference_point {
            (rx as f32, ry as f32)
        } else {
            (viewport_x as f32, viewport_y as f32)
        }
    } else {
        (0.0, 0.0)
    };
    let anchor_x = base_ax + spec.phase.0;
    let anchor_y = base_ay + spec.phase.1;

    for ly in 0..h {
        let dy = (viewport_y + ly) as f32;
        for lx in 0..w {
            let dx = (viewport_x + lx) as f32;
            let px = sample_pattern_at(spec, dx, dy, anchor_x, anchor_y);
            if px.0[3] > 1e-6 {
                out.set(lx, ly, px);
            }
        }
    }
    out
}
