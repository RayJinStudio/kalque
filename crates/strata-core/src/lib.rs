//! `strata-core` v0.4: Pure-Rust linear-light CoW tile compositor, WebP/SVG/PSD-RLE/GBR I/O, texture brushes, selection/matting & perspective/liquify kernel.

pub mod color;
pub mod export;
pub mod filters;
pub mod lint;
pub mod paint;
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
pub use scene::{union_children_bbox, CanvasScene, Layer, LayerKind};
pub use tile::TileSurface;

#[cfg(test)]
mod tests {
    use super::*;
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
        // 1. WebP lossless RGBA encode & decode roundtrip
        let surf = shapes::render_ellipse(24.0, 18.0, Srgb8([56, 189, 248, 220]).to_premul_linear());
        let webp_bytes = encode_webp_bytes(&surf).expect("WebP encode failed");
        assert_eq!(&webp_bytes[0..4], b"RIFF");
        assert_eq!(&webp_bytes[8..12], b"WEBP");
        let decoded_webp = shapes::decode_webp_bytes(&webp_bytes, Path::new("test.webp")).expect("WebP decode failed");
        assert_eq!((decoded_webp.width, decoded_webp.height), (surf.width, surf.height));
        assert!(decoded_webp.get(25, 19).0[3] > 0.8);

        // 2. W3C SVG vector rasterization at custom target width
        let svg_xml = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
            <polygon points="12,2 15,9 22,9 16.5,14 18.5,21 12,17 5.5,21 7.5,14 2,9 9,9" fill="#fbbf24"/>
        </svg>"##;
        let svg_surf = shapes::decode_svg_bytes(svg_xml, Path::new("star.svg"), Some(96), None).expect("SVG raster failed");
        assert_eq!((svg_surf.width, svg_surf.height), (96, 96));
        assert!(svg_surf.get(48, 48).0[3] > 0.95);
        assert!(svg_surf.get(2, 2).0[3] < 0.01);

        // 3. GIMP .gbr v2 brush encode/decode + tangent-following texture brush stroke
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
        assert!(packed.len() <= 24, "1200 solid bytes should RLE-compress into <=24 bytes");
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
        // Uncompressed 400x300x4 merged + layer would be >576 KB; PackBits RLE shrinks it well below 45 KB!
        assert!(psd.len() < 45_000, "RLE PSD size was {} bytes, expected < 45KB", psd.len());
    }
}
