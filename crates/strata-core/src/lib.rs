//! `strata-core`: Pure-Rust linear-light CoW tile compositor, groups, clipping masks, typography & brush/smudge/heal kernel.

pub mod color;
pub mod export;
pub mod filters;
pub mod lint;
pub mod paint;
pub mod scene;
pub mod shapes;
pub mod text;
pub mod tile;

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

        // Base circle centered around (30..72, 30..72)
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

        // Full-canvas bright red layer clipped to `mask_disc`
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
        // Outside the disc at (5, 5) MUST remain 100% transparent!
        assert!(flat.get(5, 5).0[3] < 1e-5, "Clipped layer leaked outside base mask!");
        // Inside the disc center at (50, 50) MUST be bright red!
        let center = flat.get(50, 50).to_straight_linear();
        assert!(center[0] > 0.9 && center[1] < 0.05 && center[3] > 0.99);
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
