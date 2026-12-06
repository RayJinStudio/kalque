//! Modern Photoshop 6+ / CC `"lfx2"` / `"lfxs"` Object-Based Layer Effects parser
//! (including multi-instance `dropShadowMulti`, `innerShadowMulti`, `frameFXMulti`, `solidFillMulti`,
//! `gradientFillMulti`, `patternFillMulti`, and `FrFX` `Pttn` pattern strokes).

use super::psd_layer_res_lrfx::{
    parse_desc_blend_mode, parse_desc_color, parse_desc_grad_kind, parse_desc_gradient_stops,
    BevelKind, BevelStyle, ColorOverlayStyle, GlowStyle, GradientOverlayStyle, LayerStyles,
    PatternOverlayStyle, SatinStyle, ShadowStyle, StrokePosition, StrokeStyle, StyleFill,
    StyleGradKind,
};
use super::psd_layer_res_patt::parse_pattern_fill_desc;
use super::psd_util::{decode_action_descriptor_endian, ActionDescriptor, DescValue};
use crate::app::operations::layer_modes::{BlendMode, Srgb8};

fn parse_shadow_desc(d: &ActionDescriptor, default_mode: BlendMode) -> Option<ShadowStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(default_mode);
    let color = d
        .get_objc("Clr ")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
    let opacity = (d.get_f64("Opct", 75.0) as f32 / 100.0).clamp(0.0, 1.0);
    let use_global_light = d.get_bool("uglg", true);
    let angle_deg = d.get_f64("lagl", 120.0) as f32;
    let distance = (d.get_f64("Dstn", 5.0) as f32).max(0.0);
    let spread = (d.get_f64("Ckmt", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
    let size = (d.get_f64("blur", 5.0) as f32).max(0.0);
    let noise = (d.get_f64("Nose", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
    let layer_knock_out = d.get_bool("layerConceals", true);
    Some(ShadowStyle {
        enabled,
        blend_mode,
        color,
        opacity,
        angle_deg,
        use_global_light,
        distance,
        spread,
        size,
        noise,
        layer_knock_out,
    })
}

fn parse_glow_desc(d: &ActionDescriptor, is_inner: bool) -> Option<GlowStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Screen);
    let fill = if let Some(grad) = d.get_objc("Grad") {
        StyleFill::Gradient {
            stops: parse_desc_gradient_stops(grad),
            kind: StyleGradKind::Radial,
            angle_deg: 0.0,
            scale_pct: 100.0,
            reverse: false,
            offset_pct: (0.0, 0.0),
        }
    } else {
        let col = d
            .get_objc("Clr ")
            .map(parse_desc_color)
            .unwrap_or_else(|| Srgb8([255, 255, 190, 255]).to_premul_linear());
        StyleFill::Solid(col)
    };
    let opacity = (d.get_f64("Opct", 75.0) as f32 / 100.0).clamp(0.0, 1.0);
    let spread = (d.get_f64("Ckmt", 0.0) as f32 / 100.0).clamp(0.0, 1.0);
    let size = (d.get_f64("blur", 10.0) as f32).max(0.0);
    let range = (d.get_f64("Inpr", 50.0) as f32 / 100.0).clamp(0.05, 1.0);
    let source_center = is_inner && d.get_enum_val("glwS") == Some("SrcC");
    Some(GlowStyle {
        enabled,
        blend_mode,
        fill,
        opacity,
        spread,
        size,
        range,
        source_center,
    })
}

fn parse_bevel_desc(d: &ActionDescriptor) -> Option<BevelStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let kind = match d.get_enum_val("bvlS") {
        Some("OtrB") => BevelKind::OuterBevel,
        Some("Embs") => BevelKind::Emboss,
        Some("PlEb") => BevelKind::PillowEmboss,
        _ => BevelKind::InnerBevel,
    };
    let direction_up = d.get_enum_val("bvlD") != Some("Out ");
    let depth_pct = (d.get_f64("srgR", 100.0) as f32).clamp(1.0, 1000.0);
    let size = (d.get_f64("blur", 5.0) as f32).max(0.0);
    let soften = (d.get_f64("Sftn", 0.0) as f32).max(0.0);
    let use_global_light = d.get_bool("uglg", true);
    let angle_deg = d.get_f64("lagl", 120.0) as f32;
    let altitude_deg = (d.get_f64("Lald", 30.0) as f32).clamp(0.0, 90.0);
    let highlight_mode = d
        .get_enum_val("hglM")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Screen);
    let highlight_color = d
        .get_objc("hglC")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::WHITE.to_premul_linear());
    let highlight_opacity = (d.get_f64("hglO", 75.0) as f32 / 100.0).clamp(0.0, 1.0);
    let shadow_mode = d
        .get_enum_val("sdwM")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Multiply);
    let shadow_color = d
        .get_objc("sdwC")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
    let shadow_opacity = (d.get_f64("sdwO", 75.0) as f32 / 100.0).clamp(0.0, 1.0);

    Some(BevelStyle {
        enabled,
        kind,
        direction_up,
        depth_pct,
        size,
        soften,
        angle_deg,
        use_global_light,
        altitude_deg,
        highlight_mode,
        highlight_color,
        highlight_opacity,
        shadow_mode,
        shadow_color,
        shadow_opacity,
    })
}

