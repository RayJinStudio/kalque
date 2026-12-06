//! PSD Adjustment Layers (`levl`, `curv`, `hue2`/`hue `, `blnc`, plus `brit`/`nvrt`/`post`/`thrs`)
//! and Bezier Vector Masks & Vector Shape Layers (`vmsk` / `vsms` 26-byte `8.24` fixed-point path records + `vscg` / `vstk`).
//!
//! Clean-room Rust implementation modeled 1-to-1 on GNOME GIMP's `plug-ins/file-psd/`
//! (`load_resource_ladj`, `load_resource_lvmk`, `load_resource_lvsk`, `add_adjustment_layer`, `get_layer_path`)
//! and `app/operations/` (`gimpoperationlevels.c`, `gimpoperationcurves.c`, `gimpoperationhuesaturation.c`,
//! `gimpoperationcolorize.c`, `gimpoperationcolorbalance.c`).

use crate::color::{PremulRgba, Srgb8};
use crate::psd_fx::{
    decode_action_descriptor_endian, encode_action_descriptor, parse_desc_blend_mode,
    parse_desc_color, parse_desc_grad_kind, parse_desc_gradient_stops, ActionDescriptor, DescValue,
    StrokePosition, StrokeStyle, StyleFill,
};
use crate::tile::TileSurface;

// ============================================================================
// 1. Adjustment Layer Specifications (`levl`, `curv`, `hue2`, `blnc`, ...)
// ============================================================================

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

#[derive(Debug, Clone, PartialEq)]
pub struct PsdCurvesSpec {
    /// `[0] = Master RGB`, `[1] = Red`, `[2] = Green`, `[3] = Blue`; each stores `(input_0_255, output_0_255)` knots.
    pub curves: [Vec<(f32, f32)>; 4],
}

impl Default for PsdCurvesSpec {
    fn default() -> Self {
        let id = vec![(0.0, 0.0), (255.0, 255.0)];
        Self {
            curves: [id.clone(), id.clone(), id.clone(), id],
        }
    }
}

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

// ============================================================================
// 2. Binary Parsers & Encoders for `levl`, `curv`, `hue2`/`hue `, `blnc`, ...
// ============================================================================

fn read_i16_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<i16, String> {
    if off + 2 > buf.len() {
        return Err("Unexpected EOF reading i16 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        i16::from_le_bytes([buf[off], buf[off + 1]])
    } else {
        i16::from_be_bytes([buf[off], buf[off + 1]])
    })
}

fn read_u16_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<u16, String> {
    if off + 2 > buf.len() {
        return Err("Unexpected EOF reading u16 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        u16::from_le_bytes([buf[off], buf[off + 1]])
    } else {
        u16::from_be_bytes([buf[off], buf[off + 1]])
    })
}

fn read_u32_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<u32, String> {
    if off + 4 > buf.len() {
        return Err("Unexpected EOF reading u32 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    } else {
        u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    })
}

fn read_f32_end_at(buf: &[u8], off: usize, ibm_pc: bool) -> Result<f32, String> {
    if off + 4 > buf.len() {
        return Err("Unexpected EOF reading f32 in PSD adjustment block".to_string());
    }
    Ok(if ibm_pc {
        f32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    } else {
        f32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    })
}

/// Parse `"levl"` Adjustment Layer block (`version: i16 = 2` + `4 * 10` bytes `[in_floor, in_ceil, out_floor, out_ceil, gamma_x100]`).
pub fn parse_levl_block(buf: &[u8]) -> Result<PsdLevelsSpec, String> {
    parse_levl_block_endian(buf, false)
}

pub fn parse_levl_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdLevelsSpec, String> {
    if buf.len() < 42 {
        return Err(format!("PSD levl block shorter than 42 bytes ({})", buf.len()));
    }
    let _version = read_i16_end_at(buf, 0, ibm_pc)?;
    let mut channels = [LevelsChannel::default(); 4];
    for (i, ch) in channels.iter_mut().enumerate() {
        let base = 2 + i * 10;
        let in_floor = read_i16_end_at(buf, base, ibm_pc)?.clamp(0, 253) as f32;
        let in_ceil = read_i16_end_at(buf, base + 2, ibm_pc)?.clamp(2, 255) as f32;
        let out_floor = read_i16_end_at(buf, base + 4, ibm_pc)?.clamp(0, 255) as f32;
        let out_ceil = read_i16_end_at(buf, base + 6, ibm_pc)?.clamp(0, 255) as f32;
        let gamma_raw = read_u16_end_at(buf, base + 8, ibm_pc)?;
        let gamma = (f32::from(gamma_raw) / 100.0).clamp(0.10, 9.99);
        *ch = LevelsChannel {
            in_floor,
            in_ceil: in_ceil.max(in_floor + 2.0),
            out_floor,
            out_ceil,
            gamma,
        };
    }
    Ok(PsdLevelsSpec { channels })
}

/// Encode `"levl"` Adjustment Layer block (`292` bytes: `version = 2` + `29 * 10` channel records, matching GIMP's 292-byte expectation!).
pub fn encode_levl_block(spec: &PsdLevelsSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(292);
    out.extend_from_slice(&2_i16.to_be_bytes()); // version = 2
    for idx in 0..29 {
        let ch = if idx < 4 {
            spec.channels[idx]
        } else {
            LevelsChannel::default()
        };
        out.extend_from_slice(&(ch.in_floor.round().clamp(0.0, 253.0) as i16).to_be_bytes());
        out.extend_from_slice(&(ch.in_ceil.round().clamp(2.0, 255.0) as i16).to_be_bytes());
        out.extend_from_slice(&(ch.out_floor.round().clamp(0.0, 255.0) as i16).to_be_bytes());
        out.extend_from_slice(&(ch.out_ceil.round().clamp(0.0, 255.0) as i16).to_be_bytes());
        out.extend_from_slice(&((ch.gamma.clamp(0.10, 9.99) * 100.0).round() as u16).to_be_bytes());
    }
    out
}

/// Parse `"curv"` Adjustment Layer block (`tag: u8` `0`=knots / `1`=256-byte LUT, `version: u16`, `channel_bitmask: u32`).
/// Note GIMP `psd-layer-res-load.c` line 675: each knot stores `(output_u16, input_u16)`!
pub fn parse_curv_block(buf: &[u8]) -> Result<PsdCurvesSpec, String> {
    parse_curv_block_endian(buf, false)
}

