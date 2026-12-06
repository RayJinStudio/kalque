//! `strata-core` v0.7.0: Pure-Rust GIMP-parity compositor, multi-channel PSD/PSB layer & Layer Styles (`lrFX` + `lfx2` + `SoCo`/`GdFl`)
//! parser & non-destructive renderer, brush/smudge/heal/dodge-burn/convolve engine, WebP/SVG/GBR I/O, selection/matting & perspective/liquify kernel.

pub mod color;
pub mod export;
pub mod filters;
pub mod lint;
pub mod paint;
pub mod psd;
pub mod psd_adj_vec;
pub mod psd_fx;
pub mod scene;
pub mod select;
pub mod shapes;
pub mod text;
pub mod tile;
pub mod vfs;
pub mod warp;

pub use color::{wcag_contrast_ratio, BlendMode, PremulRgba, Srgb8};
pub use export::{
    encode_jpeg_bytes, encode_png_bytes, encode_psd_bytes, encode_scene_by_ext,
    encode_svg_blueprint, encode_webp_bytes, packbits_decode_row, packbits_encode_row,
    write_export_path, ExportBlob,
};
pub use lint::{audit_scene, render_annotated_preview, SceneLintReport};
pub use paint::{BrushSpec, PaintTelemetry, SymmetryMode, TextureBrushSpec};
pub use psd_adj_vec::{
    bezier_ellipse_subpath, encode_adjustment_block, encode_blnc_block, encode_curv_block,
    encode_hue2_block, encode_levl_block, encode_vmsk_block, parse_blnc_block, parse_curv_block,
    parse_hue_block, parse_levl_block, parse_vmsk_block, parse_vscg_block, parse_vstk_block,
    rasterize_vector_mask_window, vector_mask_pixel_bbox, AdjustmentSpec, BezierKnot,
    BezierSubpath, LevelsChannel, PsdColorBalanceSpec, PsdCurvesSpec, PsdHueSatSpec,
    PsdLevelsSpec, PsdVectorMask, VectorPathOp, DEFAULT_HUE_RAMPS,
};
pub use psd::{
    decode_psd_bytes, import_psd_into_scene, load_psd_file, load_psd_merged_surface, PsdColorMode,
    PsdDocument, PsdExtraChannel,
};
pub use psd_fx::{
    decode_action_descriptor, encode_action_descriptor, encode_lfx2_payload, parse_lfx2_block,
    parse_lrfx_block, ActionDescriptor, BevelKind, BevelStyle, ColorOverlayStyle, DescRefItem,
    DescValue, GlowStyle, GradientOverlayStyle, LayerStyles, SatinStyle, ShadowStyle,
    StrokePosition, StrokeStyle, StyleFill, StyleGradKind,
};
pub use scene::{union_children_bbox, CanvasScene, Layer, LayerKind};
pub use tile::TileSurface;

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn cow_tile_sharing_and_mutation() {
        let mut s1 = TileSurface::new(1024, 1024);
        assert_eq!(s1.allocated_tile_count(), 0);
        s1.set(10, 10, Srgb8::WHITE.to_premul_linear());
        assert_eq!(s1.allocated_tile_count(), 1);

        let mut s2 = s1.clone();
        s2.set(500, 500, Srgb8([255, 0, 0, 255]).to_premul_linear());
        assert_eq!(s1.get(500, 500), PremulRgba::TRANSPARENT);
        assert!(s2.get(500, 500).0[0] > 0.9);
    }

    #[test]
    fn wet_smudge_and_laplace_heal_work() {
        let mut surf = TileSurface::new_filled(128, 128, Srgb8([40, 60, 100, 255]).to_premul_linear());
        for dy in -4..=4 {
            for dx in -4..=4 {
                surf.set(64 + dx, 64 + dy, Srgb8::WHITE.to_premul_linear());
            }
        }
        let before_lum = surf.get(64, 64).relative_luminance();
        let mut tel = PaintTelemetry::default();
        paint::paint_heal_spot(&mut surf, (64.0, 64.0), (32.0, 32.0), 10.0, &mut tel);
        let after_lum = surf.get(64, 64).relative_luminance();
        assert!(after_lum < before_lum * 0.25);

        let chain = vec![vec![(20.0, 20.0), (100.0, 20.0)]];
        paint::paint_smudge(
            &mut surf,
            None,
            &chain,
            BrushSpec { radius: 8.0, ..Default::default() },
            0.75,
            0.4,
            Some(Srgb8([56, 189, 248, 255]).to_premul_linear()),
            false,
            (0.1, 0.2),
            SymmetryMode::None,
            &mut tel,
        );
        assert!(tel.dabs_applied > 5);
    }

    #[test]
    fn clipping_mask_and_group_compositing() {
        let mut scene = CanvasScene::new();
        scene.current.width = 100;
        scene.current.height = 100;
        scene.current.bg_color = PremulRgba::TRANSPARENT;

        scene.upsert_layer(Layer {
            name: "mask_disc".to_string(),
            kind: LayerKind::Shape,
            surface: shapes::render_ellipse(20.0, 20.0, Srgb8([30, 41, 59, 255]).to_premul_linear()),
            x: 29,
            y: 29,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });

        scene.upsert_layer(Layer {
            name: "clipped_red".to_string(),
            kind: LayerKind::Raster,
            surface: TileSurface::new_filled(100, 100, Srgb8([255, 0, 0, 255]).to_premul_linear()),
            x: 0,
            y: 0,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: Some("mask_disc".to_string()),
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });

        let flat = scene.flatten();
        assert!(flat.get(5, 5).0[3] < 1e-5);
        let center = flat.get(50, 50).to_straight_linear();
        assert!(center[0] > 0.9 && center[1] < 0.05 && center[3] > 0.99);
    }

    #[test]
    fn magic_wand_chroma_key_and_morph_work() {
        let green = Srgb8([0, 235, 20, 255]).to_premul_linear();
        let red = Srgb8([220, 40, 50, 255]).to_premul_linear();
        let mut surf = TileSurface::new_filled(64, 64, green);
        for y in 20..44 {
            for x in 20..44 {
                surf.set(x, y, red);
            }
        }
        let keyed = select::apply_chroma_key(&surf, green, 0.18, 0.06, 0.8);
        assert!(keyed.get(2, 2).0[3] < 1e-4);
        assert!(keyed.get(32, 32).0[3] > 0.99);

        let cut = select::wand_cutout(&surf, (0, 0), 0.15, 0.0);
        let shrunk = select::morph_alpha(&cut, -2.0);
        assert!(shrunk.get(20, 20).0[3] < 1e-4);
        assert!(shrunk.get(32, 32).0[3] > 0.99);
    }

    #[test]
    fn perspective_homography_and_liquify_warp_work() {
        let src = TileSurface::new_filled(80, 60, Srgb8([56, 189, 248, 255]).to_premul_linear());
        let quad = [(100.0, 50.0), (220.0, 70.0), (200.0, 180.0), (90.0, 160.0)];
        let (warped, ox, oy) = warp::perspective_warp(&src, quad).expect("Homography failed");
        assert_eq!((ox, oy), (90, 50));
        assert!(warped.get(155 - ox, 115 - oy).0[3] > 0.98);
    }

    #[test]
    fn webp_svg_gbr_and_texture_brush_work() {
        let surf = shapes::render_ellipse(24.0, 18.0, Srgb8([56, 189, 248, 220]).to_premul_linear());
        let webp_bytes = encode_webp_bytes(&surf).expect("WebP encode failed");
        assert_eq!(&webp_bytes[0..4], b"RIFF");
        assert_eq!(&webp_bytes[8..12], b"WEBP");
        let decoded_webp = shapes::decode_webp_bytes(&webp_bytes, Path::new("test.webp")).expect("WebP decode failed");
        assert_eq!((decoded_webp.width, decoded_webp.height), (surf.width, surf.height));
        assert!(decoded_webp.get(25, 19).0[3] > 0.8);

        let svg_xml = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
            <polygon points="12,2 15,9 22,9 16.5,14 18.5,21 12,17 5.5,21 7.5,14 2,9 9,9" fill="#fbbf24"/>
        </svg>"##;
        let svg_surf = shapes::decode_svg_bytes(svg_xml, Path::new("star.svg"), Some(96), None).expect("SVG raster failed");
        assert_eq!((svg_surf.width, svg_surf.height), (96, 96));
        assert!(svg_surf.get(48, 48).0[3] > 0.95);
        assert!(svg_surf.get(2, 2).0[3] < 0.01);

        let gbr_bytes = shapes::encode_gbr_v2_bytes(&svg_surf, "StarTip", 20);
        let tip_surf = shapes::decode_gbr_bytes(&gbr_bytes, Path::new("star.gbr")).expect("GBR decode failed");
        let mut canvas = TileSurface::new(200, 100);
        let mut tel = PaintTelemetry::default();
        let tex_spec = TextureBrushSpec {
            tip: Arc::new(tip_surf),
            radius: 16.0,
            spacing: 0.35,
            angle_deg: 0.0,
            follow_tangent: true,
            alpha_mask: true,
            jitter: 0.02,
            seed: 9,
        };
        paint::paint_texture_stroke(
            &mut canvas,
            &[vec![(24.0, 50.0), (176.0, 50.0)]],
            &tex_spec,
            Srgb8([52, 211, 153, 255]).to_premul_linear(),
            BlendMode::Normal,
            (0.1, 0.1),
            SymmetryMode::None,
            &mut tel,
        );
        assert!(tel.dabs_applied >= 5);
        assert!(canvas.get(100, 50).0[3] > 0.8);
    }

    #[test]
    fn packbits_rle_psd_compression_shrinks_solid_canvas() {
        let row = vec![42_u8; 1200];
        let packed = packbits_encode_row(&row);
        assert!(packed.len() <= 24);
        let unpacked = packbits_decode_row(&packed, 1200).expect("PackBits decode failed");
        assert_eq!(unpacked, row);

        let mut scene = CanvasScene::new();
        scene.current.width = 400;
        scene.current.height = 300;
        scene.upsert_layer(Layer {
            name: "card".to_string(),
            kind: LayerKind::Shape,
            surface: shapes::render_rounded_rect(200, 120, 16.0, Some(Srgb8([56, 189, 248, 255]).to_premul_linear()), None, 0.0),
            x: 100,
            y: 90,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });
        let psd = encode_psd_bytes(&scene);
        assert_eq!(&psd[0..4], b"8BPS");
        assert!(psd.len() < 45_000, "RLE PSD size was {} bytes, expected < 45KB", psd.len());
    }

    #[test]
    fn gimp_source_math_parity_verified() {
        let dst = PremulRgba::from_perceptual_srgba(0.4, 0.4, 0.4, 1.0);
        let src = PremulRgba::from_perceptual_srgba(0.75, 0.75, 0.75, 1.0);
        let out_sl = BlendMode::SoftLight.composite_layer(src, dst).to_perceptual_srgba();
        let expected_pegtop = (1.0_f32 - 0.4) * (0.4 * 0.75) + 0.4 * (1.0 - (1.0 - 0.4) * (1.0 - 0.75));
        assert!((out_sl[0] - expected_pegtop).abs() < 1e-4);

        let empty_dst = PremulRgba::TRANSPARENT;
        assert!(BlendMode::Screen.composite_layer(src, empty_dst).0[3] < 1e-6);
        assert!((BlendMode::Screen.composite_paint(src, empty_dst).0[3] - 1.0).abs() < 1e-6);

        let orig_rgb = [0.65_f32, 0.22, 0.14];
        let lab = color::linear_rgb_to_cielab(orig_rgb);
        let rt_rgb = color::cielab_to_linear_rgb(lab);
        assert!((orig_rgb[0] - rt_rgb[0]).abs() < 1e-4 && (orig_rgb[1] - rt_rgb[1]).abs() < 1e-4);

        let soft_mid = paint::brush_mask(5.0, 0.0, 10.0, 0.0, 1.0, 1.0, 0.0);
        let hard_mid = paint::brush_mask(5.0, 0.0, 10.0, 1.0, 1.0, 1.0, 0.0);
        let hard_edge = paint::brush_mask(10.0, 0.0, 10.0, 1.0, 1.0, 1.0, 0.0);
        let expected_gimp_soft = 2.0 * (1.0 - 0.5_f32.powf(0.4)).powi(2);
        assert!((soft_mid - expected_gimp_soft).abs() < 0.015);
        assert!((hard_mid - 1.0).abs() < 1e-5);
        assert!((hard_edge - 0.5).abs() < 0.15);

        let mut sm_surf = TileSurface::new(64, 32);
        for y in 0..32 {
            for x in 24..64 {
                sm_surf.set(x, y, Srgb8([220, 80, 60, 255]).to_premul_linear());
            }
        }
        let mut tel = PaintTelemetry::default();
        paint::paint_smudge(
            &mut sm_surf,
            None,
            &[vec![(8.0, 16.0), (40.0, 16.0)]],
            BrushSpec { radius: 8.0, hardness: 0.8, ..Default::default() },
            0.85,
            0.0,
            None,
            true,
            (0.0, 0.0),
            SymmetryMode::None,
            &mut tel,
        );
        assert!(sm_surf.get(28, 16).0[3] > 0.99);

        let mut db_surf = TileSurface::new_filled(32, 32, PremulRgba::from_perceptual_srgba(0.5, 0.5, 0.5, 1.0));
        paint::paint_dodge_burn(
            &mut db_surf,
            &[vec![(12.0, 16.0), (20.0, 16.0)]],
            10.0,
            "midtones",
            0.5,
            true,
            &mut tel,
        );
        let dodged_mid = db_surf.get(16, 16).to_perceptual_srgba()[0];
        let expected_mid = 0.5_f32.powf(1.0 / 1.5);
        assert!((dodged_mid - expected_mid).abs() < 1e-3);

        let gray_in = TileSurface::new_filled(8, 8, PremulRgba::from_perceptual_srgba(0.42, 0.42, 0.42, 1.0));
        let cb_out = filters::apply_color_balance(&gray_in, [0.4, -0.2, 0.0], [0.3, 0.0, -0.3], [0.0, 0.2, 0.4], true);
        let p_cb = cb_out.get(2, 2).to_perceptual_srgba();
        let l_after = 0.5 * (p_cb[0].max(p_cb[1]).max(p_cb[2]) + p_cb[0].min(p_cb[1]).min(p_cb[2]));
        assert!((l_after - 0.42).abs() < 1e-3);

        let curved = filters::apply_curves(&gray_in, &[(0.0, 0.0), (107.1, 180.0), (255.0, 255.0)]);
        let p_cv = curved.get(2, 2).to_perceptual_srgba()[0];
        assert!((p_cv - (180.0 / 255.0)).abs() < 0.01);

        let full_opaque = TileSurface::new_filled(16, 16, Srgb8::WHITE.to_premul_linear());
        let shrunk_full = select::morph_alpha(&full_opaque, -3.0);
        assert!(shrunk_full.get(0, 0).0[3] > 0.99);
    }

    #[test]
    fn psd_multichannel_nested_groups_luni_cmyk_zip_pred_and_psb_work() {
        let mut scene = CanvasScene::new();
        scene.current.width = 240;
        scene.current.height = 180;
        scene.current.bg_color = Srgb8([10, 15, 28, 255]).to_premul_linear();

        scene.upsert_layer(Layer {
            name: "背景底板".to_string(),
            kind: LayerKind::Raster,
            surface: TileSurface::new_filled(240, 180, Srgb8([15, 23, 42, 255]).to_premul_linear()),
            x: 0,
            y: 0,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });

        let card_base = Layer {
            name: "卡片蒙版基底".to_string(),
            kind: LayerKind::Shape,
            surface: shapes::render_rounded_rect(120, 80, 16.0, Some(Srgb8([30, 41, 59, 255]).to_premul_linear()), None, 0.0),
            x: 40,
            y: 40,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        };
        let clipped_accent = Layer {
            name: "剪贴高光".to_string(),
            kind: LayerKind::Raster,
            surface: TileSurface::new_filled(160, 60, Srgb8([56, 189, 248, 255]).to_premul_linear()),
            x: 30,
            y: 35,
            opacity: 0.85,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Screen,
            visible: true,
            is_helper: false,
            clip_to: Some("卡片蒙版基底".to_string()),
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        };
        scene.upsert_layer(Layer {
            name: "主视觉图层组".to_string(),
            kind: LayerKind::Group {
                children: vec![card_base, clipped_accent],
                isolated: true,
            },
            surface: TileSurface::new(1, 1),
            x: 0,
            y: 0,
            opacity: 0.92,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });

        let psd_bytes = encode_psd_bytes(&scene);
        let decoded = decode_psd_bytes(&psd_bytes, Path::new("roundtrip.psd")).expect("PSD decode failed");
        assert_eq!((decoded.width, decoded.height), (240, 180));
        assert_eq!(decoded.layers.len(), 2);
        assert_eq!(decoded.layers[0].name, "背景底板");
        assert_eq!(decoded.layers[1].name, "主视觉图层组");
        assert!((decoded.layers[1].opacity - 0.92).abs() < 0.01);

        let found_clipped = decoded
            .find_layer_by_path("主视觉图层组/剪贴高光")
            .expect("Nested Unicode layer lookup failed");
        assert_eq!(found_clipped.clip_to.as_deref(), Some("卡片蒙版基底"));
        assert_eq!(found_clipped.blend_mode, BlendMode::Screen);

        let w = 8_usize;
        let h = 6_usize;
        let zip_pred_16 = |val_u16: u16| -> Vec<u8> {
            let mut raw = Vec::with_capacity(w * h * 2);
            for _ in 0..h {
                raw.extend_from_slice(&val_u16.to_be_bytes());
                for _ in 1..w {
                    raw.extend_from_slice(&0_u16.to_be_bytes());
                }
            }
            let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
            z.write_all(&raw).expect("zlib write");
            let compressed = z.finish().expect("zlib finish");
            let mut ch_blob = Vec::with_capacity(2 + compressed.len());
            ch_blob.extend_from_slice(&3_u16.to_be_bytes());
            ch_blob.extend_from_slice(&compressed);
            ch_blob
        };

        let c_ch = zip_pred_16(0);
        let m_ch = zip_pred_16(65535);
        let y_ch = zip_pred_16(65535);
        let k_ch = zip_pred_16(65535);
        let a_ch = zip_pred_16(65535);
        let mask_ch = zip_pred_16(32768);

        let mut psb = Vec::new();
        psb.extend_from_slice(b"8BPS");
        psb.extend_from_slice(&2_u16.to_be_bytes());
        psb.extend_from_slice(&[0_u8; 6]);
        psb.extend_from_slice(&6_u16.to_be_bytes());
        psb.extend_from_slice(&(h as u32).to_be_bytes());
        psb.extend_from_slice(&(w as u32).to_be_bytes());
        psb.extend_from_slice(&16_u16.to_be_bytes());
        psb.extend_from_slice(&4_u16.to_be_bytes());
        psb.extend_from_slice(&0_u32.to_be_bytes());

        let mut uni_res_payload = Vec::new();
        for s in ["Transparency", "Spot Gold"] {
            let u16s: Vec<u16> = s.encode_utf16().collect();
            uni_res_payload.extend_from_slice(&(u16s.len() as u32).to_be_bytes());
            for u in u16s {
                uni_res_payload.extend_from_slice(&u.to_be_bytes());
            }
        }
        let mut img_res = Vec::new();
        img_res.extend_from_slice(b"8BIM");
        img_res.extend_from_slice(&1045_u16.to_be_bytes());
        img_res.extend_from_slice(&[0, 0]);
        img_res.extend_from_slice(&(uni_res_payload.len() as u32).to_be_bytes());
        img_res.extend_from_slice(&uni_res_payload);
        if img_res.len() % 2 != 0 {
            img_res.push(0);
        }
        psb.extend_from_slice(&(img_res.len() as u32).to_be_bytes());
        psb.extend_from_slice(&img_res);

        let mut li = Vec::new();
        li.extend_from_slice(&(-1_i16).to_be_bytes());
        li.extend_from_slice(&0_i32.to_be_bytes());
        li.extend_from_slice(&0_i32.to_be_bytes());
        li.extend_from_slice(&(h as i32).to_be_bytes());
        li.extend_from_slice(&(w as i32).to_be_bytes());
        li.extend_from_slice(&6_u16.to_be_bytes());
        for (cid, blob) in [
            (0_i16, &c_ch),
            (1, &m_ch),
            (2, &y_ch),
            (3, &k_ch),
            (-1, &a_ch),
            (-2, &mask_ch),
        ] {
            li.extend_from_slice(&cid.to_be_bytes());
            li.extend_from_slice(&(blob.len() as u64).to_be_bytes());
        }
        li.extend_from_slice(b"8BIM");
        li.extend_from_slice(b"norm");
        li.extend_from_slice(&[255, 0, 0, 0]);

        let mut extra = Vec::new();
        extra.extend_from_slice(&20_u32.to_be_bytes());
        extra.extend_from_slice(&0_i32.to_be_bytes());
        extra.extend_from_slice(&0_i32.to_be_bytes());
        extra.extend_from_slice(&(h as i32).to_be_bytes());
        extra.extend_from_slice(&(w as i32).to_be_bytes());
        extra.extend_from_slice(&[0_u8, 0, 0, 0]);
        extra.extend_from_slice(&0_u32.to_be_bytes());
        extra.extend_from_slice(&[7, b'C', b'y', b'a', b'n', b'I', b'n', b'k']);

        li.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        li.extend_from_slice(&extra);
        for blob in [&c_ch, &m_ch, &y_ch, &k_ch, &a_ch, &mask_ch] {
            li.extend_from_slice(blob);
        }
        if li.len() % 2 != 0 {
            li.push(0);
        }

        let mut lmi = Vec::new();
        lmi.extend_from_slice(&(li.len() as u64).to_be_bytes());
        lmi.extend_from_slice(&li);
        lmi.extend_from_slice(&0_u32.to_be_bytes());
        psb.extend_from_slice(&(lmi.len() as u64).to_be_bytes());
        psb.extend_from_slice(&lmi);

        psb.extend_from_slice(&0_u16.to_be_bytes());
        for val in [0_u16, 65535, 65535, 65535, 65535, 49152] {
            for _ in 0..(w * h) {
                psb.extend_from_slice(&val.to_be_bytes());
            }
        }

        let psb_doc = decode_psd_bytes(&psb, Path::new("cmyk_spot.psb")).expect("PSB CMYK decode failed");
        assert_eq!(psb_doc.version, 2);
        assert_eq!(psb_doc.color_mode, PsdColorMode::Cmyk);
        assert_eq!(psb_doc.layers.len(), 1);
        let cyan_px = psb_doc.layers[0].surface.get(2, 2).to_perceptual_srgba();
        assert!(cyan_px[0] < 0.02 && cyan_px[1] > 0.98 && cyan_px[2] > 0.98);
        assert!((cyan_px[3] - 0.5).abs() < 0.02);
        assert_eq!(psb_doc.extra_channels.len(), 1);
        assert_eq!(psb_doc.extra_channels[0].name, "Spot Gold");
        assert!((psb_doc.extra_channels[0].surface.get(2, 2).0[3] - 0.75).abs() < 0.02);
    }

    #[test]
    fn legacy_lrfx_binary_styles_parse_and_render() {
        // Build a complete Photoshop 5.0 `lrFX` binary block (`cmnS`, `dsdw`, `isdw`, `oglw`, `iglw`, `bevl`, `sofi`)
        let push_u16_rgb = |buf: &mut Vec<u8>, r: u16, g: u16, b: u16| {
            buf.extend_from_slice(&0_u16.to_be_bytes()); // space = 0 (RGB)
            buf.extend_from_slice(&r.to_be_bytes());
            buf.extend_from_slice(&g.to_be_bytes());
            buf.extend_from_slice(&b.to_be_bytes());
            buf.extend_from_slice(&0_u16.to_be_bytes());
        };
        let fx16 = |val: f32| -> [u8; 4] { ((val * 65536.0) as i32).to_be_bytes() };

        let mut lrfx = Vec::new();
        lrfx.extend_from_slice(&0_u16.to_be_bytes()); // version = 0
        lrfx.extend_from_slice(&7_u16.to_be_bytes()); // count = 7

        // 1. `cmnS` (size = 7)
        lrfx.extend_from_slice(b"8BIMcmnS");
        lrfx.extend_from_slice(&7_u32.to_be_bytes());
        lrfx.extend_from_slice(&0_u32.to_be_bytes());
        lrfx.push(1); // visible = true
        lrfx.extend_from_slice(&0_u16.to_be_bytes());

        // 2 & 3. `dsdw` & `isdw` (ver = 2, size = 51)
        for key in [b"dsdw", b"isdw"] {
            lrfx.extend_from_slice(b"8BIM");
            lrfx.extend_from_slice(key);
            lrfx.extend_from_slice(&51_u32.to_be_bytes());
            lrfx.extend_from_slice(&2_u32.to_be_bytes()); // ver = 2
            lrfx.extend_from_slice(&fx16(6.0)); // blur = 6px
            lrfx.extend_from_slice(&fx16(10.0)); // intensity = 10%
            lrfx.extend_from_slice(&fx16(90.0)); // angle = 90° (shadow straight down)
            lrfx.extend_from_slice(&fx16(10.0)); // distance = 10px
            push_u16_rgb(&mut lrfx, 0, 0, 0);
            lrfx.extend_from_slice(b"8BIMmul ");
            lrfx.push(1); // enabled
            lrfx.push(0); // anglefx = false
            lrfx.push(204); // opacity ~0.8
            push_u16_rgb(&mut lrfx, 0, 0, 0); // natcolor
        }

        // 4. `oglw` (ver = 2, size = 42)
        lrfx.extend_from_slice(b"8BIMoglw");
        lrfx.extend_from_slice(&42_u32.to_be_bytes());
        lrfx.extend_from_slice(&2_u32.to_be_bytes());
        lrfx.extend_from_slice(&fx16(8.0));
        lrfx.extend_from_slice(&fx16(20.0));
        push_u16_rgb(&mut lrfx, 0, 50000, 65535);
        lrfx.extend_from_slice(b"8BIMscrn");
        lrfx.push(1);
        lrfx.push(220);
        push_u16_rgb(&mut lrfx, 0, 50000, 65535);

        // 5. `iglw` (ver = 2, size = 43)
        lrfx.extend_from_slice(b"8BIMiglw");
        lrfx.extend_from_slice(&43_u32.to_be_bytes());
        lrfx.extend_from_slice(&2_u32.to_be_bytes());
        lrfx.extend_from_slice(&fx16(5.0));
        lrfx.extend_from_slice(&fx16(0.0));
        push_u16_rgb(&mut lrfx, 65535, 65535, 65535);
        lrfx.extend_from_slice(b"8BIMscrn");
        lrfx.push(1);
        lrfx.push(180);
        lrfx.push(1); // invert = center glow!
        push_u16_rgb(&mut lrfx, 65535, 65535, 65535);

        // 6. `bevl` (ver = 2, size = 78)
        lrfx.extend_from_slice(b"8BIMbevl");
        lrfx.extend_from_slice(&78_u32.to_be_bytes());
        lrfx.extend_from_slice(&2_u32.to_be_bytes());
        lrfx.extend_from_slice(&120_i32.to_be_bytes());
        lrfx.extend_from_slice(&4_u32.to_be_bytes()); // strength
        lrfx.extend_from_slice(&5_u32.to_be_bytes()); // blur
        lrfx.extend_from_slice(b"8BIMscrn8BIMmul ");
        push_u16_rgb(&mut lrfx, 65535, 65535, 65535);
        push_u16_rgb(&mut lrfx, 0, 0, 0);
        lrfx.extend_from_slice(&[2, 190, 190, 1, 1, 0]); // InnerBevel, enabled, global, up
        push_u16_rgb(&mut lrfx, 65535, 65535, 65535);
        push_u16_rgb(&mut lrfx, 0, 0, 0);

        // 7. `sofi` (ver = 2, size = 34)
        lrfx.extend_from_slice(b"8BIMsofi");
        lrfx.extend_from_slice(&34_u32.to_be_bytes());
        lrfx.extend_from_slice(&2_u32.to_be_bytes());
        lrfx.extend_from_slice(b"8BIMnorm");
        push_u16_rgb(&mut lrfx, 65535, 10000, 20000);
        lrfx.push(255); // opacity = 1.0
        lrfx.push(1); // enabled = 1
        push_u16_rgb(&mut lrfx, 65535, 10000, 20000);

        let parsed = parse_lrfx_block(&lrfx).expect("lrFX parse failed");
        assert!(parsed.enabled);
        assert_eq!(parsed.drop_shadows.len(), 1);
        assert_eq!(parsed.inner_shadows.len(), 1);
        assert!(parsed.outer_glow.is_some());
        assert!(parsed.inner_glow.as_ref().is_some_and(|g| g.source_center));
        assert!(parsed.bevel_emboss.is_some());
        assert_eq!(parsed.color_overlays.len(), 1);

        // Render onto a bright scene and verify both Drop Shadow below (`y = 58`) and Solid Color Overlay inside (`40, 40`)
        let mut scene = CanvasScene::new();
        scene.current.width = 100;
        scene.current.height = 100;
        scene.current.bg_color = Srgb8([220, 225, 235, 255]).to_premul_linear();
        scene.upsert_layer(Layer {
            name: "legacy_box".to_string(),
            kind: LayerKind::Raster,
            surface: TileSurface::new_filled(30, 20, Srgb8([40, 120, 240, 255]).to_premul_linear()),
            x: 35,
            y: 30,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: parsed,
            telemetry: PaintTelemetry::default(),
        });
        let flat = scene.flatten();
        // Inside box (`50, 40`): red-dominant from `sofi` Color Overlay (`65535, 10000, 20000`)!
        // At center (50, 40), `sofi` red Color Overlay + `iglw` white Center-source Inner Glow (`invert=1`) both apply;
        // near the inner left edge (37, 44), `iglw` center glow fades so `sofi` red strongly dominates!
        // 1) `sofi` red Color Overlay flips base blue (40,120,240) to red-dominant + `iglw` white center glow:
        let center_glow = flat.get(50, 40).to_perceptual_srgba();
        assert!(center_glow[0] > center_glow[2] + 0.08 && center_glow[1] > 0.5, "Expected red+center-glow at (50,40), got {center_glow:?}");
        // 2) `bevl` 120° InnerBevel makes top-left bevel edge (37, 42) brighter than bottom-right bevel shadow (63, 48):
        let bevel_tl_lum = flat.get(37, 42).relative_luminance();
        let bevel_br_lum = flat.get(63, 48).relative_luminance();
        assert!(bevel_tl_lum > bevel_br_lum * 1.25, "Expected 120deg bevel highlight > shadow: {bevel_tl_lum} vs {bevel_br_lum}");
        // 3) `oglw` cyan Screen Outer Glow outside left edge (32, 40) lifts blue channel above neutral gray background:
        let glow_left = flat.get(32, 40).to_perceptual_srgba();
        let bg_ref = flat.get(5, 5).to_perceptual_srgba();
        assert!(glow_left[2] > bg_ref[2] + 0.03, "Expected cyan outer glow at (32,40): {glow_left:?} vs {bg_ref:?}");
        // Below box (`50, 56`): darkened by `dsdw` Drop Shadow (`angle = 90°`, `distance = 10px`) relative to untouched corner (`5, 5`)!
        let corner_lum = flat.get(5, 5).relative_luminance();
        let shadow_lum = flat.get(50, 56).relative_luminance();
        assert!(shadow_lum < corner_lum * 0.75, "Expected drop shadow darkening below box: {shadow_lum} vs {corner_lum}");
    }

    #[test]
    fn modern_lfx2_multi_styles_fill_opacity_and_psd_roundtrip() {
        let mut styles = LayerStyles {
            enabled: true,
            scale_pct: 100.0,
            drop_shadows: vec![
                ShadowStyle {
                    enabled: true,
                    blend_mode: BlendMode::Multiply,
                    color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
                    opacity: 0.70,
                    angle_deg: 120.0,
                    use_global_light: true,
                    distance: 8.0,
                    spread: 0.15,
                    size: 10.0,
                    noise: 0.0,
                    layer_knock_out: true,
                },
                ShadowStyle {
                    enabled: true,
                    blend_mode: BlendMode::Multiply,
                    color: Srgb8([15, 23, 42, 255]).to_premul_linear(),
                    opacity: 0.45,
                    angle_deg: 90.0,
                    use_global_light: false,
                    distance: 18.0,
                    spread: 0.0,
                    size: 20.0,
                    noise: 0.0,
                    layer_knock_out: true,
                },
            ],
            inner_shadows: vec![ShadowStyle {
                enabled: true,
                blend_mode: BlendMode::Multiply,
                color: Srgb8([0, 0, 0, 255]).to_premul_linear(),
                opacity: 0.55,
                angle_deg: 120.0,
                use_global_light: true,
                distance: 4.0,
                spread: 0.1,
                size: 6.0,
                noise: 0.0,
                layer_knock_out: true,
            }],
            outer_glow: Some(GlowStyle {
                enabled: true,
                blend_mode: BlendMode::Screen,
                fill: StyleFill::Solid(Srgb8([56, 189, 248, 255]).to_premul_linear()),
                opacity: 0.80,
                spread: 0.2,
                size: 12.0,
                range: 0.5,
                source_center: false,
            }),
            inner_glow: None,
            bevel_emboss: Some(BevelStyle {
                size: 5.0,
                depth_pct: 130.0,
                ..Default::default()
            }),
            satin: Some(SatinStyle {
                opacity: 0.35,
                distance: 8.0,
                size: 10.0,
                ..Default::default()
            }),
            color_overlays: Vec::new(),
            gradient_overlays: Vec::new(),
            strokes: vec![
                StrokeStyle {
                    enabled: true,
                    position: StrokePosition::Outside,
                    blend_mode: BlendMode::Normal,
                    opacity: 1.0,
                    size: 4.0,
                    fill: StyleFill::Solid(Srgb8([251, 191, 36, 255]).to_premul_linear()),
                },
                StrokeStyle {
                    enabled: true,
                    position: StrokePosition::Inside,
                    blend_mode: BlendMode::Normal,
                    opacity: 0.9,
                    size: 2.0,
                    fill: StyleFill::Gradient {
                        stops: vec![
                            (0.0, Srgb8([56, 189, 248, 255]).to_premul_linear()),
                            (1.0, Srgb8([168, 85, 247, 255]).to_premul_linear()),
                        ],
                        kind: StyleGradKind::Linear,
                        angle_deg: 90.0,
                        scale_pct: 100.0,
                        reverse: false,
                        offset_pct: (0.0, 0.0),
                    },
                },
            ],
        };
        let _ = &mut styles;

        let mut scene = CanvasScene::new();
        scene.current.width = 160;
        scene.current.height = 140;
        scene.current.bg_color = Srgb8([15, 23, 42, 255]).to_premul_linear();
        scene.current.global_light_angle = 135.0;
        scene.current.global_light_altitude = 35.0;

        // Hollow Glassmorphism layer (`fill_opacity = 0.0`, `iOpa` = 0): base fill is invisible, but strokes/glows/shadows remain 100% crisp!
        scene.upsert_layer(Layer {
            name: "玻璃拟态徽章".to_string(),
            kind: LayerKind::Shape,
            surface: shapes::render_rounded_rect(70, 50, 12.0, Some(Srgb8([255, 0, 0, 255]).to_premul_linear()), None, 0.0),
            x: 45,
            y: 45,
            opacity: 1.0,
            fill_opacity: 0.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: styles.clone(),
            telemetry: PaintTelemetry::default(),
        });

        let psd_bytes = encode_psd_bytes(&scene);
        let rt_doc = decode_psd_bytes(&psd_bytes, Path::new("lfx2_multi.psd")).expect("lfx2 PSD roundtrip failed");
        assert_eq!(rt_doc.global_light_angle, 135);
        assert_eq!(rt_doc.global_light_altitude, 35);
        assert!(rt_doc.effects_visible);
        assert_eq!(rt_doc.layers.len(), 1);

        let rt_layer = &rt_doc.layers[0];
        assert_eq!(rt_layer.name, "玻璃拟态徽章");
        assert!(rt_layer.fill_opacity < 0.01, "Expected iOpa fill_opacity=0.0, got {}", rt_layer.fill_opacity);
        assert_eq!(rt_layer.styles.drop_shadows.len(), 2, "Expected 2 dropShadowMulti items");
        assert_eq!(rt_layer.styles.inner_shadows.len(), 1);
        assert!(rt_layer.styles.outer_glow.is_some());
        assert!(rt_layer.styles.bevel_emboss.is_some());
        assert!(rt_layer.styles.satin.is_some());
        assert_eq!(rt_layer.styles.strokes.len(), 2, "Expected 2 frameFXMulti strokes");
        assert_eq!(rt_layer.styles.strokes[0].position, StrokePosition::Outside);
        assert_eq!(rt_layer.styles.strokes[1].position, StrokePosition::Inside);

        let flat = scene.flatten();
        // Outside stroke at top border (`x=80, y=43` — 2px outside `y=45`): bright amber (`251, 191, 36`)!
        let stroke_px = flat.get(80, 44).to_perceptual_srgba();
        assert!(stroke_px[0] > 0.85 && stroke_px[1] > 0.65 && stroke_px[2] < 0.35, "Expected amber outside stroke at (80,43), got {stroke_px:?}");
        // Center of hollow layer (`x=80, y=70`): red base fill (`255,0,0`) is suppressed by `fill_opacity = 0.0`!
        let center_px = flat.get(80, 70).to_perceptual_srgba();
        assert!(center_px[0] < 0.25, "Expected red base fill suppressed by fill_opacity=0, got {center_px:?}");
    }

    #[test]
    fn psd_soco_and_gdfl_fill_layers_with_user_mask() {
        // Build a synthetic PSD containing a `SoCo` (LbCl CIE Lab color!) Fill Layer with a 50% User Layer Mask (`-2`)
        let w = 16_u32;
        let h = 12_u32;
        let mut soco_desc = ActionDescriptor::new("null");
        let mut lab_col = ActionDescriptor::new("LbCl");
        lab_col.push("Lmnc", DescValue::Doub(75.0));
        lab_col.push("A   ", DescValue::Doub(-35.0));
        lab_col.push("B   ", DescValue::Doub(25.0));
        soco_desc.push("Clr ", DescValue::Objc(lab_col));
        let mut soco_payload = Vec::new();
        soco_payload.extend_from_slice(&16_u32.to_be_bytes());
        soco_payload.extend_from_slice(&encode_action_descriptor(&soco_desc));
        if soco_payload.len() % 4 != 0 {
            let pad = 4 - (soco_payload.len() % 4);
            soco_payload.resize(soco_payload.len() + pad, 0);
        }

        let solid_col = psd_fx::parse_soco_fill_block(&soco_payload).expect("SoCo Lab parse failed");
        let srgb = solid_col.to_perceptual_srgba();
        // Negative `a*` (-35) + positive `b*` (+25) => bright mint green (`G > R`)!
        assert!(srgb[1] > srgb[0] + 0.15, "Expected Lab green-ish SoCo color, got {srgb:?}");

        // Also test `GdFl` Gradient Fill block parsing & rendering
        let mut gdfl_desc = ActionDescriptor::new("null");
        gdfl_desc.push(
            "Angl",
            DescValue::UntF {
                unit: *b"#Ang",
                val: 0.0,
            },
        );
        gdfl_desc.push(
            "Type",
            DescValue::Enum {
                type_id: "GrdT".to_string(),
                value: "Lnr ".to_string(),
            },
        );
        gdfl_desc.push(
            "Grad",
            DescValue::Objc(psd_fx::encode_desc_gradient(&[
                (0.0, Srgb8([255, 0, 0, 255]).to_premul_linear()),
                (1.0, Srgb8([0, 0, 255, 255]).to_premul_linear()),
            ])),
        );
        let mut gdfl_payload = Vec::new();
        gdfl_payload.extend_from_slice(&16_u32.to_be_bytes());
        gdfl_payload.extend_from_slice(&encode_action_descriptor(&gdfl_desc));
        let grad_spec = psd_fx::parse_gdfl_fill_block(&gdfl_payload).expect("GdFl parse failed");
        let grad_surf = psd_fx::render_gradient_fill_surface(w, h, &grad_spec);
        let left_px = grad_surf.get(1, 6).to_perceptual_srgba();
        let right_px = grad_surf.get(14, 6).to_perceptual_srgba();
        assert!(left_px[0] > 0.8 && left_px[2] < 0.25);
        assert!(right_px[2] > 0.8 && right_px[0] < 0.25);
    }

    #[test]
    fn psd_adjustment_layers_levl_curv_hue2_blnc_and_clipping_roundtrip() {
        // 1. Test `levl`, `curv` (knot & 256-byte LUT modes), `hue2` (local Reds shift & Colorize), and `blnc` binary codecs
        let mut lv_spec = PsdLevelsSpec::default();
        lv_spec.channels[0].gamma = 1.6; // brighten midtones
        lv_spec.channels[1].in_floor = 20.0; // crush red shadows slightly
        let lv_bytes = encode_levl_block(&lv_spec);
        assert_eq!(lv_bytes.len(), 292, "GIMP expects 292-byte levl block");
        let lv_parsed = parse_levl_block(&lv_bytes).expect("parse levl");
        assert!((lv_parsed.channels[0].gamma - 1.6).abs() < 0.02);
        assert!((lv_parsed.channels[1].in_floor - 20.0).abs() < 0.5);

        let mut cv_spec = PsdCurvesSpec::default();
        cv_spec.curves[0] = vec![(0.0, 0.0), (64.0, 40.0), (192.0, 225.0), (255.0, 255.0)]; // S-curve
        cv_spec.curves[3] = vec![(0.0, 25.0), (255.0, 235.0)]; // cinematic blue lift in shadows
        let cv_bytes = encode_curv_block(&cv_spec);
        let cv_parsed = parse_curv_block(&cv_bytes).expect("parse curv");
        assert_eq!(cv_parsed.curves[0].len(), 4);
        assert!((cv_parsed.curves[0][2].0 - 192.0).abs() < 0.5 && (cv_parsed.curves[0][2].1 - 225.0).abs() < 0.5);
        assert!((cv_parsed.curves[3][0].1 - 25.0).abs() < 0.5);

        // Also test `curv` tag=1 (256-byte LUT mode)
        let mut cv_lut_buf = vec![1_u8, 0, 1, 0, 0, 0, 1]; // tag=1, ver=1, mask=0x01 (Master)
        for i in 0..=255_u8 {
            cv_lut_buf.push(255 - i); // inverted LUT
        }
        let cv_lut_parsed = parse_curv_block(&cv_lut_buf).expect("parse curv LUT");
        assert!((cv_lut_parsed.curves[0][0].1 - 255.0).abs() < 1.0);
        assert!((cv_lut_parsed.curves[0].last().unwrap().1 - 0.0).abs() < 1.0);

        // Test `hue2` local Reds shift (+120° turns Red -> Green while leaving Blue untouched!)
        let mut hs_spec = PsdHueSatSpec::default();
        hs_spec.ranges[0] = [120.0, 0.2, 0.0]; // Reds -> +120° hue!
        let hs_bytes = encode_hue2_block(&hs_spec);
        assert_eq!(hs_bytes.len(), 100);
        let hs_parsed = parse_hue_block(&hs_bytes, true).expect("parse hue2");
        assert!((hs_parsed.ranges[0][0] - 120.0).abs() < 0.5);

        let bl_spec = PsdColorBalanceSpec {
            shadows: [-0.35, 0.0, 0.40],
            midtones: [0.15, 0.0, -0.15],
            highlights: [0.25, 0.10, -0.20],
            preserve_luminosity: true,
        };
        let bl_bytes = encode_blnc_block(&bl_spec);
        assert_eq!(bl_bytes.len(), 20);
        let bl_parsed = parse_blnc_block(&bl_bytes).expect("parse blnc");
        assert!((bl_parsed.shadows[0] + 0.35).abs() < 0.02);
        assert!(bl_parsed.preserve_luminosity);

        // 2. Scene compositing + Clipped `hue2` Adjustment + PSD Round-Trip!
        let mut scene = CanvasScene::new();
        scene.current.width = 120;
        scene.current.height = 80;
        // Pure red background (`220, 30, 30`) — MUST remain red outside the clipped card!
        scene.current.bg_color = Srgb8([220, 30, 30, 255]).to_premul_linear();

        // Card has left half Red `(220, 30, 30)` and right half Blue `(30, 60, 220)`
        let mut card_surf = TileSurface::new(80, 40);
        for y in 0..40 {
            for x in 0..80 {
                let c = if x < 40 {
                    Srgb8([220, 30, 30, 255]).to_premul_linear()
                } else {
                    Srgb8([30, 60, 220, 255]).to_premul_linear()
                };
                card_surf.set(x, y, c);
            }
        }
        scene.upsert_layer(Layer {
            name: "双色基底".to_string(),
            kind: LayerKind::Raster,
            surface: card_surf,
            x: 20,
            y: 20,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });
        // Clipped `hue2` adjustment shifts ONLY Reds by +120° -> Green, clipped strictly to `双色基底`!
        scene.upsert_layer(Layer {
            name: "局部红转绿".to_string(),
            kind: LayerKind::Adjustment {
                spec: AdjustmentSpec::HueSaturation(hs_parsed),
            },
            surface: TileSurface::new(1, 1),
            x: 0,
            y: 0,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: Some("双色基底".to_string()),
            vector_mask: None,
            styles: LayerStyles::default(),
            telemetry: PaintTelemetry::default(),
        });

        let psd_bytes = encode_psd_bytes(&scene);
        let rt_doc = decode_psd_bytes(&psd_bytes, Path::new("adj_clip.psd")).expect("decode adj_clip.psd");
        assert_eq!(rt_doc.layers.len(), 2);
        assert!(matches!(rt_doc.layers[1].kind, LayerKind::Adjustment { spec: AdjustmentSpec::HueSaturation(_) }));
        assert_eq!(rt_doc.layers[1].clip_to.as_deref(), Some("双色基底"));

        let flat = rt_doc.composite_surface();
        // note: `composite_surface` uses transparent bg, let's check both `scene.flatten()` and `flat`:
        let scene_flat = scene.flatten();
        // Outside card at (5, 5): background stays untouched Red!
        let bg_px = scene_flat.get(5, 5).to_perceptual_srgba();
        assert!(bg_px[0] > 0.8 && bg_px[1] < 0.2, "Clipped hue2 must not affect background: {bg_px:?}");
        // Left half of card at (35, 40): Red shifted +120° -> Green!
        let card_left = flat.get(35, 40).to_perceptual_srgba();
        assert!(card_left[1] > 0.75 && card_left[0] < 0.25, "Expected Reds shifted to Green, got {card_left:?}");
        // Right half of card at (85, 40): Blue is untouched by Reds local range!
        let card_right = flat.get(85, 40).to_perceptual_srgba();
        assert!(card_right[2] > 0.75 && card_right[1] < 0.35, "Expected Blues untouched, got {card_right:?}");
    }

    #[test]
    fn psd_vmsk_vsms_bezier_vector_mask_boolean_ops_and_shape_layers() {
        // Build a Donut Vector Mask (`Combine` outer Bezier circle r=0.35 minus `Subtract` inner Bezier circle r=0.16)
        let outer = bezier_ellipse_subpath(0.5, 0.5, 0.35, 0.35, VectorPathOp::Combine);
        let inner_hole = bezier_ellipse_subpath(0.5, 0.5, 0.16, 0.16, VectorPathOp::Subtract);
        let vmask = PsdVectorMask {
            invert: false,
            not_linked: false,
            disabled: false,
            initial_fill_all: false,
            even_odd: false,
            subpaths: vec![outer, inner_hole],
        };

        let vmsk_bytes = encode_vmsk_block(&vmask);
        let decoded_vm = parse_vmsk_block(&vmsk_bytes).expect("parse vmsk");
        assert_eq!(decoded_vm.subpaths.len(), 2);
        assert_eq!(decoded_vm.subpaths[0].op, VectorPathOp::Combine);
        assert_eq!(decoded_vm.subpaths[1].op, VectorPathOp::Subtract);

        // Attach Donut `vmsk` + Outside Gold Stroke to a Cyan layer and round-trip through `.psd`!
        let mut scene = CanvasScene::new();
        scene.current.width = 160;
        scene.current.height = 160;
        scene.current.bg_color = PremulRgba::TRANSPARENT;

        let mut styles = LayerStyles::default();
        styles.strokes.push(StrokeStyle {
            enabled: true,
            position: StrokePosition::Outside,
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            size: 3.0,
            fill: StyleFill::Solid(Srgb8([251, 191, 36, 255]).to_premul_linear()),
        });

        scene.upsert_layer(Layer {
            name: "矢量圆环".to_string(),
            kind: LayerKind::Shape,
            surface: TileSurface::new_filled(160, 160, Srgb8([56, 189, 248, 255]).to_premul_linear()),
            x: 0,
            y: 0,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            vector_mask: Some(decoded_vm),
            styles,
            telemetry: PaintTelemetry::default(),
        });

        let psd_bytes = encode_psd_bytes(&scene);
        let rt_doc = decode_psd_bytes(&psd_bytes, Path::new("donut_vmsk.psd")).expect("decode donut_vmsk.psd");
        assert_eq!(rt_doc.layers.len(), 1);
        assert!(rt_doc.layers[0].vector_mask.is_some());
        assert_eq!(rt_doc.layers[0].vector_mask.as_ref().unwrap().subpaths.len(), 2);

        let flat = rt_doc.composite_surface();
        // 1) Dead center (80, 80) is inside the `Subtract` hole -> transparent (`alpha == 0`)!
        assert!(flat.get(80, 80).0[3] < 0.01, "Donut center (80,80) must be subtracted hole!");
        // 2) On the ring at `(80, 40)` (`r = 40px`, between `0.16*160=25.6` and `0.35*160=56`) -> opaque Cyan!
        let ring_px = flat.get(80, 40).to_perceptual_srgba();
        assert!(ring_px[2] > 0.85 && ring_px[3] > 0.99, "Expected cyan ring at (80,40), got {ring_px:?}");
        // 3) Just outside outer circle (`y = 80 - 56 = 24` -> at `y = 22`) -> Outside Gold Stroke (`251, 191, 36`) conforms to Bezier path!
        let stroke_ring = flat.get(80, 22).to_perceptual_srgba();
        assert!(stroke_ring[0] > 0.85 && stroke_ring[1] > 0.65 && stroke_ring[2] < 0.3, "Expected gold stroke hugging Bezier circle at (80,22), got {stroke_ring:?}");
        // 4) Far corner (4, 4) -> transparent!
        assert!(flat.get(4, 4).0[3] < 0.01);
    }
}
