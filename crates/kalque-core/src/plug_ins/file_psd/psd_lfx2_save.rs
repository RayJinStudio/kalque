//! Lossless Photoshop `"lfx2"` Object-Based Layer Effects binary serializer (`encode_lfx2_payload`),
//! writing both primary single-effect descriptors and CC `*Multi` stacks for 100% Photoshop & GIMP compatibility.

use super::psd_layer_res_lrfx::{
    blend_mode_to_desc_enum, encode_desc_color, encode_desc_gradient, grad_kind_to_desc_enum,
    BevelKind, BevelStyle, ColorOverlayStyle, GlowStyle, GradientOverlayStyle, LayerStyles,
    PatternOverlayStyle, SatinStyle, ShadowStyle, StrokePosition, StrokeStyle, StyleFill,
};
use super::psd_layer_res_patt::push_pattern_fill_fields;
use super::psd_util::{encode_action_descriptor, ActionDescriptor, DescValue};

fn encode_shadow_desc(class_id: &str, sh: &ShadowStyle, is_drop: bool) -> ActionDescriptor {
    let mut d = ActionDescriptor::new(class_id);
    d.push("enab", DescValue::Bool(sh.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(sh.blend_mode).to_string(),
        },
    );
    d.push("Clr ", DescValue::Objc(encode_desc_color(sh.color)));
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(sh.opacity * 100.0),
        },
    );
    d.push("uglg", DescValue::Bool(sh.use_global_light));
    d.push(
        "lagl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(sh.angle_deg),
        },
    );
    d.push(
        "Dstn",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(sh.distance),
        },
    );
    d.push(
        "Ckmt",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(sh.spread * 100.0),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(sh.size),
        },
    );
    d.push(
        "Nose",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(sh.noise * 100.0),
        },
    );
    if is_drop {
        d.push("layerConceals", DescValue::Bool(sh.layer_knock_out));
    }
    d
}

fn encode_glow_desc(class_id: &str, g: &GlowStyle, is_inner: bool) -> ActionDescriptor {
    let mut d = ActionDescriptor::new(class_id);
    d.push("enab", DescValue::Bool(g.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(g.blend_mode).to_string(),
        },
    );
    match &g.fill {
        StyleFill::Solid(col) => {
            d.push("Clr ", DescValue::Objc(encode_desc_color(*col)));
        }
        StyleFill::Gradient { stops, .. } => {
            d.push("Grad", DescValue::Objc(encode_desc_gradient(stops)));
        }
        StyleFill::Pattern(spec) => {
            push_pattern_fill_fields(&mut d, spec);
        }
    }
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.opacity * 100.0),
        },
    );
    if is_inner {
        d.push(
            "glwS",
            DescValue::Enum {
                type_id: "IGSr".to_string(),
                value: if g.source_center { "SrcC" } else { "SrcE" }.to_string(),
            },
        );
    }
    d.push(
        "Ckmt",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(g.spread * 100.0),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(g.size),
        },
    );
    d.push(
        "Inpr",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.range * 100.0),
        },
    );
    d
}

fn encode_bevel_desc(b: &BevelStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("ebbl");
    d.push("enab", DescValue::Bool(b.enabled));
    d.push("present", DescValue::Bool(true));
    let style_s = match b.kind {
        BevelKind::OuterBevel => "OtrB",
        BevelKind::InnerBevel => "InrB",
        BevelKind::Emboss => "Embs",
        BevelKind::PillowEmboss => "PlEb",
    };
    d.push(
        "bvlS",
        DescValue::Enum {
            type_id: "BESl".to_string(),
            value: style_s.to_string(),
        },
    );
    d.push(
        "bvlD",
        DescValue::Enum {
            type_id: "BESs".to_string(),
            value: if b.direction_up { "In  " } else { "Out " }.to_string(),
        },
    );
    d.push(
        "srgR",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(b.depth_pct),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(b.size),
        },
    );
    d.push(
        "Sftn",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(b.soften),
        },
    );
    d.push("uglg", DescValue::Bool(b.use_global_light));
    d.push(
        "lagl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(b.angle_deg),
        },
    );
    d.push(
        "Lald",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(b.altitude_deg),
        },
    );
    d.push(
        "hglM",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(b.highlight_mode).to_string(),
        },
    );
    d.push("hglC", DescValue::Objc(encode_desc_color(b.highlight_color)));
    d.push(
        "hglO",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(b.highlight_opacity * 100.0),
        },
    );
    d.push(
        "sdwM",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(b.shadow_mode).to_string(),
        },
    );
    d.push("sdwC", DescValue::Objc(encode_desc_color(b.shadow_color)));
    d.push(
        "sdwO",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(b.shadow_opacity * 100.0),
        },
    );
    d
}

