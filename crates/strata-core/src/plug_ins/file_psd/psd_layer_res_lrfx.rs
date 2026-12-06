//! 1:1 port of GIMP `load_resource_lrfx` (`plug-ins/file-psd/psd-layer-res-load.c`):
//! Photoshop 5.0 legacy binary `"lrFX"` (`cmnS`, `dsdw`, `isdw`, `oglw`, `iglw`, `bevl`, `sofi`) parser.

use super::psd_util::DescCursor;
pub use super::psd_styles_model::*;

// ============================================================================
// 4. Legacy `lrFX` & Modern `lfx2`/`lfxs` Parsers & `lfx2` Serializer
// ============================================================================

fn read_fixed_16_16(cur: &mut DescCursor<'_>) -> Result<f32, String> {
    let raw = cur.read_i32()?;
    Ok(raw as f32 / 65536.0)
}

fn read_u16_color5(cur: &mut DescCursor<'_>) -> Result<[u16; 5], String> {
    Ok([
        cur.read_u16()?,
        cur.read_u16()?,
        cur.read_u16()?,
        cur.read_u16()?,
        cur.read_u16()?,
    ])
}

/// Parse Photoshop 5.0 legacy `"lrFX"` binary layer effects block (`load_resource_lrfx` in GIMP `psd-layer-res-load.c`).
pub fn parse_lrfx_block(buf: &[u8]) -> Result<LayerStyles, String> {
    parse_lrfx_block_endian(buf, false)
}

