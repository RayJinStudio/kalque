//! `strata-core` v0.5.0: Pure-Rust GIMP-parity compositor, multi-channel PSD/PSB layer parser & importer,
//! brush/smudge/heal/dodge-burn/convolve engine, WebP/SVG/GBR I/O, selection/matting & perspective/liquify kernel.

pub mod color;
pub mod export;
pub mod filters;
pub mod lint;
pub mod paint;
pub mod psd;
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
pub use psd::{
    decode_psd_bytes, import_psd_into_scene, load_psd_file, load_psd_merged_surface, PsdColorMode,
    PsdDocument, PsdExtraChannel,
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
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            telemetry: PaintTelemetry::default(),
        });

        scene.upsert_layer(Layer {
            name: "clipped_red".to_string(),
            kind: LayerKind::Raster,
            surface: TileSurface::new_filled(100, 100, Srgb8([255, 0, 0, 255]).to_premul_linear()),
            x: 0,
            y: 0,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: Some("mask_disc".to_string()),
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
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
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
        // 1. Lossless Nested Group (`lsct`) + Unicode (`luni`) + Clipping Mask (`clipping=1`) Round-Trip!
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
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            telemetry: PaintTelemetry::default(),
        });

        let card_base = Layer {
            name: "卡片蒙版基底".to_string(),
            kind: LayerKind::Shape,
            surface: shapes::render_rounded_rect(120, 80, 16.0, Some(Srgb8([30, 41, 59, 255]).to_premul_linear()), None, 0.0),
            x: 40,
            y: 40,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            telemetry: PaintTelemetry::default(),
        };
        let clipped_accent = Layer {
            name: "剪贴高光".to_string(),
            kind: LayerKind::Raster,
            surface: TileSurface::new_filled(160, 60, Srgb8([56, 189, 248, 255]).to_premul_linear()),
            x: 30,
            y: 35,
            opacity: 0.85,
            blend_mode: BlendMode::Screen,
            visible: true,
            is_helper: false,
            clip_to: Some("卡片蒙版基底".to_string()),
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
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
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

        // 2. Synthesize a 16-bit Multi-Channel CMYK (`color_mode = 4`, `bps = 16`) PSB v2 (`version = 2`)
        //    with `ZIP_PRED` (`compression = 3`), User Layer Mask (`channel_id = -2`), and Extra Spot Channel (`0x0415`)!
        let w = 8_usize;
        let h = 6_usize;
        let zip_pred_16 = |val_u16: u16| -> Vec<u8> {
            // Horizontal delta of a constant u16 row `[val, val, ...]` is `[val, 0, 0, ...]`!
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
            ch_blob.extend_from_slice(&3_u16.to_be_bytes()); // PSD_COMP_ZIP_PRED = 3!
            ch_blob.extend_from_slice(&compressed);
            ch_blob
        };

        // Pure Photoshop Cyan in white-zero CMYK: C=0 (100% ink), M=65535, Y=65535, K=65535, Alpha=65535, Mask=32768 (50%)
        let c_ch = zip_pred_16(0);
        let m_ch = zip_pred_16(65535);
        let y_ch = zip_pred_16(65535);
        let k_ch = zip_pred_16(65535);
        let a_ch = zip_pred_16(65535);
        let mask_ch = zip_pred_16(32768);

        let mut psb = Vec::new();
        psb.extend_from_slice(b"8BPS");
        psb.extend_from_slice(&2_u16.to_be_bytes()); // PSB version = 2!
        psb.extend_from_slice(&[0_u8; 6]);
        psb.extend_from_slice(&6_u16.to_be_bytes()); // 4 CMYK + 1 Transparency + 1 Spot Gold!
        psb.extend_from_slice(&(h as u32).to_be_bytes());
        psb.extend_from_slice(&(w as u32).to_be_bytes());
        psb.extend_from_slice(&16_u16.to_be_bytes()); // 16-bit!
        psb.extend_from_slice(&4_u16.to_be_bytes()); // PSD_CMYK = 4!
        psb.extend_from_slice(&0_u32.to_be_bytes()); // Color mode len = 0

        // Image Resource `1045` (`0x0415` `PSD_ALPHA_NAMES_UNI`): ["Transparency", "Spot Gold"]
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
        img_res.extend_from_slice(&[0, 0]); // empty even-padded Pascal name
        img_res.extend_from_slice(&(uni_res_payload.len() as u32).to_be_bytes());
        img_res.extend_from_slice(&uni_res_payload);
        if img_res.len() % 2 != 0 {
            img_res.push(0);
        }
        psb.extend_from_slice(&(img_res.len() as u32).to_be_bytes());
        psb.extend_from_slice(&img_res);

        // Layer & Mask Section (64-bit lengths for PSB v2!)
        let mut li = Vec::new();
        li.extend_from_slice(&(-1_i16).to_be_bytes()); // 1 layer + merged transparency
        li.extend_from_slice(&0_i32.to_be_bytes());
        li.extend_from_slice(&0_i32.to_be_bytes());
        li.extend_from_slice(&(h as i32).to_be_bytes());
        li.extend_from_slice(&(w as i32).to_be_bytes());
        li.extend_from_slice(&6_u16.to_be_bytes()); // C(0), M(1), Y(2), K(3), A(-1), UserMask(-2)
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
        // 20-byte LayerMask record covering `[0, 0, w, h]`, `def_color = 0`, `flags = 0` (enabled)
        extra.extend_from_slice(&20_u32.to_be_bytes());
        extra.extend_from_slice(&0_i32.to_be_bytes());
        extra.extend_from_slice(&0_i32.to_be_bytes());
        extra.extend_from_slice(&(h as i32).to_be_bytes());
        extra.extend_from_slice(&(w as i32).to_be_bytes());
        extra.extend_from_slice(&[0_u8, 0, 0, 0]);
        extra.extend_from_slice(&0_u32.to_be_bytes()); // blending ranges
        extra.extend_from_slice(&[7, b'C', b'y', b'a', b'n', b'I', b'n', b'k']); // 1+7=8 (divisible by 4)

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

        // Merged Image Data Section: Raw (`compression = 0`) across 6 channels (C, M, Y, K, Alpha, Spot Gold=49152)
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
        // Pure cyan (0, 1, 1) masked by 50% user layer mask!
        assert!(cyan_px[0] < 0.02 && cyan_px[1] > 0.98 && cyan_px[2] > 0.98);
        assert!((cyan_px[3] - 0.5).abs() < 0.02, "User layer mask (-2) should halve alpha to ~0.5, got {}", cyan_px[3]);
        assert_eq!(psb_doc.extra_channels.len(), 1);
        assert_eq!(psb_doc.extra_channels[0].name, "Spot Gold");
        assert!((psb_doc.extra_channels[0].surface.get(2, 2).0[3] - 0.75).abs() < 0.02);
    }
}