pub fn parse_curv_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdCurvesSpec, String> {
    if buf.len() < 7 {
        return Err(format!("PSD curv block shorter than 7 bytes ({})", buf.len()));
    }
    let tag = buf[0];
    let _version = read_u16_end_at(buf, 1, ibm_pc)?;
    let count_bits = read_u32_end_at(buf, 3, ibm_pc)?;
    let mut pos = 7_usize;
    let mut spec = PsdCurvesSpec::default();

    for ch_idx in 0..17_usize {
        if (count_bits & (1_u32 << ch_idx)) == 0 {
            continue;
        }
        if tag == 1 {
            // 256-byte direct lookup table
            if pos + 256 > buf.len() {
                break;
            }
            if ch_idx < 4 {
                let mut knots = Vec::with_capacity(17);
                for step in (0..=255_usize).step_by(16) {
                    knots.push((step as f32, f32::from(buf[pos + step])));
                }
                knots.push((255.0, f32::from(buf[pos + 255])));
                spec.curves[ch_idx] = knots;
            }
            pos += 256;
        } else {
            // Knot points: `u16 count` + `count * (output_u16, input_u16)`
            if pos + 2 > buf.len() {
                break;
            }
            let pt_count = read_u16_end_at(buf, pos, ibm_pc)? as usize;
            pos += 2;
            if pt_count > 256 || pos + pt_count * 4 > buf.len() {
                return Err(format!("Corrupt PSD curv point count {pt_count}"));
            }
            let mut pts = Vec::with_capacity(pt_count);
            for _ in 0..pt_count {
                let out_v = f32::from(read_u16_end_at(buf, pos, ibm_pc)?).clamp(0.0, 255.0);
                let in_v = f32::from(read_u16_end_at(buf, pos + 2, ibm_pc)?).clamp(0.0, 255.0);
                pos += 4;
                pts.push((in_v, out_v));
            }
            pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            if ch_idx < 4 && !pts.is_empty() {
                spec.curves[ch_idx] = pts;
            }
        }
    }

    Ok(spec)
}

/// Encode `"curv"` Adjustment Layer block (`tag = 0`, `version = 1`, `count_bits`, `[pt_count, (out_u16, in_u16)*]`).
pub fn encode_curv_block(spec: &PsdCurvesSpec) -> Vec<u8> {
    let mut mask = 0_u32;
    for i in 0..4 {
        let is_default = spec.curves[i].len() == 2
            && spec.curves[i][0].0.abs() < 1e-3
            && spec.curves[i][0].1.abs() < 1e-3
            && (spec.curves[i][1].0 - 255.0).abs() < 1e-3
            && (spec.curves[i][1].1 - 255.0).abs() < 1e-3;
        if !is_default || i == 0 {
            mask |= 1_u32 << i;
        }
    }

    let mut out = Vec::new();
    out.push(0_u8); // tag = 0 (curve knots)
    out.extend_from_slice(&1_u16.to_be_bytes()); // version = 1
    out.extend_from_slice(&mask.to_be_bytes());

    for i in 0..4 {
        if (mask & (1_u32 << i)) == 0 {
            continue;
        }
        let pts = &spec.curves[i];
        out.extend_from_slice(&(pts.len() as u16).to_be_bytes());
        for &(in_v, out_v) in pts {
            let o_u16 = out_v.round().clamp(0.0, 255.0) as u16;
            let i_u16 = in_v.round().clamp(0.0, 255.0) as u16;
            out.extend_from_slice(&o_u16.to_be_bytes());
            out.extend_from_slice(&i_u16.to_be_bytes());
        }
    }
    if out.len() % 4 != 0 {
        let pad = 4 - (out.len() % 4);
        out.resize(out.len() + pad, 0);
    }
    out
}

/// Parse `"blnc"` Color Balance Adjustment Layer block (`20` bytes: `9 * i16` in `-100..=100` + `u16 preserve_luminosity`).
pub fn parse_blnc_block(buf: &[u8]) -> Result<PsdColorBalanceSpec, String> {
    parse_blnc_block_endian(buf, false)
}

pub fn parse_blnc_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdColorBalanceSpec, String> {
    if buf.len() < 20 {
        return Err(format!("PSD blnc block shorter than 20 bytes ({})", buf.len()));
    }
    let rd = |idx: usize| -> Result<f32, String> {
        Ok((f32::from(read_i16_end_at(buf, idx * 2, ibm_pc)?) / 100.0).clamp(-1.0, 1.0))
    };
    let shadows = [rd(0)?, rd(1)?, rd(2)?];
    let midtones = [rd(3)?, rd(4)?, rd(5)?];
    let highlights = [rd(6)?, rd(7)?, rd(8)?];
    let preserve_luminosity = read_u16_end_at(buf, 18, ibm_pc)? != 0;
    Ok(PsdColorBalanceSpec {
        shadows,
        midtones,
        highlights,
        preserve_luminosity,
    })
}

pub fn encode_blnc_block(spec: &PsdColorBalanceSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    for group in [spec.shadows, spec.midtones, spec.highlights] {
        for v in group {
            let q = (v.clamp(-1.0, 1.0) * 100.0).round() as i16;
            out.extend_from_slice(&q.to_be_bytes());
        }
    }
    out.extend_from_slice(&u16::from(spec.preserve_luminosity).to_be_bytes());
    out
}

/// Parse `"hue2"` (PS5+, 100 bytes) or `"hue "` (PS4) Hue/Saturation Adjustment Layer block.
pub fn parse_hue_block(buf: &[u8], is_hue2: bool) -> Result<PsdHueSatSpec, String> {
    parse_hue_block_endian(buf, is_hue2, false)
}

