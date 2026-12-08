//! 1:1 port of GIMP `app/core/gimpdynamics.c` & `gimpdynamicsoutput.c`:
//! Multi-input brush dynamics mapping (`Pressure`, `Velocity`, `Direction`, `Fade`, `Random`)
//! onto dab `Size`, `Opacity`, `Hardness`, `Angle`, `Scatter`, and `Color` gradient stops.

use crate::app::operations::layer_modes::PremulRgba;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DynamicsSource {
    Fade,
    Pressure,
    Velocity,
    Direction,
    Random,
}

impl DynamicsSource {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fade" | "distance" => Ok(Self::Fade),
            "pressure" | "pen" => Ok(Self::Pressure),
            "velocity" | "speed" => Ok(Self::Velocity),
            "direction" | "angle" => Ok(Self::Direction),
            "random" | "rand" | "jitter" => Ok(Self::Random),
            _ => Err(format!(
                "Unknown dynamics color source '{s}', expected fade|pressure|velocity|direction|random"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FadeRepeat {
    Clamp,
    Sawtooth,
    Triangular,
}

impl FadeRepeat {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "clamp" | "none" | "once" => Ok(Self::Clamp),
            "repeat" | "sawtooth" | "loop" => Ok(Self::Sawtooth),
            "triangular" | "bounce" | "pingpong" => Ok(Self::Triangular),
            _ => Err(format!(
                "Unknown fade repeat mode '{s}', expected clamp|repeat|triangular"
            )),
        }
    }
}

/// Parametric GIMP Paint Dynamics matrix (`dynamics(...)` in `Kalque-Pipe`).
/// Positive modulation weights (`0.0..=1.0`) scale the output proportionally with the input;
/// negative weights (`-1.0..0.0`) invert the response (e.g. `velocity_size = -0.5` thins fast strokes!).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaintDynamicsSpec {
    pub pressure_size: f32,
    pub pressure_opacity: f32,
    pub pressure_hardness: f32,
    pub velocity_size: f32,
    pub velocity_opacity: f32,
    pub fade_size: f32,
    pub fade_opacity: f32,
    pub fade_px: f32,
    pub fade_repeat: FadeRepeat,
    pub random_size: f32,
    pub random_opacity: f32,
    pub random_hardness: f32,
    pub random_angle: f32,
    pub direction_angle: bool,
    /// Perpendicular scatter offset in multiples of brush radius (`0.0..=4.0`).
    pub scatter: f32,
    /// Optional custom pressure profile `[(u, p), ...]` along `u in [0, 1]`.
    pub pressure_curve: Vec<(f32, f32)>,
    /// Optional GIMP Color-from-Gradient stops `[(t, color), ...]`.
    pub color_stops: Vec<(f32, PremulRgba)>,
    pub color_source: DynamicsSource,
}

impl Default for PaintDynamicsSpec {
    fn default() -> Self {
        Self {
            pressure_size: 0.0,
            pressure_opacity: 0.0,
            pressure_hardness: 0.0,
            velocity_size: 0.0,
            velocity_opacity: 0.0,
            fade_size: 0.0,
            fade_opacity: 0.0,
            fade_px: 200.0,
            fade_repeat: FadeRepeat::Clamp,
            random_size: 0.0,
            random_opacity: 0.0,
            random_hardness: 0.0,
            random_angle: 0.0,
            direction_angle: false,
            scatter: 0.0,
            pressure_curve: Vec::new(),
            color_stops: Vec::new(),
            color_source: DynamicsSource::Fade,
        }
    }
}

/// Evaluated per-dab multipliers returned by `PaintDynamicsSpec::evaluate`.
#[derive(Debug, Clone, Copy)]
pub struct DabDynamics {
    pub size_mult: f32,
    pub opacity_mult: f32,
    pub hardness_override: Option<f32>,
    pub angle_offset_rad: f32,
    pub scatter_normal_mult: f32,
    pub color_override: Option<PremulRgba>,
}

impl Default for DabDynamics {
    fn default() -> Self {
        Self {
            size_mult: 1.0,
            opacity_mult: 1.0,
            hardness_override: None,
            angle_offset_rad: 0.0,
            scatter_normal_mult: 0.0,
            color_override: None,
        }
    }
}

