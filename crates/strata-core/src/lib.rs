//! `strata-core` v0.3: Pure-Rust linear-light CoW tile compositor, selection/matting, perspective/liquify warp, groups, clipping masks, typography & brush/smudge/heal kernel.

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
pub mod warp;

pub use color::{wcag_contrast_ratio, BlendMode, PremulRgba, Srgb8};
pub use export::{
    encode_jpeg_bytes, encode_png_bytes, encode_psd_bytes, encode_svg_blueprint, write_export_path,
    ExportBlob,
};
pub use lint::{audit_scene, render_annotated_preview, SceneLintReport};
pub use paint::{BrushSpec, PaintTelemetry, SymmetryMode};
pub use scene::{union_children_bbox, CanvasScene, Layer, LayerKind};
pub use tile::TileSurface;

#[cfg(test)]
mod tests {
    use super::*;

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
        // Green screen background with a red subject square `[20..44, 20..44]`
        let green = Srgb8([0, 235, 20, 255]).to_premul_linear();
        let red = Srgb8([220, 40, 50, 255]).to_premul_linear();
        let mut surf = TileSurface::new_filled(64, 64, green);
        for y in 20..44 {
            for x in 20..44 {
                surf.set(x, y, red);
            }
        }

        let keyed = select::apply_chroma_key(&surf, green, 0.18, 0.06, 0.8);
        assert!(keyed.get(2, 2).0[3] < 1e-4, "Green screen corner should be transparent");
        assert!(keyed.get(32, 32).0[3] > 0.99, "Red subject center should remain opaque");

        let cut = select::wand_cutout(&surf, (0, 0), 0.15, 0.0);
        assert!(cut.get(5, 5).0[3] < 1e-4);
        assert!(cut.get(32, 32).0[3] > 0.99);

        let shrunk = select::morph_alpha(&cut, -2.0);
        assert!(shrunk.get(20, 20).0[3] < 1e-4, "Erosion should shave 2px border");
        assert!(shrunk.get(32, 32).0[3] > 0.99);
    }

    #[test]
    fn perspective_homography_and_liquify_warp_work() {
        let src = TileSurface::new_filled(80, 60, Srgb8([56, 189, 248, 255]).to_premul_linear());
        let quad = [(100.0, 50.0), (220.0, 70.0), (200.0, 180.0), (90.0, 160.0)];
        let (warped, ox, oy) = warp::perspective_warp(&src, quad).expect("Homography failed");
        assert_eq!((ox, oy), (90, 50));
        // Midpoint inside quad should be opaque cyan; top-left of bbox outside slanted top edge should be transparent
        assert!(warped.get(155 - ox, 115 - oy).0[3] > 0.98);
        assert!(warped.get(215 - ox, 52 - oy).0[3] < 0.05);

        // Liquify push brush moves pixels smoothly without NaNs
        let mut canvas = TileSurface::new(100, 100);
        for y in 40..60 {
            for x in 40..60 {
                canvas.set(x, y, Srgb8::WHITE.to_premul_linear());
            }
        }
        let mut tel = PaintTelemetry::default();
        warp::paint_warp(&mut canvas, &[vec![(50.0, 50.0), (70.0, 50.0)]], 24.0, 0.8, "push", &mut tel);
        assert!(canvas.get(64, 50).0[3] > 0.5, "Liquify push should displace white square rightward");
    }

    #[test]
    fn jpeg_encode_and_decode_roundtrip() {
        let mut surf = TileSurface::new(64, 48);
        for y in 0..48 {
            for x in 0..64 {
                surf.set(x, y, Srgb8([200, 100, 50, 255]).to_premul_linear());
            }
        }
        let jpg_bytes = encode_jpeg_bytes(&surf, 92).expect("JPEG encode failed");
        assert_eq!(&jpg_bytes[0..2], &[0xFF, 0xD8]);

        let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(&jpg_bytes));
        let decoded = decoder.decode().expect("JPEG decode failed");
        assert_eq!(decoded.len(), 64 * 48 * 3);
        assert!((i32::from(decoded[0]) - 200).abs() <= 4);
    }

    #[test]
    fn psd_header_and_layer_serialization() {
        let mut scene = CanvasScene::new();
        scene.current.width = 64;
        scene.current.height = 64;
        scene.upsert_layer(Layer {
            name: "hero".to_string(),
            kind: LayerKind::Shape,
            surface: shapes::render_ellipse(20.0, 20.0, Srgb8([255, 80, 80, 255]).to_premul_linear()),
            x: 10,
            y: 10,
            opacity: 0.9,
            blend_mode: BlendMode::Normal,
            visible: true,
            is_helper: false,
            clip_to: None,
            telemetry: PaintTelemetry::default(),
        });
        let psd = encode_psd_bytes(&scene);
        assert_eq!(&psd[0..4], b"8BPS");
        assert!(psd.len() > 64 * 64 * 4);
    }
}