fn encode_satin_desc(s: &SatinStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("ChFX");
    d.push("enab", DescValue::Bool(s.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(s.blend_mode).to_string(),
        },
    );
    d.push("Clr ", DescValue::Objc(encode_desc_color(s.color)));
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(s.opacity * 100.0),
        },
    );
    d.push(
        "lagl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(s.angle_deg),
        },
    );
    d.push(
        "Dstn",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(s.distance),
        },
    );
    d.push(
        "blur",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(s.size),
        },
    );
    d.push("Invr", DescValue::Bool(s.invert));
    d
}

fn encode_solid_fill_desc(c: &ColorOverlayStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("SoFi");
    d.push("enab", DescValue::Bool(c.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(c.blend_mode).to_string(),
        },
    );
    d.push("Clr ", DescValue::Objc(encode_desc_color(c.color)));
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(c.opacity * 100.0),
        },
    );
    d
}

fn encode_offset_pnt(offset_pct: (f32, f32)) -> ActionDescriptor {
    let mut p = ActionDescriptor::new("Pnt ");
    p.push(
        "Hrzn",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(offset_pct.0),
        },
    );
    p.push(
        "Vrtc",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(offset_pct.1),
        },
    );
    p
}

fn encode_gradient_overlay_desc(g: &GradientOverlayStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("GrFl");
    d.push("enab", DescValue::Bool(g.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(g.blend_mode).to_string(),
        },
    );
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.opacity * 100.0),
        },
    );
    d.push("Grad", DescValue::Objc(encode_desc_gradient(&g.stops)));
    d.push(
        "Angl",
        DescValue::UntF {
            unit: *b"#Ang",
            val: f64::from(g.angle_deg),
        },
    );
    d.push(
        "Type",
        DescValue::Enum {
            type_id: "GrdT".to_string(),
            value: grad_kind_to_desc_enum(g.kind).to_string(),
        },
    );
    d.push("Rvrs", DescValue::Bool(g.reverse));
    d.push(
        "Scl ",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(g.scale_pct),
        },
    );
    d.push("Ofst", DescValue::Objc(encode_offset_pnt(g.offset_pct)));
    d
}

fn encode_pattern_overlay_desc(p: &PatternOverlayStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("patternFill");
    d.push("enab", DescValue::Bool(p.enabled));
    d.push("present", DescValue::Bool(true));
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(p.blend_mode).to_string(),
        },
    );
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(p.opacity * 100.0),
        },
    );
    push_pattern_fill_fields(&mut d, &p.spec);
    d
}

fn encode_stroke_desc(s: &StrokeStyle) -> ActionDescriptor {
    let mut d = ActionDescriptor::new("FrFX");
    d.push("enab", DescValue::Bool(s.enabled));
    d.push("present", DescValue::Bool(true));
    let pos_s = match s.position {
        StrokePosition::Outside => "OutF",
        StrokePosition::Inside => "InsF",
        StrokePosition::Center => "CtrF",
    };
    d.push(
        "Styl",
        DescValue::Enum {
            type_id: "FStl".to_string(),
            value: pos_s.to_string(),
        },
    );
    d.push(
        "Md  ",
        DescValue::Enum {
            type_id: "BlnM".to_string(),
            value: blend_mode_to_desc_enum(s.blend_mode).to_string(),
        },
    );
    d.push(
        "Opct",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(s.opacity * 100.0),
        },
    );
    d.push(
        "Sz  ",
        DescValue::UntF {
            unit: *b"#Pxl",
            val: f64::from(s.size),
        },
    );
    match &s.fill {
        StyleFill::Solid(col) => {
            d.push(
                "PntT",
                DescValue::Enum {
                    type_id: "FrFl".to_string(),
                    value: "SClr".to_string(),
                },
            );
            d.push("Clr ", DescValue::Objc(encode_desc_color(*col)));
        }
        StyleFill::Gradient {
            stops,
            kind,
            angle_deg,
            scale_pct,
            reverse,
            offset_pct,
        } => {
            d.push(
                "PntT",
                DescValue::Enum {
                    type_id: "FrFl".to_string(),
                    value: "GrFl".to_string(),
                },
            );
            d.push("Grad", DescValue::Objc(encode_desc_gradient(stops)));
            d.push(
                "Angl",
                DescValue::UntF {
                    unit: *b"#Ang",
                    val: f64::from(*angle_deg),
                },
            );
            d.push(
                "Type",
                DescValue::Enum {
                    type_id: "GrdT".to_string(),
                    value: grad_kind_to_desc_enum(*kind).to_string(),
                },
            );
            d.push("Rvrs", DescValue::Bool(*reverse));
            d.push(
                "Scl ",
                DescValue::UntF {
                    unit: *b"#Prc",
                    val: f64::from(*scale_pct),
                },
            );
            d.push("Ofst", DescValue::Objc(encode_offset_pnt(*offset_pct)));
        }
        StyleFill::Pattern(spec) => {
            d.push(
                "PntT",
                DescValue::Enum {
                    type_id: "FrFl".to_string(),
                    value: "Ptrn".to_string(),
                },
            );
            push_pattern_fill_fields(&mut d, spec);
        }
    }
    d
}