fn parse_satin_desc(d: &ActionDescriptor) -> Option<SatinStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Multiply);
    let color = d
        .get_objc("Clr ")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8::BLACK.to_premul_linear());
    let opacity = (d.get_f64("Opct", 50.0) as f32 / 100.0).clamp(0.0, 1.0);
    let angle_deg = d.get_f64("lagl", 19.0) as f32;
    let distance = (d.get_f64("Dstn", 11.0) as f32).max(0.0);
    let size = (d.get_f64("blur", 14.0) as f32).max(0.0);
    let invert = d.get_bool("Invr", true);
    Some(SatinStyle {
        enabled,
        blend_mode,
        color,
        opacity,
        angle_deg,
        distance,
        size,
        invert,
    })
}

fn parse_solid_fill_desc(d: &ActionDescriptor) -> Option<ColorOverlayStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let color = d
        .get_objc("Clr ")
        .map(parse_desc_color)
        .unwrap_or_else(|| Srgb8([255, 0, 0, 255]).to_premul_linear());
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    Some(ColorOverlayStyle {
        enabled,
        blend_mode,
        color,
        opacity,
    })
}

pub(crate) fn parse_offset_pnt(d: &ActionDescriptor) -> (f32, f32) {
    if let Some(ofst) = d.get_objc("Ofst") {
        (
            ofst.get_f64("Hrzn", 0.0) as f32,
            ofst.get_f64("Vrtc", 0.0) as f32,
        )
    } else {
        (0.0, 0.0)
    }
}

fn parse_gradient_overlay_desc(d: &ActionDescriptor) -> Option<GradientOverlayStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let stops = d
        .get_objc("Grad")
        .map(parse_desc_gradient_stops)
        .unwrap_or_else(|| {
            vec![
                (0.0, Srgb8::BLACK.to_premul_linear()),
                (1.0, Srgb8::WHITE.to_premul_linear()),
            ]
        });
    let kind = parse_desc_grad_kind(d.get_enum_val("Type"));
    let angle_deg = d.get_f64("Angl", 90.0) as f32;
    let scale_pct = (d.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0);
    let reverse = d.get_bool("Rvrs", false);
    let offset_pct = parse_offset_pnt(d);
    Some(GradientOverlayStyle {
        enabled,
        blend_mode,
        opacity,
        stops,
        kind,
        angle_deg,
        scale_pct,
        reverse,
        offset_pct,
    })
}

