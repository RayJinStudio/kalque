//! 1:1 port of GIMP `app/operations/gimpoperationpointfilter.c`, `gimpoperationbrightnesscontrast.c`,
//! `gimpoperationposterize.c`, `gimpoperationthreshold.c`, plus Channel Mixer, Exposure, Photo Filter & Black/White.

use crate::app::core::gimpbuffer::TileSurface;
use super::gimpoperationcolorbalance::{eval_color_balance_srgb, PsdColorBalanceSpec};
use super::gimpoperationcurves::{build_monotone_curve_lut, sample_lut_1024, PsdCurvesSpec};
use super::gimpoperationhuesaturation::{hsl_to_srgb, hue_ramp_weight, srgb_to_hsl, PsdHueSatSpec};
use super::gimpoperationlevels::PsdLevelsSpec;
use super::layer_modes::{PremulRgba, Srgb8};

/// PSD `"mixr"` Channel Mixer & Monochrome Mixer (`load_resource_ladj` lines 828–876 + `add_adjustment_layer` lines 3762–3795).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdChannelMixerSpec {
    pub monochrome: bool,
    /// `[r_gain, g_gain, b_gain, const_offset]` in `-2.0..=2.0` (`pct / 100.0`).
    pub red: [f32; 4],
    pub green: [f32; 4],
    pub blue: [f32; 4],
}

impl Default for PsdChannelMixerSpec {
    fn default() -> Self {
        Self {
            monochrome: false,
            red: [1.0, 0.0, 0.0, 0.0],
            green: [0.0, 1.0, 0.0, 0.0],
            blue: [0.0, 0.0, 1.0, 0.0],
        }
    }
}

/// PSD `"expA"` Exposure adjustment (`version = 1`, `exposure` in `-20..20`, `offset` in `-0.5..0.5`, `gamma` in `0.01..9.99`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdExposureSpec {
    pub exposure: f32,
    pub offset: f32,
    pub gamma_correction: f32,
}

impl Default for PsdExposureSpec {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            offset: 0.0,
            gamma_correction: 1.0,
        }
    }
}

/// PSD `"phfl"` Photo Filter adjustment (`color`, `density` in `0.0..=1.0`, `preserve_luminosity`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdPhotoFilterSpec {
    pub color: PremulRgba,
    pub density: f32,
    pub preserve_luminosity: bool,
}

/// PSD `"blwh"` Black & White 6-hue mixer (`Reds, Yellows, Greens, Cyans, Blues, Magentas` in `-2.0..=3.0`, optional tint).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PsdBlackWhiteSpec {
    /// `[reds, yellows, greens, cyans, blues, magentas]`, default `[0.4, 0.6, 0.4, 0.6, 0.2, 0.8]`.
    pub weights: [f32; 6],
    pub use_tint: bool,
    pub tint_color: PremulRgba,
}