/// Encode `LayerStyles` into a canonical Photoshop `"lfx2"` payload (`oe_version = 0`, `desc_version = 16`, `ActionDescriptor`).
/// Writes both single-effect keys (`DrSh`, `IrSh`, `SoFi`, `GrFl`, `FrFX`) AND Photoshop CC `*Multi` lists when `len > 1`!
pub fn encode_lfx2_payload(styles: &LayerStyles) -> Vec<u8> {
    let mut root = ActionDescriptor::new("null");
    root.push(
        "Scl ",
        DescValue::UntF {
            unit: *b"#Prc",
            val: f64::from(styles.scale_pct),
        },
    );
    root.push("masterFXSwitch", DescValue::Bool(styles.enabled));

    if let Some(first) = styles.drop_shadows.first() {
        root.push("DrSh", DescValue::Objc(encode_shadow_desc("DrSh", first, true)));
        if styles.drop_shadows.len() > 1 {
            let list = styles
                .drop_shadows
                .iter()
                .map(|s| DescValue::Objc(encode_shadow_desc("DrSh", s, true)))
                .collect();
            root.push("dropShadowMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.inner_shadows.first() {
        root.push("IrSh", DescValue::Objc(encode_shadow_desc("IrSh", first, false)));
        if styles.inner_shadows.len() > 1 {
            let list = styles
                .inner_shadows
                .iter()
                .map(|s| DescValue::Objc(encode_shadow_desc("IrSh", s, false)))
                .collect();
            root.push("innerShadowMulti", DescValue::VlLs(list));
        }
    }

    if let Some(ref og) = styles.outer_glow {
        root.push("OrGl", DescValue::Objc(encode_glow_desc("OrGl", og, false)));
    }
    if let Some(ref ig) = styles.inner_glow {
        root.push("IrGl", DescValue::Objc(encode_glow_desc("IrGl", ig, true)));
    }
    if let Some(ref bv) = styles.bevel_emboss {
        root.push("ebbl", DescValue::Objc(encode_bevel_desc(bv)));
    }
    if let Some(ref sa) = styles.satin {
        root.push("ChFX", DescValue::Objc(encode_satin_desc(sa)));
    }

    if let Some(first) = styles.color_overlays.first() {
        root.push("SoFi", DescValue::Objc(encode_solid_fill_desc(first)));
        if styles.color_overlays.len() > 1 {
            let list = styles
                .color_overlays
                .iter()
                .map(|c| DescValue::Objc(encode_solid_fill_desc(c)))
                .collect();
            root.push("solidFillMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.gradient_overlays.first() {
        root.push("GrFl", DescValue::Objc(encode_gradient_overlay_desc(first)));
        if styles.gradient_overlays.len() > 1 {
            let list = styles
                .gradient_overlays
                .iter()
                .map(|g| DescValue::Objc(encode_gradient_overlay_desc(g)))
                .collect();
            root.push("gradientFillMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.pattern_overlays.first() {
        root.push("patternFill", DescValue::Objc(encode_pattern_overlay_desc(first)));
        if styles.pattern_overlays.len() > 1 {
            let list = styles
                .pattern_overlays
                .iter()
                .map(|p| DescValue::Objc(encode_pattern_overlay_desc(p)))
                .collect();
            root.push("patternFillMulti", DescValue::VlLs(list));
        }
    }

    if let Some(first) = styles.strokes.first() {
        root.push("FrFX", DescValue::Objc(encode_stroke_desc(first)));
        if styles.strokes.len() > 1 {
            let list = styles
                .strokes
                .iter()
                .map(|s| DescValue::Objc(encode_stroke_desc(s)))
                .collect();
            root.push("frameFXMulti", DescValue::VlLs(list));
        }
    }

    let mut payload = Vec::new();
    payload.extend_from_slice(&0_u32.to_be_bytes()); // object_effects_version = 0
    payload.extend_from_slice(&16_u32.to_be_bytes()); // descriptor_version = 16
    payload.extend_from_slice(&encode_action_descriptor(&root));
    if payload.len() % 4 != 0 {
        let pad = 4 - (payload.len() % 4);
        payload.resize(payload.len() + pad, 0);
    }
    payload
}