pub fn parse_hue_block_endian(
    buf: &[u8],
    is_hue2: bool,
    ibm_pc: bool,
) -> Result<PsdHueSatSpec, String> {
    if buf.len() < 16 {
        return Err(format!("PSD hue/hue2 block too short ({})", buf.len()));
    }
    let _version = read_i16_end_at(buf, 0, ibm_pc)?;
    let is_colorize = buf[2] != 0;
    let c_h_raw = f32::from(read_i16_end_at(buf, 4, ibm_pc)?);
    let c_s_raw = f32::from(read_i16_end_at(buf, 6, ibm_pc)?);
    let c_l_raw = f32::from(read_i16_end_at(buf, 8, ibm_pc)?);

    let colorize = if is_hue2 {
        // In PS5+ `hue2`, Colorize Hue is `0..360` (or signed `-180..180`), Sat is `0..100`, Lightness is `-100..100`
        let h_deg = c_h_raw.rem_euclid(360.0);
        [
            h_deg,
            (c_s_raw / 100.0).clamp(0.0, 1.0),
            (c_l_raw / 100.0).clamp(-1.0, 1.0),
        ]
    } else {
        let h_deg = ((c_h_raw / 100.0) * 180.0).rem_euclid(360.0);
        [
            h_deg,
            (c_s_raw / 100.0).clamp(0.0, 1.0),
            (c_l_raw / 100.0).clamp(-1.0, 1.0),
        ]
    };

    let master = [
        f32::from(read_i16_end_at(buf, 10, ibm_pc)?).clamp(-180.0, 180.0),
        (f32::from(read_i16_end_at(buf, 12, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
        (f32::from(read_i16_end_at(buf, 14, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
    ];

    let mut ranges = [[0.0_f32; 3]; 6];
    let mut ramps = DEFAULT_HUE_RAMPS;
    if buf.len() >= 100 {
        for r in 0..6 {
            let base = 16 + r * 14;
            let a0 = f32::from(read_i16_end_at(buf, base, ibm_pc)?).rem_euclid(360.0);
            let a1 = f32::from(read_i16_end_at(buf, base + 2, ibm_pc)?).rem_euclid(360.0);
            let a2 = f32::from(read_i16_end_at(buf, base + 4, ibm_pc)?).rem_euclid(360.0);
            let a3 = f32::from(read_i16_end_at(buf, base + 6, ibm_pc)?).rem_euclid(360.0);
            if a0 != 0.0 || a1 != 0.0 || a2 != 0.0 || a3 != 0.0 {
                ramps[r] = [a0, a1, a2, a3];
            }
            ranges[r] = [
                f32::from(read_i16_end_at(buf, base + 8, ibm_pc)?).clamp(-180.0, 180.0),
                (f32::from(read_i16_end_at(buf, base + 10, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
                (f32::from(read_i16_end_at(buf, base + 12, ibm_pc)?) / 100.0).clamp(-1.0, 1.0),
            ];
        }
    }

    Ok(PsdHueSatSpec {
        is_colorize,
        colorize,
        master,
        ranges,
        ramps,
    })
}

pub fn encode_hue2_block(spec: &PsdHueSatSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(100);
    out.extend_from_slice(&2_i16.to_be_bytes()); // version = 2
    out.push(u8::from(spec.is_colorize));
    out.push(0); // padding

    // Colorization: hue (0..360), sat (0..100), lightness (-100..100)
    out.extend_from_slice(&(spec.colorize[0].rem_euclid(360.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.colorize[1].clamp(0.0, 1.0) * 100.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.colorize[2].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());

    // Master: hue (-180..180), sat (-100..100), lightness (-100..100)
    out.extend_from_slice(&(spec.master[0].clamp(-180.0, 180.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.master[1].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());
    out.extend_from_slice(&((spec.master[2].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());

    // 6 Local Ranges (`4 * i16` ramp + `3 * i16` HSL)
    for r in 0..6 {
        for deg in spec.ramps[r] {
            out.extend_from_slice(&(deg.rem_euclid(360.0).round() as i16).to_be_bytes());
        }
        out.extend_from_slice(&(spec.ranges[r][0].clamp(-180.0, 180.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((spec.ranges[r][1].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((spec.ranges[r][2].clamp(-1.0, 1.0) * 100.0).round() as i16).to_be_bytes());
    }
    out
}

/// Parse `"mixr"` Channel Mixer / Monochrome Mixer (`44` bytes: `version: i16 = 1`, `is_mono: u16`, `4 * 5 * i16`).
/// Exact GIMP parity (`psd-layer-res-load.c` lines 828–876 + `psd-load.c` lines 3762–3795).
pub fn parse_mixr_block(buf: &[u8]) -> Result<PsdChannelMixerSpec, String> {
    parse_mixr_block_endian(buf, false)
}

pub fn parse_mixr_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdChannelMixerSpec, String> {
    if buf.len() < 44 {
        return Err(format!("PSD mixr block shorter than 44 bytes ({})", buf.len()));
    }
    let _version = read_i16_end_at(buf, 0, ibm_pc)?;
    let monochrome = read_u16_end_at(buf, 2, ibm_pc)? != 0;
    let read_row = |row_idx: usize| -> Result<[f32; 4], String> {
        let base = 4 + row_idx * 10;
        let r = (f32::from(read_i16_end_at(buf, base, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        let g = (f32::from(read_i16_end_at(buf, base + 2, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        let b = (f32::from(read_i16_end_at(buf, base + 4, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        let c = (f32::from(read_i16_end_at(buf, base + 8, ibm_pc)?) / 100.0).clamp(-2.0, 2.0);
        Ok([r, g, b, c])
    };
    Ok(PsdChannelMixerSpec {
        monochrome,
        red: read_row(0)?,
        green: read_row(1)?,
        blue: read_row(2)?,
    })
}

pub fn encode_mixr_block(spec: &PsdChannelMixerSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(&1_i16.to_be_bytes());
    out.extend_from_slice(&u16::from(spec.monochrome).to_be_bytes());
    for row in [spec.red, spec.green, spec.blue, [0.0; 4]] {
        out.extend_from_slice(&((row[0].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((row[1].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&((row[2].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
        out.extend_from_slice(&0_i16.to_be_bytes());
        out.extend_from_slice(&((row[3].clamp(-2.0, 2.0) * 100.0).round() as i16).to_be_bytes());
    }
    out
}

/// Parse `"expA"` Exposure adjustment (`14` bytes: `version: u16 = 1`, `exposure: f32`, `offset: f32`, `gamma: f32`).
pub fn parse_expa_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdExposureSpec, String> {
    if buf.len() < 14 {
        return Err("PSD expA block < 14 bytes".to_string());
    }
    let _ver = read_u16_end_at(buf, 0, ibm_pc)?;
    let exposure = read_f32_end_at(buf, 2, ibm_pc)?.clamp(-20.0, 20.0);
    let offset = read_f32_end_at(buf, 6, ibm_pc)?.clamp(-0.5, 0.5);
    let gamma_correction = read_f32_end_at(buf, 10, ibm_pc)?.clamp(0.01, 9.99);
    Ok(PsdExposureSpec {
        exposure,
        offset,
        gamma_correction,
    })
}

pub fn encode_expa_block(spec: &PsdExposureSpec) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&1_u16.to_be_bytes());
    out.extend_from_slice(&spec.exposure.to_be_bytes());
    out.extend_from_slice(&spec.offset.to_be_bytes());
    out.extend_from_slice(&spec.gamma_correction.to_be_bytes());
    out.extend_from_slice(&0_u16.to_be_bytes());
    out
}

/// Parse `"phfl"` Photo Filter (`version == 3`: 10-byte color + `i32 density` + `u8 preserve_lum`, or `version == 2` XYZ).
pub fn parse_phfl_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdPhotoFilterSpec, String> {
    if buf.len() < 12 {
        return Err("PSD phfl block < 12 bytes".to_string());
    }
    let ver = read_u16_end_at(buf, 0, ibm_pc)?;
    if ver == 3 && buf.len() >= 17 {
        let cspace = read_u16_end_at(buf, 2, ibm_pc)?;
        let c0 = read_u16_end_at(buf, 4, ibm_pc)?;
        let c1 = read_u16_end_at(buf, 6, ibm_pc)?;
        let c2 = read_u16_end_at(buf, 8, ibm_pc)?;
        let c3 = read_u16_end_at(buf, 10, ibm_pc)?;
        let col = crate::psd_fx::parse_legacy_psd_color(&[cspace, c0, c1, c2, c3]);
        let density_pct = read_u32_end_at(buf, 12, ibm_pc)? as f32;
        let preserve_luminosity = buf[16] != 0;
        Ok(PsdPhotoFilterSpec {
            color: col,
            density: (density_pct / 100.0).clamp(0.0, 1.0),
            preserve_luminosity,
        })
    } else if buf.len() >= 19 {
        // `ver == 2`: `3 * i32` XYZ fixed-point -> warm amber fallback or approximate XYZ->sRGB
        let x = (read_u32_end_at(buf, 2, ibm_pc)? as i32 as f32) / 65536.0;
        let y = (read_u32_end_at(buf, 6, ibm_pc)? as i32 as f32) / 65536.0;
        let z = (read_u32_end_at(buf, 10, ibm_pc)? as i32 as f32) / 65536.0;
        let rl = (3.2406 * x - 1.5372 * y - 0.4986 * z).clamp(0.0, 1.0);
        let gl = (-0.9689 * x + 1.8758 * y + 0.0415 * z).clamp(0.0, 1.0);
        let bl = (0.0557 * x - 0.2040 * y + 1.0570 * z).clamp(0.0, 1.0);
        let density_pct = read_u32_end_at(buf, 14, ibm_pc)? as f32;
        let preserve_luminosity = buf[18] != 0;
        Ok(PsdPhotoFilterSpec {
            color: PremulRgba::from_straight_linear(rl, gl, bl, 1.0),
            density: (density_pct / 100.0).clamp(0.0, 1.0),
            preserve_luminosity,
        })
    } else {
        Err("Unsupported phfl layout".to_string())
    }
}

/// Parse `"blwh"` Black & White (`u32 desc_version = 16` + `ActionDescriptor`).
pub fn parse_blwh_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdBlackWhiteSpec, String> {
    if buf.len() < 8 {
        return Err("PSD blwh block < 8 bytes".to_string());
    }
    let (d, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    let weights = [
        (d.get_f64("Rd  ", 40.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Yllw", 60.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Grn ", 40.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Cyn ", 60.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Bl  ", 20.0) as f32 / 100.0).clamp(-2.0, 3.0),
        (d.get_f64("Mgnt", 80.0) as f32 / 100.0).clamp(-2.0, 3.0),
    ];
    let use_tint = d.get_bool("useTint", false);
    let tint_color = d
        .get_objc("tintColor")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8([225, 211, 179, 255]).to_premul_linear());
    Ok(PsdBlackWhiteSpec {
        weights,
        use_tint,
        tint_color,
    })
}

pub fn encode_adjustment_block(spec: &AdjustmentSpec) -> (&'static [u8; 4], Vec<u8>) {
    match spec {
        AdjustmentSpec::Levels(s) => (b"levl", encode_levl_block(s)),
        AdjustmentSpec::Curves(s) => (b"curv", encode_curv_block(s)),
        AdjustmentSpec::HueSaturation(s) => (b"hue2", encode_hue2_block(s)),
        AdjustmentSpec::ColorBalance(s) => (b"blnc", encode_blnc_block(s)),
        AdjustmentSpec::ChannelMixer(s) => (b"mixr", encode_mixr_block(s)),
        AdjustmentSpec::Exposure(s) => (b"expA", encode_expa_block(s)),
        AdjustmentSpec::PhotoFilter(s) => {
            let srgb = s.color.to_srgb8_dithered(0, 0).0;
            let mut b = Vec::with_capacity(20);
            b.extend_from_slice(&3_u16.to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes()); // RGB space
            b.extend_from_slice(&(u16::from(srgb[0]) * 257).to_be_bytes());
            b.extend_from_slice(&(u16::from(srgb[1]) * 257).to_be_bytes());
            b.extend_from_slice(&(u16::from(srgb[2]) * 257).to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes());
            b.extend_from_slice(&((s.density.clamp(0.0, 1.0) * 100.0).round() as u32).to_be_bytes());
            b.push(u8::from(s.preserve_luminosity));
            b.push(0);
            b.push(0);
            b.push(0);
            (b"phfl", b)
        }
        AdjustmentSpec::BlackWhite(s) => {
            let mut b = Vec::new();
            b.extend_from_slice(&16_u32.to_be_bytes());
            let mut d = ActionDescriptor::new("BanW");
            for (k, w) in [
                ("Rd  ", s.weights[0]),
                ("Yllw", s.weights[1]),
                ("Grn ", s.weights[2]),
                ("Cyn ", s.weights[3]),
                ("Bl  ", s.weights[4]),
                ("Mgnt", s.weights[5]),
            ] {
                d.push(k, DescValue::Long((w * 100.0).round() as i32));
            }
            d.push("useTint", DescValue::Bool(s.use_tint));
            b.extend_from_slice(&encode_action_descriptor(&d));
            (b"blwh", b)
        }
        AdjustmentSpec::BrightnessContrast { brightness, contrast } => {
            let mut b = Vec::with_capacity(10);
            b.extend_from_slice(&1_i16.to_be_bytes());
            b.extend_from_slice(&((brightness.clamp(-1.0, 1.0) * 127.0).round() as i16).to_be_bytes());
            b.extend_from_slice(&((contrast.clamp(-1.0, 1.0) * 127.0).round() as i16).to_be_bytes());
            b.extend_from_slice(&0_i32.to_be_bytes());
            (b"brit", b)
        }
        AdjustmentSpec::Invert => (b"nvrt", Vec::new()),
        AdjustmentSpec::Posterize { levels } => {
            let mut b = Vec::with_capacity(4);
            b.extend_from_slice(&(*levels).max(2).to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes());
            (b"post", b)
        }
        AdjustmentSpec::Threshold { level } => {
            let mut b = Vec::with_capacity(4);
            b.extend_from_slice(&u16::from(*level).to_be_bytes());
            b.extend_from_slice(&0_u16.to_be_bytes());
            (b"thrs", b)
        }
    }
}

// ============================================================================
// 3. GIMP-Parity Adjustment Layer Evaluators (`gimpoperation*.c`)
// ============================================================================

/// Build a 1024-sample monotone Fritsch-Carlson cubic Hermite LUT over `[0.0, 1.0]` from `(0..255, 0..255)` knots.
fn build_monotone_curve_lut(raw_pts: &[(f32, f32)]) -> [f32; 1024] {
    let mut lut = [0.0_f32; 1024];
    let mut pts: Vec<(f32, f32)> = raw_pts
        .iter()
        .map(|&(x, y)| ((x / 255.0).clamp(0.0, 1.0), (y / 255.0).clamp(0.0, 1.0)))
        .collect();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-4);

    if pts.is_empty() {
        for (i, v) in lut.iter_mut().enumerate() {
            *v = i as f32 / 1023.0;
        }
        return lut;
    }
    if pts.len() == 1 {
        lut.fill(pts[0].1);
        return lut;
    }

    let n = pts.len();
    let mut dx = vec![0.0_f32; n - 1];
    let mut sec = vec![0.0_f32; n - 1];
    for i in 0..n - 1 {
        dx[i] = (pts[i + 1].0 - pts[i].0).max(1e-5);
        sec[i] = (pts[i + 1].1 - pts[i].1) / dx[i];
    }

    let mut m = vec![0.0_f32; n];
    m[0] = sec[0];
    m[n - 1] = sec[n - 2];
    for i in 1..n - 1 {
        if sec[i - 1] * sec[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            m[i] = 0.5 * (sec[i - 1] + sec[i]);
        }
    }
    // Fritsch-Carlson monotonicity clamp (`alpha^2 + beta^2 <= 9`)
    for i in 0..n - 1 {
        if sec[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / sec[i];
            let b = m[i + 1] / sec[i];
            let r2 = a * a + b * b;
            if r2 > 9.0 {
                let tau = 3.0 / r2.sqrt();
                m[i] = tau * a * sec[i];
                m[i + 1] = tau * b * sec[i];
            }
        }
    }

    let mut seg = 0_usize;
    for (idx, out_val) in lut.iter_mut().enumerate() {
        let x = idx as f32 / 1023.0;
        if x <= pts[0].0 {
            *out_val = pts[0].1;
            continue;
        }
        if x >= pts[n - 1].0 {
            *out_val = pts[n - 1].1;
            continue;
        }
        while seg + 1 < n - 1 && x > pts[seg + 1].0 {
            seg += 1;
        }
        let h = dx[seg];
        let t = ((x - pts[seg].0) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        *out_val = (h00 * pts[seg].1 + h10 * h * m[seg] + h01 * pts[seg + 1].1 + h11 * h * m[seg + 1])
            .clamp(0.0, 1.0);
    }
    lut
}

#[inline]
fn sample_lut_1024(lut: &[f32; 1024], x: f32) -> f32 {
    let pos = x.clamp(0.0, 1.0) * 1023.0;
    let idx = pos.floor() as usize;
    if idx >= 1023 {
        lut[1023]
    } else {
        let frac = pos - idx as f32;
        lut[idx] + (lut[idx + 1] - lut[idx]) * frac
    }
}

fn srgb_to_hsl(r: f32, g: f32, b: f32) -> [f32; 3] {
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

fn hsl_to_srgb(h: f32, s: f32, l: f32) -> [f32; 3] {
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
fn hue_ramp_weight(h_deg: f32, ramp: [f32; 4]) -> f32 {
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

/// Exact GIMP `gimpoperationcolorbalance.c` single-pixel transfer (`a = 0.25, b = 0.333, scale = 0.7`).
fn eval_color_balance_srgb(sr: f32, sg: f32, sb: f32, spec: &PsdColorBalanceSpec) -> [f32; 3] {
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

// ============================================================================
// 4. Bezier Vector Masks (`vmsk` / `vsms`) & Vector Stroke/Content (`vscg`/`vstk`)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorPathOp {
    /// `0`: Exclude Overlapping Shapes (`XOR`)
    Exclude = 0,
    /// `1`: Combine Shapes (`Union` / `OR`)
    Combine = 1,
    /// `2`: Subtract Front Shape (`AND NOT`)
    Subtract = 2,
    /// `3`: Intersect Shape Areas (`AND`)
    Intersect = 3,
}

impl VectorPathOp {
    fn from_i16(v: i16) -> Self {
        match v {
            0 => Self::Exclude,
            2 => Self::Subtract,
            3 => Self::Intersect,
            _ => Self::Combine,
        }
    }
}

/// Normalized `[0.0, 1.0]` cubic Bézier knot (`x_norm = x_px / doc_w`, `y_norm = y_px / doc_h`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BezierKnot {
    pub in_ctrl: (f64, f64),
    pub anchor: (f64, f64),
    pub out_ctrl: (f64, f64),
    pub linked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BezierSubpath {
    pub closed: bool,
    pub op: VectorPathOp,
    pub knots: Vec<BezierKnot>,
}

pub type PsdBezierSubpath = BezierSubpath;

#[derive(Debug, Clone, PartialEq)]
pub struct PsdVectorMask {
    pub invert: bool,
    pub not_linked: bool,
    pub disabled: bool,
    pub initial_fill_all: bool,
    pub even_odd: bool,
    pub subpaths: Vec<BezierSubpath>,
}

impl Default for PsdVectorMask {
    fn default() -> Self {
        Self {
            invert: false,
            not_linked: false,
            disabled: false,
            initial_fill_all: false,
            even_odd: false,
            subpaths: Vec::new(),
        }
    }
}

const FIXED_24_SCALE: f64 = 16_777_216.0; // 2^24

#[inline]
fn f64_to_fixed_8_24(v: f64) -> i32 {
    (v.clamp(-127.0, 127.0) * FIXED_24_SCALE).round() as i32
}

/// Parse raw 26-byte Photoshop path records (`1025` Working Path, `2000..=2998` Saved Paths, or tail of `vmsk`/`vsms`).
/// Returns `(subpaths, even_odd_fill_rule)`.
pub fn parse_raw_path_records_endian(
    data: &[u8],
    ibm_pc: bool,
) -> Result<(Vec<BezierSubpath>, bool), String> {
    let mut even_odd = false;
    let mut subpaths = Vec::new();
    let total_recs = data.len() / 26;
    let mut r_idx = 0_usize;

    while r_idx < total_recs {
        let rec = &data[r_idx * 26..(r_idx + 1) * 26];
        let selector = read_u16_end_at(rec, 0, ibm_pc)?;
        r_idx += 1;

        match selector {
            6 => {
                let rule = read_u16_end_at(rec, 2, ibm_pc)?;
                even_odd = rule != 0;
            }
            0 | 3 => {
                let closed = selector == 0;
                let num_knots = read_u16_end_at(rec, 2, ibm_pc)? as usize;
                let op_raw = read_i16_end_at(rec, 4, ibm_pc)?;
                let op = VectorPathOp::from_i16(op_raw);
                let avail = total_recs.saturating_sub(r_idx);
                let take_knots = num_knots.min(avail);
                let mut knots = Vec::with_capacity(take_knots);

                for _ in 0..take_knots {
                    let krec = &data[r_idx * 26..(r_idx + 1) * 26];
                    r_idx += 1;
                    let ksel = read_u16_end_at(krec, 0, ibm_pc)?;
                    if matches!(ksel, 1 | 2 | 4 | 5) {
                        let linked = ksel == 1 || ksel == 4;
                        let mut coords = [0.0_f64; 6];
                        for (c_i, slot) in coords.iter_mut().enumerate() {
                            let off = 2 + c_i * 4;
                            let raw_i32 = if ibm_pc {
                                i32::from_le_bytes([
                                    krec[off],
                                    krec[off + 1],
                                    krec[off + 2],
                                    krec[off + 3],
                                ])
                            } else {
                                i32::from_be_bytes([
                                    krec[off],
                                    krec[off + 1],
                                    krec[off + 2],
                                    krec[off + 3],
                                ])
                            };
                            *slot = (raw_i32 as f64) / FIXED_24_SCALE;
                        }
                        knots.push(BezierKnot {
                            in_ctrl: (coords[1], coords[0]),
                            anchor: (coords[3], coords[2]),
                            out_ctrl: (coords[5], coords[4]),
                            linked,
                        });
                    }
                }
                if !knots.is_empty() {
                    subpaths.push(BezierSubpath { closed, op, knots });
                }
            }
            _ => {}
        }
    }
    Ok((subpaths, even_odd))
}

/// Encode raw 26-byte Photoshop path records (`selector 6` + subpaths/knots) for Image Resources `1025` / `2000..=2998`.
pub fn encode_raw_path_records(subpaths: &[BezierSubpath]) -> Vec<u8> {
    let dummy = PsdVectorMask {
        subpaths: subpaths.to_vec(),
        ..Default::default()
    };
    let vmsk = encode_vmsk_block(&dummy);
    let recs_bytes = (2 + subpaths.len() + subpaths.iter().map(|s| s.knots.len()).sum::<usize>()) * 26;
    vmsk[8..8 + recs_bytes.min(vmsk.len().saturating_sub(8))].to_vec()
}

/// Parse `"vmsk"` or `"vsms"` Bezier Vector Mask block (`version: u32 = 3`, `flags: u32`, `N * 26`-byte path records).
pub fn parse_vmsk_block(buf: &[u8]) -> Result<PsdVectorMask, String> {
    parse_vmsk_block_endian(buf, false)
}

pub fn parse_vmsk_block_endian(buf: &[u8], ibm_pc: bool) -> Result<PsdVectorMask, String> {
    if buf.len() < 8 {
        return Err("vmsk/vsms block shorter than 8-byte header".to_string());
    }
    let _version = read_u32_end_at(buf, 0, ibm_pc)?;
    let flags = read_u32_end_at(buf, 4, ibm_pc)?;
    let data = &buf[8..];
    let (subpaths, even_odd) = parse_raw_path_records_endian(data, ibm_pc)?;
    let mut initial_fill_all = false;
    let total_recs = data.len() / 26;
    for r_idx in 0..total_recs {
        let rec = &data[r_idx * 26..(r_idx + 1) * 26];
        if read_u16_end_at(rec, 0, ibm_pc)? == 8 {
            initial_fill_all = read_u16_end_at(rec, 2, ibm_pc)? != 0;
            break;
        }
    }
    Ok(PsdVectorMask {
        invert: (flags & 1) != 0,
        not_linked: (flags & 2) != 0,
        disabled: (flags & 4) != 0,
        initial_fill_all,
        even_odd,
        subpaths,
    })
}

/// Encode `PsdVectorMask` back into canonical Photoshop `"vmsk"` binary bytes (`version = 3`, `flags`, `26`-byte path records).
pub fn encode_vmsk_block(vmask: &PsdVectorMask) -> Vec<u8> {
    let total_knots: usize = vmask.subpaths.iter().map(|s| s.knots.len()).sum();
    let total_recs = 2 + vmask.subpaths.len() + total_knots;
    let mut out = Vec::with_capacity(8 + total_recs * 26);

    out.extend_from_slice(&3_u32.to_be_bytes()); // version = 3
    let mut flags = 0_u32;
    if vmask.invert {
        flags |= 1;
    }
    if vmask.not_linked {
        flags |= 2;
    }
    if vmask.disabled {
        flags |= 4;
    }
    out.extend_from_slice(&flags.to_be_bytes());

    // Record 0: `PSD_PATH_FILL_RULE` (`selector = 6`) — GIMP `get_layer_path` line 4813 requires record 0 to be `6`!
    let mut rec6 = [0_u8; 26];
    rec6[0..2].copy_from_slice(&6_u16.to_be_bytes());
    rec6[2..4].copy_from_slice(&u16::from(vmask.even_odd).to_be_bytes());
    out.extend_from_slice(&rec6);

    // Record 1: `PSD_PATH_FILL_INIT` (`selector = 8`)
    let mut rec8 = [0_u8; 26];
    rec8[0..2].copy_from_slice(&8_u16.to_be_bytes());
    rec8[2..4].copy_from_slice(&u16::from(vmask.initial_fill_all).to_be_bytes());
    out.extend_from_slice(&rec8);

    // Subpaths & Knots
    for sp in &vmask.subpaths {
        let mut hdr = [0_u8; 26];
        let len_sel: u16 = if sp.closed { 0 } else { 3 };
        hdr[0..2].copy_from_slice(&len_sel.to_be_bytes());
        hdr[2..4].copy_from_slice(&(sp.knots.len() as u16).to_be_bytes());
        hdr[4..6].copy_from_slice(&(sp.op as i16).to_be_bytes());
        out.extend_from_slice(&hdr);

        for k in &sp.knots {
            let mut krec = [0_u8; 26];
            let ksel: u16 = match (sp.closed, k.linked) {
                (true, true) => 1,
                (true, false) => 2,
                (false, true) => 4,
                (false, false) => 5,
            };
            krec[0..2].copy_from_slice(&ksel.to_be_bytes());
            let yx = [
                f64_to_fixed_8_24(k.in_ctrl.1),
                f64_to_fixed_8_24(k.in_ctrl.0),
                f64_to_fixed_8_24(k.anchor.1),
                f64_to_fixed_8_24(k.anchor.0),
                f64_to_fixed_8_24(k.out_ctrl.1),
                f64_to_fixed_8_24(k.out_ctrl.0),
            ];
            for (ci, val) in yx.iter().enumerate() {
                let off = 2 + ci * 4;
                krec[off..off + 4].copy_from_slice(&val.to_be_bytes());
            }
            out.extend_from_slice(&krec);
        }
    }

    if out.len() % 4 != 0 {
        let pad = 4 - (out.len() % 4);
        out.resize(out.len() + pad, 0);
    }
    out
}

/// Parse `"vscg"` Vector Stroke Content Data block (`4-char key` `"SoCo"`/`"GdFl"` + `u32 version` + `ActionDescriptor`).
pub fn parse_vscg_block(buf: &[u8]) -> Result<StyleFill, String> {
    parse_vscg_block_endian(buf, false)
}

pub fn parse_vscg_block_endian(buf: &[u8], ibm_pc: bool) -> Result<StyleFill, String> {
    if buf.len() < 8 {
        return Err("vscg block < 8 bytes".to_string());
    }
    let key = if ibm_pc {
        [buf[3], buf[2], buf[1], buf[0]]
    } else {
        [buf[0], buf[1], buf[2], buf[3]]
    };
    let (desc, _) = decode_action_descriptor_endian(&buf[8..], ibm_pc)?;
    if &key == b"GdFl" {
        let stops = desc
            .get_objc("Grad")
            .map(parse_desc_gradient_stops)
            .unwrap_or_else(|| {
                vec![
                    (0.0, Srgb8::BLACK.to_premul_linear()),
                    (1.0, Srgb8::WHITE.to_premul_linear()),
                ]
            });
        Ok(StyleFill::Gradient {
            stops,
            kind: parse_desc_grad_kind(desc.get_enum_val("Type")),
            angle_deg: desc.get_f64("Angl", 90.0) as f32,
            scale_pct: (desc.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
            reverse: desc.get_bool("Rvrs", false),
            offset_pct: (0.0, 0.0),
        })
    } else {
        let col = desc
            .get_objc("Clr ")
            .map(parse_desc_color)
            .unwrap_or_else(|| parse_desc_color(&desc));
        Ok(StyleFill::Solid(col))
    }
}

#[derive(Debug, Clone)]
pub struct PsdVectorStrokeSettings {
    pub fill_enabled: bool,
    pub stroke: Option<StrokeStyle>,
}

/// Parse `"vstk"` Vector Stroke Data block (`u32 version = 16` + `ActionDescriptor`).
pub fn parse_vstk_block(buf: &[u8]) -> Result<PsdVectorStrokeSettings, String> {
    parse_vstk_block_endian(buf, false)
}

pub fn parse_vstk_block_endian(
    buf: &[u8],
    ibm_pc: bool,
) -> Result<PsdVectorStrokeSettings, String> {
    if buf.len() < 4 {
        return Err("vstk block < 4 bytes".to_string());
    }
    let (d, _) = decode_action_descriptor_endian(&buf[4..], ibm_pc)?;
    let fill_enabled = d.get_bool("fillEnabled", true);
    let stroke_enabled = d.get_bool("strokeEnabled", false);
    let size = (d.get_f64("strokeStyleLineWidth", 0.0) as f32).max(0.0);
    if !stroke_enabled || size <= 0.0 {
        return Ok(PsdVectorStrokeSettings {
            fill_enabled,
            stroke: None,
        });
    }
    let opacity = (d.get_f64("strokeStyleOpacity", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let blend_mode = d
        .get_enum_val("strokeStyleBlendMode")
        .map(parse_desc_blend_mode)
        .unwrap_or(crate::color::BlendMode::Normal);
    let position = match d.get_enum_val("strokeStyleLineAlignment") {
        Some("strokeStyleAlignOutside") => StrokePosition::Outside,
        Some("strokeStyleAlignCenter") => StrokePosition::Center,
        _ => StrokePosition::Inside,
    };
    let fill = if let Some(content) = d.get_objc("strokeStyleContent") {
        if let Some(grad) = content.get_objc("Grad") {
            StyleFill::Gradient {
                stops: parse_desc_gradient_stops(grad),
                kind: parse_desc_grad_kind(content.get_enum_val("Type")),
                angle_deg: content.get_f64("Angl", 90.0) as f32,
                scale_pct: (content.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
                reverse: content.get_bool("Rvrs", false),
                offset_pct: (0.0, 0.0),
            }
        } else {
            let col = content
                .get_objc("Clr ")
                .map(parse_desc_color)
                .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
            StyleFill::Solid(col)
        }
    } else {
        StyleFill::Solid(Srgb8::BLACK.to_premul_linear())
    };

    Ok(PsdVectorStrokeSettings {
        fill_enabled,
        stroke: Some(StrokeStyle {
            enabled: true,
            position,
            blend_mode,
            opacity,
            size,
            fill,
        }),
    })
}

// ============================================================================
// 5. High-Precision Sub-Pixel Anti-Aliased Bezier Vector Mask Rasterizer
// ============================================================================

fn flatten_cubic_bezier(
    p0: (f64, f64),
    c1: (f64, f64),
    c2: (f64, f64),
    p3: (f64, f64),
    depth: u32,
    out: &mut Vec<(f64, f64)>,
) {
    // Flatness metric: max control-point deviation from chord `p0 -> p3`
    let ux = 3.0 * c1.0 - 2.0 * p0.0 - p3.0;
    let uy = 3.0 * c1.1 - 2.0 * p0.1 - p3.1;
    let vx = 3.0 * c2.0 - 2.0 * p3.0 - p0.0;
    let vy = 3.0 * c2.1 - 2.0 * p3.1 - p0.1;
    let err_sq = (ux * ux).max(vx * vx) + (uy * uy).max(vy * vy);

    if err_sq <= 0.04 || depth >= 10 {
        out.push(p3);
        return;
    }

    let m01 = (0.5 * (p0.0 + c1.0), 0.5 * (p0.1 + c1.1));
    let m12 = (0.5 * (c1.0 + c2.0), 0.5 * (c1.1 + c2.1));
    let m23 = (0.5 * (c2.0 + p3.0), 0.5 * (c2.1 + p3.1));
    let m012 = (0.5 * (m01.0 + m12.0), 0.5 * (m01.1 + m12.1));
    let m123 = (0.5 * (m12.0 + m23.0), 0.5 * (m12.1 + m23.1));
    let mid = (0.5 * (m012.0 + m123.0), 0.5 * (m012.1 + m123.1));

    flatten_cubic_bezier(p0, m01, m012, mid, depth + 1, out);
    flatten_cubic_bezier(mid, m123, m23, p3, depth + 1, out);
}

fn subpath_to_pixel_polygon(sp: &BezierSubpath, doc_w: f64, doc_h: f64) -> Vec<(f64, f64)> {
    if sp.knots.len() < 2 {
        return Vec::new();
    }
    let n = sp.knots.len();
    let mut poly = Vec::with_capacity(n * 8 + 1);
    let first = (sp.knots[0].anchor.0 * doc_w, sp.knots[0].anchor.1 * doc_h);
    poly.push(first);

    let seg_count = if sp.closed { n } else { n - 1 };
    for i in 0..seg_count {
        let k0 = &sp.knots[i];
        let k1 = &sp.knots[(i + 1) % n];
        let p0 = (k0.anchor.0 * doc_w, k0.anchor.1 * doc_h);
        let c1 = (k0.out_ctrl.0 * doc_w, k0.out_ctrl.1 * doc_h);
        let c2 = (k1.in_ctrl.0 * doc_w, k1.in_ctrl.1 * doc_h);
        let p3 = (k1.anchor.0 * doc_w, k1.anchor.1 * doc_h);
        flatten_cubic_bezier(p0, c1, c2, p3, 0, &mut poly);
    }

    if !sp.closed {
        if let Some(&first_pt) = poly.first() {
            poly.push(first_pt);
        }
    }
    poly
}

/// Rasterize a single closed polygon onto an `[f32]` coverage buffer (`w * h` at `(ox, oy)` document offset)
/// using 8x vertical supersampling + analytic sub-pixel horizontal span integration!
fn rasterize_polygon_aa(
    poly: &[(f64, f64)],
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
    even_odd: bool,
) -> Vec<f32> {
    let mut cov = vec![0.0_f32; w * h];
    if poly.len() < 3 || w == 0 || h == 0 {
        return cov;
    }

    const SUB_Y: usize = 8;
    let inv_sub = 1.0_f32 / (SUB_Y as f32);
    let mut crossings: Vec<(f64, i32)> = Vec::with_capacity(32);

    for py in 0..h {
        let row_off = py * w;
        let doc_y_base = (oy + py as i32) as f64;

        for sy in 0..SUB_Y {
            let scan_y = doc_y_base + (sy as f64 + 0.5) / (SUB_Y as f64);
            crossings.clear();

            for seg in poly.windows(2) {
                let (x0, y0) = seg[0];
                let (x1, y1) = seg[1];
                if (y0 <= scan_y && y1 > scan_y) || (y1 <= scan_y && y0 > scan_y) {
                    let dir = if y1 > y0 { 1 } else { -1 };
                    let t = (scan_y - y0) / (y1 - y0);
                    let ix = x0 + t * (x1 - x0) - (ox as f64);
                    crossings.push((ix, dir));
                }
            }
            if crossings.len() < 2 {
                continue;
            }
            crossings.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

            if even_odd {
                for pair in crossings.chunks_exact(2) {
                    accumulate_span(&mut cov[row_off..row_off + w], w, pair[0].0, pair[1].0, inv_sub);
                }
            } else {
                let mut winding = 0_i32;
                let mut span_start = 0.0_f64;
                for &(ix, dir) in &crossings {
                    let prev = winding;
                    winding += dir;
                    if prev == 0 && winding != 0 {
                        span_start = ix;
                    } else if prev != 0 && winding == 0 {
                        accumulate_span(&mut cov[row_off..row_off + w], w, span_start, ix, inv_sub);
                    }
                }
            }
        }
    }

    cov
}

#[inline]
fn accumulate_span(row: &mut [f32], w: usize, x_left: f64, x_right: f64, weight: f32) {
    let xl = x_left.max(0.0);
    let xr = x_right.min(w as f64);
    if xr <= xl {
        return;
    }
    let i0 = xl.floor() as usize;
    let i1 = xr.floor() as usize;
    if i0 == i1 {
        if i0 < w {
            row[i0] += ((xr - xl) as f32) * weight;
        }
    } else {
        if i0 < w {
            row[i0] += (((i0 + 1) as f64 - xl) as f32) * weight;
        }
        for slot in row.iter_mut().take(i1.min(w)).skip(i0 + 1) {
            *slot += weight;
        }
        if i1 < w {
            let rem = (xr - i1 as f64) as f32;
            if rem > 0.0 {
                row[i1] += rem * weight;
            }
        }
    }
}

/// Rasterize `PsdVectorMask` across window `(ox, oy, w, h)` relative to a `(doc_w, doc_h)` canvas!
/// Supports all 4 Photoshop Pathfinder boolean ops (`Combine`, `Subtract`, `Intersect`, `Exclude`),
/// `initial_fill_all` (`PSD_PATH_FILL_INIT`), and `invert` (`flags & 1`)!
pub fn rasterize_vector_mask_window(
    vmask: &PsdVectorMask,
    doc_w: u32,
    doc_h: u32,
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
) -> Vec<f32> {
    let n = w * h;
    if vmask.disabled {
        return vec![1.0_f32; n];
    }
    let init_val = if vmask.initial_fill_all { 1.0_f32 } else { 0.0_f32 };
    let mut acc = vec![init_val; n];

    for (sp_idx, sp) in vmask.subpaths.iter().enumerate() {
        let poly = subpath_to_pixel_polygon(sp, f64::from(doc_w.max(1)), f64::from(doc_h.max(1)));
        if poly.len() < 3 {
            continue;
        }
        let shape = rasterize_polygon_aa(&poly, ox, oy, w, h, vmask.even_odd);
        for i in 0..n {
            let a = acc[i];
            let b = shape[i].clamp(0.0, 1.0);
            acc[i] = match sp.op {
                VectorPathOp::Combine => a + b - a * b,
                VectorPathOp::Subtract => {
                    if sp_idx == 0 && !vmask.initial_fill_all {
                        // In Photoshop, when the very first subpath is `Subtract` and `initial_fill == 0`, canvas implicitly starts at `1.0`!
                        1.0 - b
                    } else {
                        a * (1.0 - b)
                    }
                }
                VectorPathOp::Intersect => {
                    if sp_idx == 0 && !vmask.initial_fill_all {
                        b
                    } else {
                        a * b
                    }
                }
                VectorPathOp::Exclude => a + b - 2.0 * a * b,
            };
        }
    }

    if vmask.invert {
        for v in &mut acc {
            *v = (1.0 - *v).clamp(0.0, 1.0);
        }
    }
    acc
}

/// Compute tight pixel bounding box `[x, y, w, h]` of a `PsdVectorMask` on a `(doc_w, doc_h)` canvas.
pub fn vector_mask_pixel_bbox(vmask: &PsdVectorMask, doc_w: u32, doc_h: u32) -> [i32; 4] {
    if vmask.disabled || vmask.invert || vmask.initial_fill_all || vmask.subpaths.is_empty() {
        return [0, 0, doc_w.max(1) as i32, doc_h.max(1) as i32];
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for sp in &vmask.subpaths {
        let poly = subpath_to_pixel_polygon(sp, f64::from(doc_w.max(1)), f64::from(doc_h.max(1)));
        for &(px, py) in &poly {
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }
    if !min_x.is_finite() || max_x <= min_x || max_y <= min_y {
        return [0, 0, doc_w.max(1) as i32, doc_h.max(1) as i32];
    }
    let x0 = (min_x.floor() as i32 - 2).clamp(0, doc_w as i32);
    let y0 = (min_y.floor() as i32 - 2).clamp(0, doc_h as i32);
    let x1 = (max_x.ceil() as i32 + 2).clamp(x0 + 1, doc_w.max(1) as i32);
    let y1 = (max_y.ceil() as i32 + 2).clamp(y0 + 1, doc_h.max(1) as i32);
    [x0, y0, x1 - x0, y1 - y0]
}

/// Construct a circular/elliptical `BezierSubpath` using exact 4-arc cubic Bézier kappa (`0.5522847498`).
pub fn bezier_ellipse_subpath(
    cx_norm: f64,
    cy_norm: f64,
    rx_norm: f64,
    ry_norm: f64,
    op: VectorPathOp,
) -> BezierSubpath {
    const K: f64 = 0.552_284_749_830_793_6;
    let kx = rx_norm * K;
    let ky = ry_norm * K;
    let knots = vec![
        BezierKnot {
            in_ctrl: (cx_norm - kx, cy_norm - ry_norm),
            anchor: (cx_norm, cy_norm - ry_norm),
            out_ctrl: (cx_norm + kx, cy_norm - ry_norm),
            linked: true,
        },
        BezierKnot {
            in_ctrl: (cx_norm + rx_norm, cy_norm - ky),
            anchor: (cx_norm + rx_norm, cy_norm),
            out_ctrl: (cx_norm + rx_norm, cy_norm + ky),
            linked: true,
        },
        BezierKnot {
            in_ctrl: (cx_norm + kx, cy_norm + ry_norm),
            anchor: (cx_norm, cy_norm + ry_norm),
            out_ctrl: (cx_norm - kx, cy_norm + ry_norm),
            linked: true,
        },
        BezierKnot {
            in_ctrl: (cx_norm - rx_norm, cy_norm + ky),
            anchor: (cx_norm - rx_norm, cy_norm),
            out_ctrl: (cx_norm - rx_norm, cy_norm - ky),
            linked: true,
        },
    ];
    BezierSubpath {
        closed: true,
        op,
        knots,
    }
}