impl PaintDynamicsSpec {
    /// Construct a named GIMP-style preset (`"pressure"`, `"calligraphy"`, `"watercolor"`, `"fade"`, `"scatter"`).
    pub fn from_preset(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "basic" => Ok(Self::default()),
            "pressure" | "pen" => Ok(Self {
                pressure_size: 0.75,
                pressure_opacity: 0.65,
                ..Self::default()
            }),
            "calligraphy" | "nib" | "ink" => Ok(Self {
                pressure_size: 0.45,
                velocity_size: -0.55,
                direction_angle: true,
                ..Self::default()
            }),
            "watercolor" | "wet" => Ok(Self {
                pressure_size: 0.50,
                pressure_opacity: 0.60,
                fade_opacity: 0.45,
                fade_px: 260.0,
                random_size: 0.12,
                random_opacity: 0.15,
                ..Self::default()
            }),
            "fade" | "taper_fade" => Ok(Self {
                fade_size: 0.85,
                fade_opacity: 0.85,
                fade_px: 180.0,
                ..Self::default()
            }),
            "scatter" | "confetti" => Ok(Self {
                random_size: 0.45,
                random_opacity: 0.35,
                random_angle: 1.0,
                scatter: 1.2,
                ..Self::default()
            }),
            other => Err(format!(
                "Unknown dynamics preset '{other}', expected off|pressure|calligraphy|watercolor|fade|scatter"
            )),
        }
    }

    /// Evaluate simulated or curve-driven pen pressure `0.0..=1.0` at normalized stroke progress `u`.
    pub fn eval_pressure(&self, u: f32) -> f32 {
        let uc = u.clamp(0.0, 1.0);
        if !self.pressure_curve.is_empty() {
            return sample_piecewise_linear(&self.pressure_curve, uc).clamp(0.0, 1.0);
        }
        // Natural human pen-pressure arch: smooth ease-in, sustained middle plateau, smooth release
        let s = (std::f32::consts::PI * uc).sin().max(0.0);
        (0.15 + 0.85 * s.powf(0.55)).clamp(0.0, 1.0)
    }

    /// Evaluate fade factor `1.0 -> 0.0` (1.0 at stroke start, decaying to 0.0 over `fade_px`).
    pub fn eval_fade(&self, dist_px: f32) -> f32 {
        let len = self.fade_px.max(1.0);
        let t = (dist_px.max(0.0)) / len;
        let prog = match self.fade_repeat {
            FadeRepeat::Clamp => t.clamp(0.0, 1.0),
            FadeRepeat::Sawtooth => t.fract(),
            FadeRepeat::Triangular => {
                let period = t.rem_euclid(2.0);
                if period <= 1.0 {
                    period
                } else {
                    2.0 - period
                }
            }
        };
        (1.0 - prog).clamp(0.0, 1.0)
    }

    /// Evaluate all dynamics outputs for a single dab.
    /// `rand_vals` provides 4 deterministic uniform `[0, 1]` random floats `[r_sz, r_op, r_ang, r_sc]`.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &self,
        u: f32,
        dist_px: f32,
        velocity: f32,
        tangent_rad: f32,
        base_hardness: f32,
        rand_vals: [f32; 4],
    ) -> DabDynamics {
        let pressure = self.eval_pressure(u);
        let fade = self.eval_fade(dist_px);
        let vel = velocity.clamp(0.0, 1.0);

        let sz = apply_signed_mod(1.0, self.pressure_size, pressure)
            * apply_signed_mod(1.0, self.velocity_size, vel)
            * apply_signed_mod(1.0, self.fade_size, fade)
            * (1.0 - self.random_size.clamp(0.0, 1.0) * (1.0 - rand_vals[0]));

        let op = apply_signed_mod(1.0, self.pressure_opacity, pressure)
            * apply_signed_mod(1.0, self.velocity_opacity, vel)
            * apply_signed_mod(1.0, self.fade_opacity, fade)
            * (1.0 - self.random_opacity.clamp(0.0, 1.0) * (1.0 - rand_vals[1]));

        let hardness_override = if self.pressure_hardness.abs() > 1e-4 || self.random_hardness.abs() > 1e-4 {
            let mut h = base_hardness;
            if self.pressure_hardness.abs() > 1e-4 {
                h = (h + self.pressure_hardness * (pressure - 0.5) * 2.0).clamp(0.0, 1.0);
            }
            if self.random_hardness.abs() > 1e-4 {
                h = (h + self.random_hardness * (rand_vals[0] * 2.0 - 1.0)).clamp(0.0, 1.0);
            }
            Some(h)
        } else {
            None
        };

        let mut angle_offset_rad = if self.direction_angle { tangent_rad } else { 0.0 };
        if self.random_angle > 1e-4 {
            angle_offset_rad += (rand_vals[2] * 2.0 - 1.0) * std::f32::consts::PI * self.random_angle.clamp(0.0, 1.0);
        }

        let scatter_normal_mult = if self.scatter > 1e-4 {
            (rand_vals[3] * 2.0 - 1.0) * self.scatter
        } else {
            0.0
        };

        let color_override = if !self.color_stops.is_empty() {
            let ct = match self.color_source {
                DynamicsSource::Fade => 1.0 - fade,
                DynamicsSource::Pressure => pressure,
                DynamicsSource::Velocity => vel,
                DynamicsSource::Direction => {
                    (tangent_rad.rem_euclid(std::f32::consts::TAU)) / std::f32::consts::TAU
                }
                DynamicsSource::Random => rand_vals[1],
            };
            Some(sample_color_stops(&self.color_stops, ct))
        } else {
            None
        };

        DabDynamics {
            size_mult: sz.clamp(0.04, 4.0),
            opacity_mult: op.clamp(0.0, 1.0),
            hardness_override,
            angle_offset_rad,
            scatter_normal_mult,
            color_override,
        }
    }
}

#[inline]
fn apply_signed_mod(base: f32, weight: f32, input_01: f32) -> f32 {
    let w = weight.clamp(-1.0, 1.0);
    if w.abs() < 1e-5 {
        base
    } else if w > 0.0 {
        base * ((1.0 - w) + w * input_01)
    } else {
        let aw = -w;
        base * ((1.0 - aw) + aw * (1.0 - input_01))
    }
}

fn sample_piecewise_linear(pts: &[(f32, f32)], x: f32) -> f32 {
    if pts.is_empty() {
        return 1.0;
    }
    if x <= pts[0].0 {
        return pts[0].1;
    }
    let last = pts[pts.len() - 1];
    if x >= last.0 {
        return last.1;
    }
    for w in pts.windows(2) {
        if x >= w[0].0 && x <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-5);
            let t = (x - w[0].0) / span;
            return w[0].1 + (w[1].1 - w[0].1) * t;
        }
    }
    last.1
}

fn sample_color_stops(stops: &[(f32, PremulRgba)], t: f32) -> PremulRgba {
    let tc = t.clamp(0.0, 1.0);
    if stops.len() == 1 || tc <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if tc >= last.0 {
        return last.1;
    }
    for w in stops.windows(2) {
        if tc >= w[0].0 && tc <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-5);
            let f = ((tc - w[0].0) / span).clamp(0.0, 1.0);
            return w[0].1.lerp(w[1].1, f);
        }
    }
    last.1
}
