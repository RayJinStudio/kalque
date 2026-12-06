//! Complete Photoshop Layer Style data model (`LayerStyles`, `ShadowStyle`, `GlowStyle`, `BevelStyle`,
//! `SatinStyle`, `ColorOverlayStyle`, `GradientOverlayStyle`, `PatternOverlayStyle`, `StrokeStyle`, `StyleFill`)
//! and ActionDescriptor color/gradient conversion utilities.

use super::psd_util::{ActionDescriptor, DescValue};
use crate::app::core::gimppattern::{PsdPattern, PsdPatternFillSpec};
use crate::app::operations::layer_modes::{cielab_to_linear_rgb, BlendMode, PremulRgba, Srgb8};

pub use crate::app::core::gimppattern::PatternOverlayStyle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokePosition {
    Outside,
    Inside,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleGradKind {
    Linear,
    Radial,
    Angle,
    Reflected,
    Diamond,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BevelKind {
    OuterBevel,
    InnerBevel,
    Emboss,
    PillowEmboss,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StyleFill {
    Solid(PremulRgba),
    Gradient {
        stops: Vec<(f32, PremulRgba)>,
        kind: StyleGradKind,
        angle_deg: f32,
        scale_pct: f32,
        reverse: bool,
        offset_pct: (f32, f32),
    },
    Pattern(PsdPatternFillSpec),
}

impl Default for StyleFill {
    fn default() -> Self {
        Self::Solid(Srgb8::BLACK.to_premul_linear())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShadowStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub color: PremulRgba,
    pub opacity: f32,
    pub angle_deg: f32,
    pub use_global_light: bool,
    pub distance: f32,
    /// Spread (Drop Shadow) or Choke (Inner Shadow) in `0.0..=1.0`.
    pub spread: f32,
    /// Blur radius / size in pixels (`blur` in PSD).
    pub size: f32,
    pub noise: f32,
    /// `"layerConceals"` (Drop Shadow only): whether the layer knocks out its own drop shadow.
    pub layer_knock_out: bool,
}

impl Default for ShadowStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            blend_mode: BlendMode::Multiply,
            color: Srgb8::BLACK.to_premul_linear(),
            opacity: 0.75,
            angle_deg: 120.0,
            use_global_light: true,
            distance: 8.0,
            spread: 0.0,
            size: 12.0,
            noise: 0.0,
            layer_knock_out: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GlowStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub fill: StyleFill,
    pub opacity: f32,
    /// Spread / Choke in `0.0..=1.0`.
    pub spread: f32,
    pub size: f32,
    /// Glow range in `0.01..=1.0` (`"Inpr"`, default `0.5`).
    pub range: f32,
    /// Inner Glow source: `true` = `"SrcC"` (Center), `false` = `"SrcE"` (Edge).
    pub source_center: bool,
}

impl Default for GlowStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            blend_mode: BlendMode::Screen,
            fill: StyleFill::Solid(Srgb8([255, 255, 190, 255]).to_premul_linear()),
            opacity: 0.75,
            spread: 0.0,
            size: 10.0,
            range: 0.5,
            source_center: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BevelStyle {
    pub enabled: bool,
    pub kind: BevelKind,
    pub direction_up: bool,
    /// Depth percentage (`1..=1000`, default `100.0`).
    pub depth_pct: f32,
    /// Chisel/ramp size in pixels (`blur` in PSD `ebbl`).
    pub size: f32,
    /// Soften blur radius in pixels (`Sftn` in PSD `ebbl`).
    pub soften: f32,
    pub angle_deg: f32,
    pub use_global_light: bool,
    pub altitude_deg: f32,
    pub highlight_mode: BlendMode,
    pub highlight_color: PremulRgba,
    pub highlight_opacity: f32,
    pub shadow_mode: BlendMode,
    pub shadow_color: PremulRgba,
    pub shadow_opacity: f32,
}

impl Default for BevelStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: BevelKind::InnerBevel,
            direction_up: true,
            depth_pct: 100.0,
            size: 6.0,
            soften: 0.0,
            angle_deg: 120.0,
            use_global_light: true,
            altitude_deg: 30.0,
            highlight_mode: BlendMode::Screen,
            highlight_color: Srgb8::WHITE.to_premul_linear(),
            highlight_opacity: 0.75,
            shadow_mode: BlendMode::Multiply,
            shadow_color: Srgb8::BLACK.to_premul_linear(),
            shadow_opacity: 0.75,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SatinStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub color: PremulRgba,
    pub opacity: f32,
    pub angle_deg: f32,
    pub distance: f32,
    pub size: f32,
    pub invert: bool,
}

impl Default for SatinStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            blend_mode: BlendMode::Multiply,
            color: Srgb8::BLACK.to_premul_linear(),
            opacity: 0.5,
            angle_deg: 19.0,
            distance: 11.0,
            size: 14.0,
            invert: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColorOverlayStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub color: PremulRgba,
    pub opacity: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GradientOverlayStyle {
    pub enabled: bool,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub stops: Vec<(f32, PremulRgba)>,
    pub kind: StyleGradKind,
    pub angle_deg: f32,
    pub scale_pct: f32,
    pub reverse: bool,
    pub offset_pct: (f32, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StrokeStyle {
    pub enabled: bool,
    pub position: StrokePosition,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub size: f32,
    pub fill: StyleFill,
}

/// Complete non-destructive Photoshop Layer Styles stack attached to any `Layer` or `Group`.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerStyles {
    pub enabled: bool,
    pub scale_pct: f32,
    pub drop_shadows: Vec<ShadowStyle>,
    pub inner_shadows: Vec<ShadowStyle>,
    pub outer_glow: Option<GlowStyle>,
    pub inner_glow: Option<GlowStyle>,
    pub bevel_emboss: Option<BevelStyle>,
    pub satin: Option<SatinStyle>,
    pub color_overlays: Vec<ColorOverlayStyle>,
    pub gradient_overlays: Vec<GradientOverlayStyle>,
    pub pattern_overlays: Vec<PatternOverlayStyle>,
    pub strokes: Vec<StrokeStyle>,
}

impl Default for LayerStyles {
    fn default() -> Self {
        Self {
            enabled: true,
            scale_pct: 100.0,
            drop_shadows: Vec::new(),
            inner_shadows: Vec::new(),
            outer_glow: None,
            inner_glow: None,
            bevel_emboss: None,
            satin: None,
            color_overlays: Vec::new(),
            gradient_overlays: Vec::new(),
            pattern_overlays: Vec::new(),
            strokes: Vec::new(),
        }
    }
}

impl LayerStyles {
    /// Bind any `PatternOverlayStyle` or `StyleFill::Pattern` entries against document `Patt` patterns.
    pub fn resolve_patterns(&mut self, patterns: &[PsdPattern]) {
        for po in &mut self.pattern_overlays {
            po.spec.resolve_from_patterns(patterns);
        }
        for st in &mut self.strokes {
            if let StyleFill::Pattern(ref mut pf) = st.fill {
                pf.resolve_from_patterns(patterns);
            }
        }
        if let Some(ref mut og) = self.outer_glow {
            if let StyleFill::Pattern(ref mut pf) = og.fill {
                pf.resolve_from_patterns(patterns);
            }
        }
        if let Some(ref mut ig) = self.inner_glow {
            if let StyleFill::Pattern(ref mut pf) = ig.fill {
                pf.resolve_from_patterns(patterns);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.drop_shadows.is_empty()
            && self.inner_shadows.is_empty()
            && self.outer_glow.is_none()
            && self.inner_glow.is_none()
            && self.bevel_emboss.is_none()
            && self.satin.is_none()
            && self.color_overlays.is_empty()
            && self.gradient_overlays.is_empty()
            && self.pattern_overlays.is_empty()
            && self.strokes.is_empty()
    }

    pub fn active_effect_names(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        let mut names = Vec::new();
        let ds_n = self.drop_shadows.iter().filter(|s| s.enabled && s.opacity > 1e-4).count();
        if ds_n == 1 {
            names.push("drop_shadow".to_string());
        } else if ds_n > 1 {
            names.push(format!("drop_shadow*{ds_n}"));
        }
        let is_n = self.inner_shadows.iter().filter(|s| s.enabled && s.opacity > 1e-4).count();
        if is_n == 1 {
            names.push("inner_shadow".to_string());
        } else if is_n > 1 {
            names.push(format!("inner_shadow*{is_n}"));
        }
        if self.outer_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4) {
            names.push("outer_glow".to_string());
        }
        if self.inner_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4) {
            names.push("inner_glow".to_string());
        }
        if self.bevel_emboss.as_ref().is_some_and(|b| b.enabled) {
            names.push("bevel_emboss".to_string());
        }
        if self.satin.as_ref().is_some_and(|s| s.enabled && s.opacity > 1e-4) {
            names.push("satin".to_string());
        }
        let co_n = self.color_overlays.iter().filter(|c| c.enabled && c.opacity > 1e-4).count();
        if co_n == 1 {
            names.push("color_overlay".to_string());
        } else if co_n > 1 {
            names.push(format!("color_overlay*{co_n}"));
        }
        let go_n = self.gradient_overlays.iter().filter(|g| g.enabled && g.opacity > 1e-4).count();
        if go_n == 1 {
            names.push("gradient_overlay".to_string());
        } else if go_n > 1 {
            names.push(format!("gradient_overlay*{go_n}"));
        }
        let po_n = self.pattern_overlays.iter().filter(|p| p.enabled && p.opacity > 1e-4).count();
        if po_n == 1 {
            names.push("pattern_overlay".to_string());
        } else if po_n > 1 {
            names.push(format!("pattern_overlay*{po_n}"));
        }
        for st in &self.strokes {
            if st.enabled && st.opacity > 1e-4 && st.size > 0.0 {
                let p = match st.position {
                    StrokePosition::Outside => "out",
                    StrokePosition::Inside => "in",
                    StrokePosition::Center => "ctr",
                };
                names.push(format!("stroke_{p}"));
            }
        }
        names
    }

    pub fn has_active_effects(&self) -> bool {
        if !self.enabled {
            return false;
        }
        self.drop_shadows.iter().any(|s| s.enabled && s.opacity > 1e-4)
            || self.inner_shadows.iter().any(|s| s.enabled && s.opacity > 1e-4)
            || self.outer_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4)
            || self.inner_glow.as_ref().is_some_and(|g| g.enabled && g.opacity > 1e-4)
            || self.bevel_emboss.as_ref().is_some_and(|b| b.enabled)
            || self.satin.as_ref().is_some_and(|s| s.enabled && s.opacity > 1e-4)
            || self.color_overlays.iter().any(|c| c.enabled && c.opacity > 1e-4)
            || self.gradient_overlays.iter().any(|g| g.enabled && g.opacity > 1e-4)
            || self.strokes.iter().any(|s| s.enabled && s.opacity > 1e-4 && s.size > 0.0)
    }

    /// Compute pixel expansion `[left, top, right, bottom]` required outside the layer's base silhouette.
    pub fn outer_bounds_margin(&self, global_light_angle: f32) -> [i32; 4] {
        if !self.enabled {
            return [0, 0, 0, 0];
        }
        let mut ml = 0_i32;
        let mut mt = 0_i32;
        let mut mr = 0_i32;
        let mut mb = 0_i32;

        for ds in &self.drop_shadows {
            if !ds.enabled || ds.opacity <= 1e-4 {
                continue;
            }
            let ang = if ds.use_global_light { global_light_angle } else { ds.angle_deg };
            let (dx, dy) = ps_light_offset(ang, ds.distance);
            let rad = (ds.size * 1.5 + 2.0).ceil() as i32;
            let sx = dx.round() as i32;
            let sy = dy.round() as i32;
            ml = ml.max(rad - sx);
            mr = mr.max(rad + sx);
            mt = mt.max(rad - sy);
            mb = mb.max(rad + sy);
        }

        if let Some(ref og) = self.outer_glow {
            if og.enabled && og.opacity > 1e-4 {
                let rad = (og.size * 1.5 + 2.0).ceil() as i32;
                ml = ml.max(rad);
                mr = mr.max(rad);
                mt = mt.max(rad);
                mb = mb.max(rad);
            }
        }

        if let Some(ref bv) = self.bevel_emboss {
            if bv.enabled && matches!(bv.kind, BevelKind::OuterBevel | BevelKind::Emboss | BevelKind::PillowEmboss) {
                let rad = (bv.size + bv.soften + 3.0).ceil() as i32;
                ml = ml.max(rad);
                mr = mr.max(rad);
                mt = mt.max(rad);
                mb = mb.max(rad);
            }
        }

        for st in &self.strokes {
            if !st.enabled || st.opacity <= 1e-4 || st.size <= 0.0 {
                continue;
            }
            let out_r = match st.position {
                StrokePosition::Outside => (st.size + 2.0).ceil() as i32,
                StrokePosition::Center => (st.size * 0.5 + 2.0).ceil() as i32,
                StrokePosition::Inside => 0,
            };
            ml = ml.max(out_r);
            mr = mr.max(out_r);
            mt = mt.max(out_r);
            mb = mb.max(out_r);
        }

        [ml.max(0), mt.max(0), mr.max(0), mb.max(0)]
    }
}

/// Photoshop lighting offset `(dx, dy)` in screen pixels (`+X` right, `+Y` down) for light at `angle_deg`!
/// - `90°` = light at top -> shadow falls straight down `(0, +d)`
/// - `120°` = light at top-left -> shadow falls bottom-right `(+0.5*d, +0.866*d)`
/// - `0°` = light at right -> shadow falls straight left `(-d, 0)`
#[inline]
pub fn ps_light_offset(angle_deg: f32, distance: f32) -> (f32, f32) {
    let rad = angle_deg.to_radians();
    (-distance * rad.cos(), distance * rad.sin())
}

// ============================================================================
// 3. Descriptor Blend Modes, Colors & Gradients (`psd-util.c` + `psd-load.c`)
// ============================================================================

/// Map Photoshop Action Descriptor blend mode enum (`BlnM`) to `BlendMode` (`descriptor_mode_map` in GIMP `psd-util.c`).
pub fn parse_desc_blend_mode(val: &str) -> BlendMode {
    match val {
        "Nrml" | "Dslv" | "norm" | "diss" => BlendMode::Normal,
        "Mltp" | "mul " => BlendMode::Multiply,
        "Scrn" | "scrn" => BlendMode::Screen,
        "Ovrl" | "over" => BlendMode::Overlay,
        "SftL" | "sLit" => BlendMode::SoftLight,
        "HrdL" | "hLit" => BlendMode::HardLight,
        "CDdg" | "div " => BlendMode::Dodge,
        "CBrn" | "idiv" => BlendMode::Burn,
        "divide" | "fdiv" => BlendMode::Divide,
        "linearDodge" | "lddg" => BlendMode::Addition,
        "subtract" | "fsub" => BlendMode::Subtract,
        "Dfrn" | "diff" => BlendMode::Difference,
        "Xclu" | "smud" => BlendMode::Exclusion,
        "vividLight" | "vLit" => BlendMode::VividLight,
        "pinLight" | "pLit" => BlendMode::PinLight,
        "linearLight" | "lLit" => BlendMode::LinearLight,
        "linearBurn" | "lbrn" => BlendMode::LinearBurn,
        "hardMix" | "hMix" => BlendMode::HardMix,
        "Drkn" | "dark" | "darkerColor" | "dkCl" => BlendMode::Darken,
        "Lghn" | "lite" | "lighterColor" | "lgCl" => BlendMode::Lighten,
        "H   " | "hue " => BlendMode::LchHue,
        "Strt" | "sat " => BlendMode::LchChroma,
        "Clr " | "colr" => BlendMode::LchColor,
        "Lmns" | "lum " => BlendMode::LchLightness,
        _ => BlendMode::Normal,
    }
}

pub fn blend_mode_to_desc_enum(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "Nrml",
        BlendMode::Multiply => "Mltp",
        BlendMode::Screen => "Scrn",
        BlendMode::Overlay => "Ovrl",
        BlendMode::SoftLight => "SftL",
        BlendMode::HardLight => "HrdL",
        BlendMode::Dodge => "CDdg",
        BlendMode::Burn => "CBrn",
        BlendMode::Divide => "divide",
        BlendMode::Addition => "linearDodge",
        BlendMode::Subtract => "subtract",
        BlendMode::Difference => "Dfrn",
        BlendMode::Exclusion => "Xclu",
        BlendMode::GrainExtract | BlendMode::GrainMerge => "Ovrl",
        BlendMode::VividLight => "vividLight",
        BlendMode::PinLight => "pinLight",
        BlendMode::LinearLight => "linearLight",
        BlendMode::LinearBurn => "linearBurn",
        BlendMode::HardMix => "hardMix",
        BlendMode::Darken => "Drkn",
        BlendMode::Lighten => "Lghn",
        BlendMode::HsvHue | BlendMode::LchHue => "H   ",
        BlendMode::HsvSaturation | BlendMode::LchChroma => "Strt",
        BlendMode::HslColor | BlendMode::LchColor => "Clr ",
        BlendMode::HsvValue | BlendMode::LchLightness => "Lmns",
    }
}

fn hsv_to_srgb_f32(h_deg: f32, s_01: f32, v_01: f32) -> (f32, f32, f32) {
    let s = s_01.clamp(0.0, 1.0);
    let v = v_01.clamp(0.0, 1.0);
    if s <= 1e-6 {
        return (v, v, v);
    }
    let h = h_deg.rem_euclid(360.0) / 60.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

/// Convert Photoshop `ActionDescriptor` color (`RGBC`, `HSBC`, `CMYC`, `LbCl`, `Grsc`) to linear `PremulRgba` (opaque).
pub fn parse_desc_color(desc: &ActionDescriptor) -> PremulRgba {
    match desc.class_id.as_str() {
        "CMYC" => {
            let c = (desc.get_f64("Cyn ", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let m = (desc.get_f64("Mgnt", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let y = (desc.get_f64("Ylw ", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let k = (desc.get_f64("Blck", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let sr = (1.0 - c) * (1.0 - k);
            let sg = (1.0 - m) * (1.0 - k);
            let sb = (1.0 - y) * (1.0 - k);
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
        "LbCl" => {
            let l = desc.get_f64("Lmnc", 50.0) as f32;
            let a = desc.get_f64("A   ", 0.0) as f32;
            let b = desc.get_f64("B   ", 0.0) as f32;
            let [lr, lg, lb] = cielab_to_linear_rgb([l, a, b]);
            PremulRgba::from_straight_linear(lr.clamp(0.0, 1.0), lg.clamp(0.0, 1.0), lb.clamp(0.0, 1.0), 1.0)
        }
        "HSBC" => {
            let h = desc.get_f64("H   ", 0.0) as f32;
            let s = desc.get_f64("Strt", 0.0) as f32 / 100.0;
            let v = desc.get_f64("Brgh", 0.0) as f32 / 100.0;
            let (sr, sg, sb) = hsv_to_srgb_f32(h, s, v);
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
        "Grsc" => {
            // In PS `Grsc`, `"Gry "` is `0..100` black ink (`0` = white, `100` = black)
            let gry = (desc.get_f64("Gry ", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
            let v = 1.0 - gry;
            PremulRgba::from_perceptual_srgba(v, v, v, 1.0)
        }
        _ => {
            let r = desc.get_f64("Rd  ", 0.0).round().clamp(0.0, 255.0) as u8;
            let g = desc.get_f64("Grn ", 0.0).round().clamp(0.0, 255.0) as u8;
            let b = desc.get_f64("Bl  ", 0.0).round().clamp(0.0, 255.0) as u8;
            Srgb8([r, g, b, 255]).to_premul_linear()
        }
    }
}

pub fn encode_desc_color(c: PremulRgba) -> ActionDescriptor {
    let [lr, lg, lb, _] = c.to_straight_linear();
    let srgb = PremulRgba::from_straight_linear(lr, lg, lb, 1.0).to_srgb8_dithered(0, 0).0;
    let r = f64::from(srgb[0]);
    let g = f64::from(srgb[1]);
    let b = f64::from(srgb[2]);
    let mut d = ActionDescriptor::new("RGBC");
    d.push("Rd  ", DescValue::Doub(r));
    d.push("Grn ", DescValue::Doub(g));
    d.push("Bl  ", DescValue::Doub(b));
    d
}

/// Convert legacy 10-byte PSD `u16[5]` color (`space, c1, c2, c3, c4`) to linear `PremulRgba`.
pub fn parse_legacy_psd_color(raw: &[u16; 5]) -> PremulRgba {
    match raw[0] {
        1 => {
            // HSB: `0..65535`
            let h = (f32::from(raw[1]) / 65535.0) * 360.0;
            let s = f32::from(raw[2]) / 65535.0;
            let v = f32::from(raw[3]) / 65535.0;
            let (sr, sg, sb) = hsv_to_srgb_f32(h, s, v);
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
        2 => {
            // CMYK: `0` = 100% ink, `65535` = 0% ink
            let w_c = f32::from(raw[1]) / 65535.0;
            let w_m = f32::from(raw[2]) / 65535.0;
            let w_y = f32::from(raw[3]) / 65535.0;
            let w_k = f32::from(raw[4]) / 65535.0;
            PremulRgba::from_perceptual_srgba(w_c * w_k, w_m * w_k, w_y * w_k, 1.0)
        }
        7 => {
            // CIE Lab: L in `0..10000`, a/b signed `i16` in `-12800..12700`
            let l = f32::from(raw[1]) / 100.0;
            let a = f32::from(raw[2] as i16) / 100.0;
            let b = f32::from(raw[3] as i16) / 100.0;
            let [lr, lg, lb] = cielab_to_linear_rgb([l, a, b]);
            PremulRgba::from_straight_linear(lr.clamp(0.0, 1.0), lg.clamp(0.0, 1.0), lb.clamp(0.0, 1.0), 1.0)
        }
        8 => {
            // Grayscale: `0..10000` (`0` = white, `10000` = black)
            let g = if raw[1] <= 10_000 {
                1.0 - (f32::from(raw[1]) / 10_000.0)
            } else {
                f32::from(raw[1]) / 65535.0
            };
            let v = g.clamp(0.0, 1.0);
            PremulRgba::from_perceptual_srgba(v, v, v, 1.0)
        }
        _ => {
            // RGB (`0`): `0..65535` sRGB
            let sr = f32::from(raw[1]) / 65535.0;
            let sg = f32::from(raw[2]) / 65535.0;
            let sb = f32::from(raw[3]) / 65535.0;
            PremulRgba::from_perceptual_srgba(sr, sg, sb, 1.0)
        }
    }
}

/// Parse Photoshop `"Grad"` (`Grdn`) object (`Clrs` `0..4096` color stops + `Trns` `0..4096` opacity stops) into unified `(t, PremulRgba)` stops.
pub fn parse_desc_gradient_stops(grad_desc: &ActionDescriptor) -> Vec<(f32, PremulRgba)> {
    let mut color_stops: Vec<(f32, [f32; 3], f32)> = Vec::new();
    if let Some(clrs) = grad_desc.get_list("Clrs") {
        for item in clrs {
            if let DescValue::Objc(cs) = item {
                let lctn = (cs.get_f64("Lctn", 0.0) as f32 / 4096.0).clamp(0.0, 1.0);
                let mdpn = (cs.get_f64("Mdpn", 50.0) as f32 / 100.0).clamp(0.05, 0.95);
                let c = cs
                    .get_objc("Clr ")
                    .map(parse_desc_color)
                    .unwrap_or_else(|| Srgb8::WHITE.to_premul_linear());
                let [r, g, b, _] = c.to_perceptual_srgba();
                color_stops.push((lctn, [r, g, b], mdpn));
            }
        }
    }
    color_stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if color_stops.is_empty() {
        color_stops.push((0.0, [0.0, 0.0, 0.0], 0.5));
        color_stops.push((1.0, [1.0, 1.0, 1.0], 0.5));
    }

    let mut alpha_stops: Vec<(f32, f32, f32)> = Vec::new();
    if let Some(trns) = grad_desc.get_list("Trns") {
        for item in trns {
            if let DescValue::Objc(ts) = item {
                let lctn = (ts.get_f64("Lctn", 0.0) as f32 / 4096.0).clamp(0.0, 1.0);
                let mdpn = (ts.get_f64("Mdpn", 50.0) as f32 / 100.0).clamp(0.05, 0.95);
                let op = (ts.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
                alpha_stops.push((lctn, op, mdpn));
            }
        }
    }
    alpha_stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if alpha_stops.is_empty() {
        alpha_stops.push((0.0, 1.0, 0.5));
        alpha_stops.push((1.0, 1.0, 0.5));
    }

    // Merge all knot locations (plus midpoint knots when `|mdpn - 0.5| > 0.02`) into unified stops
    let mut knots: Vec<f32> = Vec::new();
    for i in 0..color_stops.len() {
        knots.push(color_stops[i].0);
        if i + 1 < color_stops.len() && (color_stops[i].2 - 0.5).abs() > 0.02 {
            let mid_t = color_stops[i].0 + (color_stops[i + 1].0 - color_stops[i].0) * color_stops[i].2;
            knots.push(mid_t);
        }
    }
    for i in 0..alpha_stops.len() {
        knots.push(alpha_stops[i].0);
        if i + 1 < alpha_stops.len() && (alpha_stops[i].2 - 0.5).abs() > 0.02 {
            let mid_t = alpha_stops[i].0 + (alpha_stops[i + 1].0 - alpha_stops[i].0) * alpha_stops[i].2;
            knots.push(mid_t);
        }
    }
    knots.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    knots.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

    knots
        .into_iter()
        .map(|t| {
            let rgb = eval_rgb_stops_with_midpoint(&color_stops, t);
            let a = eval_scalar_stops_with_midpoint(&alpha_stops, t);
            (t, PremulRgba::from_perceptual_srgba(rgb[0], rgb[1], rgb[2], a))
        })
        .collect()
}

pub(crate) fn skew_midpoint(u: f32, mdpn: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if (mdpn - 0.5).abs() < 1e-3 || u <= 0.0 || u >= 1.0 {
        return u;
    }
    let exp = 0.5_f32.ln() / mdpn.clamp(0.05, 0.95).ln();
    u.powf(exp)
}

pub(crate) fn eval_rgb_stops_with_midpoint(stops: &[(f32, [f32; 3], f32)], t: f32) -> [f32; 3] {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let (t0, c0, mdpn) = w[0];
        let (t1, c1, _) = w[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let u = skew_midpoint((t - t0) / span, mdpn);
            return [
                c0[0] + (c1[0] - c0[0]) * u,
                c0[1] + (c1[1] - c0[1]) * u,
                c0[2] + (c1[2] - c0[2]) * u,
            ];
        }
    }
    last.1
}

pub(crate) fn eval_scalar_stops_with_midpoint(stops: &[(f32, f32, f32)], t: f32) -> f32 {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        let (t0, a0, mdpn) = w[0];
        let (t1, a1, _) = w[1];
        if t >= t0 && t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let u = skew_midpoint((t - t0) / span, mdpn);
            return a0 + (a1 - a0) * u;
        }
    }
    last.1
}

pub fn encode_desc_gradient(stops: &[(f32, PremulRgba)]) -> ActionDescriptor {
    let mut grad = ActionDescriptor::new("Grdn");
    grad.push("Nm  ", DescValue::Text("Strata Gradient".to_string()));
    grad.push(
        "GrdF",
        DescValue::Enum {
            type_id: "GrdF".to_string(),
            value: "CstS".to_string(),
        },
    );
    grad.push("Intr", DescValue::Doub(4096.0));

    let mut clrs = Vec::new();
    let mut trns = Vec::new();
    let fallback = [
        (0.0_f32, Srgb8::BLACK.to_premul_linear()),
        (1.0_f32, Srgb8::WHITE.to_premul_linear()),
    ];
    let src = if stops.is_empty() { fallback.as_slice() } else { stops };

    for &(t, col) in src {
        let lctn = (t.clamp(0.0, 1.0) * 4096.0).round() as i32;
        let [lr, lg, lb, a] = col.to_straight_linear();
        let opaque = PremulRgba::from_straight_linear(lr, lg, lb, 1.0);

        let mut cs = ActionDescriptor::new("Clrt");
        cs.push("Clr ", DescValue::Objc(encode_desc_color(opaque)));
        cs.push(
            "Type",
            DescValue::Enum {
                type_id: "Clry".to_string(),
                value: "UsrS".to_string(),
            },
        );
        cs.push("Lctn", DescValue::Long(lctn));
        cs.push("Mdpn", DescValue::Long(50));
        clrs.push(DescValue::Objc(cs));

        let mut ts = ActionDescriptor::new("TrnS");
        ts.push(
            "Opct",
            DescValue::UntF {
                unit: *b"#Prc",
                val: f64::from(a.clamp(0.0, 1.0) * 100.0),
            },
        );
        ts.push("Lctn", DescValue::Long(lctn));
        ts.push("Mdpn", DescValue::Long(50));
        trns.push(DescValue::Objc(ts));
    }

    grad.push("Clrs", DescValue::VlLs(clrs));
    grad.push("Trns", DescValue::VlLs(trns));
    grad
}

pub fn parse_desc_grad_kind(val: Option<&str>) -> StyleGradKind {
    match val {
        Some("Rdl ") => StyleGradKind::Radial,
        Some("Angl") => StyleGradKind::Angle,
        Some("Rflc") => StyleGradKind::Reflected,
        Some("Dmnd") => StyleGradKind::Diamond,
        _ => StyleGradKind::Linear,
    }
}

pub fn grad_kind_to_desc_enum(kind: StyleGradKind) -> &'static str {
    match kind {
        StyleGradKind::Linear => "Lnr ",
        StyleGradKind::Radial => "Rdl ",
        StyleGradKind::Angle => "Angl",
        StyleGradKind::Reflected => "Rflc",
        StyleGradKind::Diamond => "Dmnd",
    }
}