fn parse_pattern_overlay_desc(d: &ActionDescriptor) -> Option<PatternOverlayStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let spec = parse_pattern_fill_desc(d, &[]);
    Some(PatternOverlayStyle {
        enabled,
        blend_mode,
        opacity,
        spec,
    })
}

fn parse_stroke_desc(d: &ActionDescriptor) -> Option<StrokeStyle> {
    if !d.get_bool("present", true) {
        return None;
    }
    let enabled = d.get_bool("enab", false);
    let position = match d.get_enum_val("Styl") {
        Some("InsF") => StrokePosition::Inside,
        Some("CtrF") => StrokePosition::Center,
        _ => StrokePosition::Outside,
    };
    let blend_mode = d
        .get_enum_val("Md  ")
        .map(parse_desc_blend_mode)
        .unwrap_or(BlendMode::Normal);
    let opacity = (d.get_f64("Opct", 100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let size = (d.get_f64("Sz  ", 3.0) as f32).max(0.0);
    let fill = match d.get_enum_val("PntT") {
        Some("Ptrn" | "Pttn") => StyleFill::Pattern(parse_pattern_fill_desc(d, &[])),
        Some("GrFl") => {
            let stops = d
                .get_objc("Grad")
                .map(parse_desc_gradient_stops)
                .unwrap_or_else(|| {
                    vec![
                        (0.0, Srgb8::BLACK.to_premul_linear()),
                        (1.0, Srgb8::WHITE.to_premul_linear()),
                    ]
                });
            StyleFill::Gradient {
                stops,
                kind: parse_desc_grad_kind(d.get_enum_val("Type")),
                angle_deg: d.get_f64("Angl", 90.0) as f32,
                scale_pct: (d.get_f64("Scl ", 100.0) as f32).clamp(10.0, 500.0),
                reverse: d.get_bool("Rvrs", false),
                offset_pct: parse_offset_pnt(d),
            }
        }
        _ => {
            let col = d
                .get_objc("Clr ")
                .map(parse_desc_color)
                .unwrap_or_else(|| Srgb8([255, 0, 0, 255]).to_premul_linear());
            StyleFill::Solid(col)
        }
    };
    Some(StrokeStyle {
        enabled,
        position,
        blend_mode,
        opacity,
        size,
        fill,
    })
}

/// Parse modern Photoshop 6.0–CC `"lfx2"` / `"lfxs"` Object-Based Layer Effects block (`oe_version: u32`, `desc_version: u32`, `ActionDescriptor`).
pub fn parse_lfx2_block(buf: &[u8]) -> Result<LayerStyles, String> {
    parse_lfx2_block_endian(buf, false)
}

pub fn parse_lfx2_block_endian(buf: &[u8], ibm_pc: bool) -> Result<LayerStyles, String> {
    if buf.len() < 8 {
        return Err("lfx2 block shorter than 8-byte header".to_string());
    }
    let (root, _) = decode_action_descriptor_endian(&buf[8..], ibm_pc)?;

    let mut styles = LayerStyles {
        enabled: root.get_bool("masterFXSwitch", true),
        scale_pct: (root.get_f64("Scl ", 100.0) as f32).max(1.0),
        ..Default::default()
    };

    for (key, val) in &root.items {
        match (key.as_str(), val) {
            // Multi-instance lists (`dropShadowMulti`, `innerShadowMulti`, `solidFillMulti`, `gradientFillMulti`, `frameFXMulti`)
            ("dropShadowMulti", DescValue::VlLs(list)) => {
                styles.drop_shadows.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                            styles.drop_shadows.push(sh);
                        }
                    }
                }
            }
            ("DrSh", DescValue::Objc(d)) if styles.drop_shadows.is_empty() => {
                if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                    styles.drop_shadows.push(sh);
                }
            }
            ("innerShadowMulti", DescValue::VlLs(list)) => {
                styles.inner_shadows.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                            styles.inner_shadows.push(sh);
                        }
                    }
                }
            }
            ("IrSh", DescValue::Objc(d)) if styles.inner_shadows.is_empty() => {
                if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                    styles.inner_shadows.push(sh);
                }
            }
            ("OrGl", DescValue::Objc(d)) => {
                styles.outer_glow = parse_glow_desc(d, false);
            }
            ("IrGl", DescValue::Objc(d)) => {
                styles.inner_glow = parse_glow_desc(d, true);
            }
            ("ebbl", DescValue::Objc(d)) => {
                styles.bevel_emboss = parse_bevel_desc(d);
            }
            ("ChFX", DescValue::Objc(d)) => {
                styles.satin = parse_satin_desc(d);
            }
            ("solidFillMulti", DescValue::VlLs(list)) => {
                styles.color_overlays.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(co) = parse_solid_fill_desc(d) {
                            styles.color_overlays.push(co);
                        }
                    }
                }
            }
            ("SoFi", DescValue::Objc(d)) if styles.color_overlays.is_empty() => {
                if let Some(co) = parse_solid_fill_desc(d) {
                    styles.color_overlays.push(co);
                }
            }
            ("gradientFillMulti", DescValue::VlLs(list)) => {
                styles.gradient_overlays.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(go) = parse_gradient_overlay_desc(d) {
                            styles.gradient_overlays.push(go);
                        }
                    }
                }
            }
            ("GrFl", DescValue::Objc(d)) if styles.gradient_overlays.is_empty() => {
                if let Some(go) = parse_gradient_overlay_desc(d) {
                    styles.gradient_overlays.push(go);
                }
            }
            ("patternFillMulti", DescValue::VlLs(list)) => {
                styles.pattern_overlays.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(po) = parse_pattern_overlay_desc(d) {
                            styles.pattern_overlays.push(po);
                        }
                    }
                }
            }
            ("patternFill", DescValue::Objc(d)) if styles.pattern_overlays.is_empty() => {
                if let Some(po) = parse_pattern_overlay_desc(d) {
                    styles.pattern_overlays.push(po);
                }
            }
            ("frameFXMulti", DescValue::VlLs(list)) => {
                styles.strokes.clear();
                for item in list {
                    if let DescValue::Objc(d) = item {
                        if let Some(st) = parse_stroke_desc(d) {
                            styles.strokes.push(st);
                        }
                    }
                }
            }
            ("FrFX", DescValue::Objc(d)) if styles.strokes.is_empty() => {
                if let Some(st) = parse_stroke_desc(d) {
                    styles.strokes.push(st);
                }
            }
            // Fallback: inspect `class_id` directly (`add_layer_effects` in GIMP `psd-load.c`)
            (_, DescValue::Objc(d)) => match d.class_id.as_str() {
                "DrSh" if styles.drop_shadows.is_empty() => {
                    if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                        styles.drop_shadows.push(sh);
                    }
                }
                "IrSh" if styles.inner_shadows.is_empty() => {
                    if let Some(sh) = parse_shadow_desc(d, BlendMode::Multiply) {
                        styles.inner_shadows.push(sh);
                    }
                }
                "SoFi" if styles.color_overlays.is_empty() => {
                    if let Some(co) = parse_solid_fill_desc(d) {
                        styles.color_overlays.push(co);
                    }
                }
                "GrFl" if styles.gradient_overlays.is_empty() => {
                    if let Some(go) = parse_gradient_overlay_desc(d) {
                        styles.gradient_overlays.push(go);
                    }
                }
                "patternFill" if styles.pattern_overlays.is_empty() => {
                    if let Some(po) = parse_pattern_overlay_desc(d) {
                        styles.pattern_overlays.push(po);
                    }
                }
                "FrFX" if styles.strokes.is_empty() => {
                    if let Some(st) = parse_stroke_desc(d) {
                        styles.strokes.push(st);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    Ok(styles)
}