impl Default for PsdBlackWhiteSpec {
    fn default() -> Self {
        Self {
            weights: [0.40, 0.60, 0.40, 0.60, 0.20, 0.80],
            use_tint: false,
            tint_color: Srgb8([225, 211, 179, 255]).to_premul_linear(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AdjustmentSpec {
    Levels(PsdLevelsSpec),
    Curves(PsdCurvesSpec),
    HueSaturation(PsdHueSatSpec),
    ColorBalance(PsdColorBalanceSpec),
    ChannelMixer(PsdChannelMixerSpec),
    Exposure(PsdExposureSpec),
    PhotoFilter(PsdPhotoFilterSpec),
    BlackWhite(PsdBlackWhiteSpec),
    BrightnessContrast { brightness: f32, contrast: f32 },
    Invert,
    Posterize { levels: u16 },
    Threshold { level: u8 },
}

impl AdjustmentSpec {
    pub fn psd_key(&self) -> &'static [u8; 4] {
        match self {
            Self::Levels(_) => b"levl",
            Self::Curves(_) => b"curv",
            Self::HueSaturation(_) => b"hue2",
            Self::ColorBalance(_) => b"blnc",
            Self::ChannelMixer(_) => b"mixr",
            Self::Exposure(_) => b"expA",
            Self::PhotoFilter(_) => b"phfl",
            Self::BlackWhite(_) => b"blwh",
            Self::BrightnessContrast { .. } => b"brit",
            Self::Invert => b"nvrt",
            Self::Posterize { .. } => b"post",
            Self::Threshold { .. } => b"thrs",
        }
    }

    pub fn summary_tag(&self) -> &'static str {
        match self {
            Self::Levels(_) => "adj:levl",
            Self::Curves(_) => "adj:curv",
            Self::HueSaturation(_) => "adj:hue2",
            Self::ColorBalance(_) => "adj:blnc",
            Self::ChannelMixer(_) => "adj:mixr",
            Self::Exposure(_) => "adj:expA",
            Self::PhotoFilter(_) => "adj:phfl",
            Self::BlackWhite(_) => "adj:blwh",
            Self::BrightnessContrast { .. } => "adj:brit",
            Self::Invert => "adj:nvrt",
            Self::Posterize { .. } => "adj:post",
            Self::Threshold { .. } => "adj:thrs",
        }
    }
}


enum CompiledAdjustment<'a> {
    Levels(&'a PsdLevelsSpec),
    Curves {
        lut_master: Box<[f32; 1024]>,
        lut_r: Box<[f32; 1024]>,
        lut_g: Box<[f32; 1024]>,
        lut_b: Box<[f32; 1024]>,
    },
    HueSat(&'a PsdHueSatSpec),
    ColorBalance(&'a PsdColorBalanceSpec),
    ChannelMixer(&'a PsdChannelMixerSpec),
    Exposure(&'a PsdExposureSpec),
    PhotoFilter(&'a PsdPhotoFilterSpec),
    BlackWhite(&'a PsdBlackWhiteSpec),
    BrightnessContrast { brightness: f32, contrast: f32 },
    Invert,
    Posterize { step: f32 },
    Threshold { thresh: f32 },
}

impl<'a> CompiledAdjustment<'a> {
    fn compile(spec: &'a AdjustmentSpec) -> Self {
        match spec {
            AdjustmentSpec::Levels(s) => Self::Levels(s),
            AdjustmentSpec::Curves(s) => Self::Curves {
                lut_master: Box::new(build_monotone_curve_lut(&s.curves[0])),
                lut_r: Box::new(build_monotone_curve_lut(&s.curves[1])),
                lut_g: Box::new(build_monotone_curve_lut(&s.curves[2])),
                lut_b: Box::new(build_monotone_curve_lut(&s.curves[3])),
            },
            AdjustmentSpec::HueSaturation(s) => Self::HueSat(s),
            AdjustmentSpec::ColorBalance(s) => Self::ColorBalance(s),
            AdjustmentSpec::ChannelMixer(s) => Self::ChannelMixer(s),
            AdjustmentSpec::Exposure(s) => Self::Exposure(s),
            AdjustmentSpec::PhotoFilter(s) => Self::PhotoFilter(s),
            AdjustmentSpec::BlackWhite(s) => Self::BlackWhite(s),
            AdjustmentSpec::BrightnessContrast { brightness, contrast } => Self::BrightnessContrast {
                brightness: *brightness,
                contrast: *contrast,
            },
            AdjustmentSpec::Invert => Self::Invert,
            AdjustmentSpec::Posterize { levels } => Self::Posterize {
                step: ((*levels).max(2) - 1) as f32,
            },
            AdjustmentSpec::Threshold { level } => Self::Threshold {
                thresh: f32::from(*level) / 255.0,
            },
        }
    }

    #[inline]
    fn eval_pixel(&self, backdrop: PremulRgba) -> PremulRgba {
        let [sr, sg, sb, sa] = backdrop.to_perceptual_srgba();
        if sa <= 1e-6 {
            return backdrop;
        }
        let [nr, ng, nb] = match self {
            Self::Levels(spec) => {
                // GIMP `gimpoperationlevels.c`: individual R/G/B (`1..=3`) first, then Master (`0`)!
                let r1 = spec.channels[1].eval_01(sr);
                let g1 = spec.channels[2].eval_01(sg);
                let b1 = spec.channels[3].eval_01(sb);
                [
                    spec.channels[0].eval_01(r1),
                    spec.channels[0].eval_01(g1),
                    spec.channels[0].eval_01(b1),
                ]
            }
            Self::Curves {
                lut_master,
                lut_r,
                lut_g,
                lut_b,
            } => {
                let r1 = sample_lut_1024(lut_r, sr);
                let g1 = sample_lut_1024(lut_g, sg);
                let b1 = sample_lut_1024(lut_b, sb);
                [
                    sample_lut_1024(lut_master, r1),
                    sample_lut_1024(lut_master, g1),
                    sample_lut_1024(lut_master, b1),
                ]
            }
            Self::HueSat(spec) => {
                if spec.is_colorize {
                    // GIMP `gimpoperationcolorize.c`: linear Rec.709 luminance -> lightness shift -> perceptual HSL
                    let [lr, lg, lb, _] = backdrop.to_straight_linear();
                    let mut lum = (0.2126 * lr + 0.7152 * lg + 0.0722 * lb).clamp(0.0, 1.0);
                    let l_adj = spec.colorize[2];
                    if l_adj > 0.0 {
                        lum = lum * (1.0 - l_adj) + l_adj;
                    } else if l_adj < 0.0 {
                        lum *= l_adj + 1.0;
                    }
                    hsl_to_srgb(spec.colorize[0] / 360.0, spec.colorize[1], lum)
                } else {
                    let mut hsl = srgb_to_hsl(sr, sg, sb);
                    if hsl[1] <= 1e-5 {
                        // Achromatic (`map_lightness_achromatic` in GIMP `gimpoperationhuesaturation.c`)
                        let v = spec.master[2];
                        hsl[2] = if v < 0.0 {
                            hsl[2] * (v + 1.0)
                        } else {
                            hsl[2] + v * (1.0 - hsl[2])
                        };
                        [hsl[2], hsl[2], hsl[2]]
                    } else {
                        let h_deg = hsl[0] * 360.0;
                        let mut dh = spec.master[0];
                        let mut ds = spec.master[1];
                        let mut dl = spec.master[2];
                        for r in 0..6 {
                            let w = hue_ramp_weight(h_deg, spec.ramps[r]);
                            if w > 1e-5 {
                                dh += spec.ranges[r][0] * w;
                                ds += spec.ranges[r][1] * w;
                                dl += spec.ranges[r][2] * w;
                            }
                        }
                        hsl[0] = (hsl[0] + dh / 360.0).rem_euclid(1.0);
                        hsl[1] = (hsl[1] * (ds + 1.0)).clamp(0.0, 1.0);
                        hsl[2] = if dl < 0.0 {
                            (hsl[2] * (dl + 1.0)).clamp(0.0, 1.0)
                        } else {
                            (hsl[2] + dl * (1.0 - hsl[2])).clamp(0.0, 1.0)
                        };
                        hsl_to_srgb(hsl[0], hsl[1], hsl[2])
                    }
                }
            }
            Self::ColorBalance(spec) => eval_color_balance_srgb(sr, sg, sb, spec),
            Self::ChannelMixer(spec) => {
                if spec.monochrome {
                    let g = (sr * spec.red[0] + sg * spec.red[1] + sb * spec.red[2] + spec.red[3])
                        .clamp(0.0, 1.0);
                    [g, g, g]
                } else {
                    [
                        (sr * spec.red[0] + sg * spec.red[1] + sb * spec.red[2] + spec.red[3])
                            .clamp(0.0, 1.0),
                        (sr * spec.green[0]
                            + sg * spec.green[1]
                            + sb * spec.green[2]
                            + spec.green[3])
                            .clamp(0.0, 1.0),
                        (sr * spec.blue[0] + sg * spec.blue[1] + sb * spec.blue[2] + spec.blue[3])
                            .clamp(0.0, 1.0),
                    ]
                }
            }
            Self::Exposure(spec) => {
                let gain = 2.0_f32.powf(spec.exposure);
                let inv_g = 1.0 / spec.gamma_correction.clamp(0.01, 9.99);
                let map_e = |c: f32| -> f32 {
                    let lin = (c * gain + spec.offset).max(0.0);
                    lin.powf(inv_g).clamp(0.0, 1.0)
                };
                [map_e(sr), map_e(sg), map_e(sb)]
            }
            Self::PhotoFilter(spec) => {
                let [fr, fg, fb, _] = spec.color.to_perceptual_srgba();
                let d = spec.density.clamp(0.0, 1.0);
                let mr = sr * (1.0 - d + d * fr);
                let mg = sg * (1.0 - d + d * fg);
                let mb = sb * (1.0 - d + d * fb);
                if spec.preserve_luminosity {
                    let orig_l = srgb_to_hsl(sr, sg, sb)[2];
                    let new_hsl = srgb_to_hsl(mr, mg, mb);
                    hsl_to_srgb(new_hsl[0], new_hsl[1], orig_l)
                } else {
                    [mr.clamp(0.0, 1.0), mg.clamp(0.0, 1.0), mb.clamp(0.0, 1.0)]
                }
            }
            Self::BlackWhite(spec) => {
                let hsl = srgb_to_hsl(sr, sg, sb);
                let max_c = sr.max(sg).max(sb);
                let min_c = sr.min(sg).min(sb);
                let chroma = max_c - min_c;
                let mut gray = min_c;
                if chroma > 1e-6 {
                    let h_deg = hsl[0] * 360.0;
                    let sector = (h_deg / 60.0).floor() as usize % 6;
                    let frac = (h_deg / 60.0) - (h_deg / 60.0).floor();
                    let w0 = spec.weights[sector];
                    let w1 = spec.weights[(sector + 1) % 6];
                    let w = w0 + (w1 - w0) * frac;
                    gray = (min_c + chroma * w).clamp(0.0, 1.0);
                }
                if spec.use_tint {
                    let [tr, tg, tb, _] = spec.tint_color.to_perceptual_srgba();
                    let thsl = srgb_to_hsl(tr, tg, tb);
                    hsl_to_srgb(thsl[0], thsl[1], gray)
                } else {
                    [gray, gray, gray]
                }
            }
            Self::BrightnessContrast { brightness, contrast } => {
                let apply_bc = |v: f32| -> f32 {
                    let b = if *brightness < 0.0 {
                        v * (1.0 + *brightness)
                    } else {
                        v + (1.0 - v) * *brightness
                    };
                    let slant = ((*contrast + 1.0) * std::f32::consts::FRAC_PI_4).tan();
                    ((b - 0.5) * slant + 0.5).clamp(0.0, 1.0)
                };
                [apply_bc(sr), apply_bc(sg), apply_bc(sb)]
            }
            Self::Invert => [1.0 - sr, 1.0 - sg, 1.0 - sb],
            Self::Posterize { step } => [
                ((sr * *step).round() / *step).clamp(0.0, 1.0),
                ((sg * *step).round() / *step).clamp(0.0, 1.0),
                ((sb * *step).round() / *step).clamp(0.0, 1.0),
            ],
            Self::Threshold { thresh } => {
                let lum = 0.299 * sr + 0.587 * sg + 0.114 * sb;
                let v = if lum >= *thresh { 1.0 } else { 0.0 };
                [v, v, v]
            }
        };
        PremulRgba::from_perceptual_srgba(nr, ng, nb, sa)
    }
}

/// Apply `AdjustmentSpec` onto `target` surface in-place, modulated by `mask_surf` alpha (at `(mask_x, mask_y)`),
/// `effective_opacity` (`opacity * fill_opacity`), and `blend_mode`!
pub fn apply_adjustment_onto_surface(
    target: &mut TileSurface,
    spec: &AdjustmentSpec,
    mask_surf: Option<(&TileSurface, i32, i32)>,
    effective_opacity: f32,
    blend_mode: crate::color::BlendMode,
) {
    let op = effective_opacity.clamp(0.0, 1.0);
    if op <= 1e-6 {
        return;
    }
    let compiled = CompiledAdjustment::compile(spec);

    // Restrict iteration to mask bounds if a mask is supplied, else full `target` bounds
    let (x0, y0, x1, y1) = if let Some((ms, mx, my)) = mask_surf {
        (
            mx.max(0),
            my.max(0),
            (mx + ms.width as i32).min(target.width as i32),
            (my + ms.height as i32).min(target.height as i32),
        )
    } else {
        (0, 0, target.width as i32, target.height as i32)
    };

    for y in y0..y1 {
        for x in x0..x1 {
            let mask_a = if let Some((ms, mx, my)) = mask_surf {
                ms.get(x - mx, y - my).0[3].clamp(0.0, 1.0)
            } else {
                1.0
            };
            let w = mask_a * op;
            if w <= 1e-6 {
                continue;
            }
            let orig = target.get(x, y);
            if orig.0[3] <= 1e-6 {
                continue;
            }
            let adjusted = compiled.eval_pixel(orig);
            let out = if matches!(blend_mode, crate::color::BlendMode::Normal) {
                PremulRgba([
                    orig.0[0] + (adjusted.0[0] - orig.0[0]) * w,
                    orig.0[1] + (adjusted.0[1] - orig.0[1]) * w,
                    orig.0[2] + (adjusted.0[2] - orig.0[2]) * w,
                    orig.0[3],
                ])
            } else {
                let blended = blend_mode.composite_layer(adjusted.scale_alpha(w), orig);
                let [r, g, b, _] = blended.to_straight_linear();
                PremulRgba::from_straight_linear(r, g, b, orig.0[3])
            };
            target.set(x, y, out);
        }
    }
}