pub fn parse_lrfx_block_endian(buf: &[u8], ibm_pc: bool) -> Result<LayerStyles, String> {
    let mut cur = DescCursor::new(buf, ibm_pc);
    let _version = cur.read_u16()?;
    let count = cur.read_u16()? as usize;
    let mut styles = LayerStyles::default();

    for _ in 0..count {
        if cur.pos + 12 > buf.len() {
            break;
        }
        let raw_sig = cur.read_fourcc()?;
        let sig = if ibm_pc { [raw_sig[3], raw_sig[2], raw_sig[1], raw_sig[0]] } else { raw_sig };
        let raw_eff = cur.read_fourcc()?;
        let effect_name = if ibm_pc { [raw_eff[3], raw_eff[2], raw_eff[1], raw_eff[0]] } else { raw_eff };
        let entry_size = cur.read_u32()? as usize;
        let entry_start = cur.pos;
        if &sig != b"8BIM" && &sig != b"8B64" {
            break;
        }
        if entry_start + entry_size > buf.len() {
            break;
        }

        match &effect_name {
            b"cmnS" if entry_size >= 7 => {
                let _ver = cur.read_u32()?;
                let visible = cur.read_u8()?;
                let _unused = cur.read_u16()?;
                styles.enabled = visible != 0;
            }
            b"dsdw" | b"isdw" if entry_size >= 41 => {
                let ver = cur.read_u32()?;
                let blur = read_fixed_16_16(&mut cur)?;
                let intensity = read_fixed_16_16(&mut cur)?;
                let angle = read_fixed_16_16(&mut cur)?;
                let distance = read_fixed_16_16(&mut cur)?;
                let color = read_u16_color5(&mut cur)?;
                let _bim = cur.read_fourcc()?;
                let blendsig = cur.read_fourcc()?;
                let effect_on = cur.read_u8()? != 0;
                let use_global = cur.read_u8()? != 0;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let chosen_color = if ver == 2 && cur.pos + 10 <= entry_start + entry_size {
                    let nat = read_u16_color5(&mut cur)?;
                    parse_legacy_psd_color(&nat)
                } else {
                    parse_legacy_psd_color(&color)
                };
                let (blend_mode, _) = super::psd_util::parse_psd_blend_key(&blendsig);
                let sh = ShadowStyle {
                    enabled: effect_on,
                    blend_mode,
                    color: chosen_color,
                    opacity,
                    angle_deg: angle,
                    use_global_light: use_global,
                    distance: distance.max(0.0),
                    spread: (intensity / 100.0).clamp(0.0, 1.0),
                    size: blur.max(0.0),
                    noise: 0.0,
                    layer_knock_out: true,
                };
                if &effect_name == b"dsdw" {
                    styles.drop_shadows.push(sh);
                } else {
                    styles.inner_shadows.push(sh);
                }
            }
            b"oglw" if entry_size >= 32 => {
                let ver = cur.read_u32()?;
                let blur = read_fixed_16_16(&mut cur)?;
                let intensity = read_fixed_16_16(&mut cur)?;
                let color = read_u16_color5(&mut cur)?;
                let _bim = cur.read_fourcc()?;
                let effect_mode = cur.read_fourcc()?;
                let effect_on = cur.read_u8()? != 0;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let chosen_color = if (ver == 2 || entry_size == 42) && cur.pos + 10 <= entry_start + entry_size {
                    let nat = read_u16_color5(&mut cur)?;
                    parse_legacy_psd_color(&nat)
                } else {
                    parse_legacy_psd_color(&color)
                };
                let (blend_mode, _) = super::psd_util::parse_psd_blend_key(&effect_mode);
                styles.outer_glow = Some(GlowStyle {
                    enabled: effect_on,
                    blend_mode,
                    fill: StyleFill::Solid(chosen_color),
                    opacity,
                    spread: (intensity / 100.0).clamp(0.0, 1.0),
                    size: blur.max(0.0),
                    range: 0.5,
                    source_center: false,
                });
            }
            b"iglw" if entry_size >= 32 => {
                let ver = cur.read_u32()?;
                let blur = read_fixed_16_16(&mut cur)?;
                let intensity = read_fixed_16_16(&mut cur)?;
                let color = read_u16_color5(&mut cur)?;
                let _bim = cur.read_fourcc()?;
                let effect_mode = cur.read_fourcc()?;
                let effect_on = cur.read_u8()? != 0;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let mut invert_center = false;
                let mut chosen_color = parse_legacy_psd_color(&color);
                if entry_size == 43 && cur.pos + 11 <= entry_start + entry_size {
                    invert_center = cur.read_u8()? != 0;
                    let nat = read_u16_color5(&mut cur)?;
                    if ver == 2 {
                        chosen_color = parse_legacy_psd_color(&nat);
                    }
                } else if entry_size == 33 && cur.pos < entry_start + entry_size {
                    invert_center = cur.read_u8()? != 0;
                }
                let (blend_mode, _) = super::psd_util::parse_psd_blend_key(&effect_mode);
                styles.inner_glow = Some(GlowStyle {
                    enabled: effect_on,
                    blend_mode,
                    fill: StyleFill::Solid(chosen_color),
                    opacity,
                    spread: (intensity / 100.0).clamp(0.0, 1.0),
                    size: blur.max(0.0),
                    range: 0.5,
                    source_center: invert_center,
                });
            }
            b"bevl" if entry_size >= 58 => {
                let ver = cur.read_u32()?;
                let angle_raw = cur.read_i32()?;
                // In PS5 `bevl`, angle can be either Fixed 16.16 (when |angle_raw| > 360) or integer degrees
                let angle = if angle_raw.abs() > 360 {
                    angle_raw as f32 / 65536.0
                } else {
                    angle_raw as f32
                };
                let strength_raw = cur.read_u32()?;
                let strength = if strength_raw > 1000 {
                    strength_raw as f32 / 65536.0
                } else {
                    strength_raw as f32
                };
                let blur_raw = cur.read_u32()?;
                let blur = if blur_raw > 1000 {
                    blur_raw as f32 / 65536.0
                } else {
                    blur_raw as f32
                };
                let _hi_sig = cur.read_fourcc()?;
                let hi_mode_key = cur.read_fourcc()?;
                let _sh_sig = cur.read_fourcc()?;
                let sh_mode_key = cur.read_fourcc()?;
                let hi_col = read_u16_color5(&mut cur)?;
                let sh_col = read_u16_color5(&mut cur)?;
                let bstyle = cur.read_u8()?;
                let hi_op = f32::from(cur.read_u8()?) / 255.0;
                let sh_op = f32::from(cur.read_u8()?) / 255.0;
                let enabled = cur.read_u8()? != 0;
                let use_global = cur.read_u8()? != 0;
                let direction = cur.read_u8()?;
                let (mut hi_final, mut sh_final) = (parse_legacy_psd_color(&hi_col), parse_legacy_psd_color(&sh_col));
                if (ver == 2 || entry_size == 78) && cur.pos + 20 <= entry_start + entry_size {
                    let hi_nat = read_u16_color5(&mut cur)?;
                    let sh_nat = read_u16_color5(&mut cur)?;
                    hi_final = parse_legacy_psd_color(&hi_nat);
                    sh_final = parse_legacy_psd_color(&sh_nat);
                }
                let kind = match bstyle {
                    1 => BevelKind::OuterBevel,
                    3 => BevelKind::Emboss,
                    4 => BevelKind::PillowEmboss,
                    _ => BevelKind::InnerBevel,
                };
                let (highlight_mode, _) = super::psd_util::parse_psd_blend_key(&hi_mode_key);
                let (shadow_mode, _) = super::psd_util::parse_psd_blend_key(&sh_mode_key);
                styles.bevel_emboss = Some(BevelStyle {
                    enabled,
                    kind,
                    direction_up: direction == 0,
                    depth_pct: (strength.max(1.0) * 25.0).clamp(25.0, 400.0),
                    size: blur.max(1.0),
                    soften: 0.0,
                    angle_deg: angle,
                    use_global_light: use_global,
                    altitude_deg: 30.0,
                    highlight_mode,
                    highlight_color: hi_final,
                    highlight_opacity: hi_op,
                    shadow_mode,
                    shadow_color: sh_final,
                    shadow_opacity: sh_op,
                });
            }
            b"sofi" if entry_size >= 34 => {
                let ver = cur.read_u32()?;
                let _bim = cur.read_fourcc()?;
                let blend_key = cur.read_fourcc()?;
                let col = read_u16_color5(&mut cur)?;
                let opacity = f32::from(cur.read_u8()?) / 255.0;
                let enabled = cur.read_u8()? != 0;
                let nat = read_u16_color5(&mut cur)?;
                let final_col = if ver == 2 {
                    parse_legacy_psd_color(&nat)
                } else {
                    parse_legacy_psd_color(&col)
                };
                let (blend_mode, _) = super::psd_util::parse_psd_blend_key(&blend_key);
                styles.color_overlays.push(ColorOverlayStyle {
                    enabled,
                    blend_mode,
                    color: final_col,
                    opacity,
                });
            }
            _ => {}
        }

        // Advance cleanly to next `lrFX` sub-block (in `lrFX`, `cmnS..sofi` have exact `entry_size`, sometimes padded to 2 bytes)
        let next = entry_start + entry_size;
        cur.pos = next.min(buf.len());
        if cur.pos + 6 <= buf.len()
            && &buf[cur.pos..cur.pos + 4] != b"8BIM"
            && &buf[cur.pos..cur.pos + 4] != b"8B64"
            && (&buf[cur.pos + 2..cur.pos + 6] == b"8BIM" || &buf[cur.pos + 2..cur.pos + 6] == b"8B64")
        {
            cur.pos += 2;
        }
    }

    Ok(styles)
}

