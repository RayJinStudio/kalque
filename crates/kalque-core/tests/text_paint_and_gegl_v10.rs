use kalque_core::{
    apply_displace, apply_median_blur, apply_offset, apply_posterize, apply_procedural_noise,
    apply_threshold, builtin_indexed_palette, decode_psd_bytes, encode_psd_bytes,
    lineart_bucket_fill, paint_pencil, quantize_indexed, render_procedural_noise_surface,
    render_rich_text_block, render_text_along_path, BrushSpec, CanvasScene, DisplaceMode,
    IndexedDitherMode, Layer, LayerKind, LayerStyles, LineArtDetectMode, MedianNeighborhood,
    OffsetEdgeMode, PaintDynamicsSpec, PaintTelemetry, PremulRgba, ProceduralNoiseKind,
    PsdLayerMeta, PsdTextLayerInfo, PsdTextStyleRun, Srgb8, SymmetryMode, TextSpanSpec,
    ThresholdChannel, TileSurface,
};
use kalque_core::paint::{paint_stroke_with_dynamics, sample_arc};
use kalque_core::text::TextAlign;
use std::collections::HashSet;
use std::path::Path;

#[test]
fn rich_text_letter_spacing_vertical_and_text_on_path_work() {
    let narrow = render_rich_text_block(
        &[TextSpanSpec {
            text: "KALQUE".to_string(),
            font_name: "sans".to_string(),
            px_size: 28.0,
            weight: 700,
            letter_spacing: 0.0,
            ..Default::default()
        }],
        None,
        1.2,
        TextAlign::Left,
        false,
    );
    let tracked = render_rich_text_block(
        &[TextSpanSpec {
            text: "KALQUE".to_string(),
            font_name: "sans".to_string(),
            px_size: 28.0,
            weight: 700,
            letter_spacing: 8.0,
            ..Default::default()
        }],
        None,
        1.2,
        TextAlign::Left,
        false,
    );
    assert!(
        tracked.surface.width >= narrow.surface.width + 35,
        "Expected +8px letter_spacing across 5 gaps (~40px) to widen bbox: {} vs {}",
        tracked.surface.width,
        narrow.surface.width
    );

    // Multi-span inline styling + vertical CJK layout
    let vert = render_rich_text_block(
        &[
            TextSpanSpec {
                text: "竖排（测试）\n".to_string(),
                font_name: "cjk".to_string(),
                px_size: 24.0,
                weight: 700,
                color: Srgb8([56, 189, 248, 255]).to_premul_linear(),
                underline: true,
                letter_spacing: 4.0,
                ..Default::default()
            },
            TextSpanSpec {
                text: "第二列。".to_string(),
                font_name: "cjk".to_string(),
                px_size: 24.0,
                weight: 400,
                color: Srgb8([251, 191, 36, 255]).to_premul_linear(),
                ..Default::default()
            },
        ],
        None,
        1.35,
        TextAlign::Left,
        true,
    );
    assert_eq!(vert.line_count, 2);
    assert!(vert.surface.height > vert.surface.width, "Vertical 6-char column should be taller than 2-col width");

    // PSD TySh round-trip for Tracking + Vertical WritingDirection=2
    let mut scene = CanvasScene::new();
    scene.current.width = 300;
    scene.current.height = 400;
    let mut meta = PsdLayerMeta::default();
    meta.text_info = Some(PsdTextLayerInfo {
        transform: [1.0, 0.0, 0.0, 1.0, 120.0, 30.0],
        text: "竖排PSD".to_string(),
        anti_alias: true,
        align: TextAlign::Left,
        box_bounds: None,
        runs: vec![PsdTextStyleRun {
            char_len: 5,
            font_name: "NotoSansCJKsc-Bold".to_string(),
            font_size: 28.0,
            bold: true,
            italic: false,
            underline: true,
            strikethrough: false,
            fill_color: Srgb8([56, 189, 248, 255]).to_premul_linear(),
            tracking: 150,
        }],
        warp_style: Some("warpNone".to_string()),
        warp_value: 0.0,
        line_height_mult: 1.3,
        vertical: true,
    });
    scene.upsert_layer(Layer {
        name: "竖排文字".to_string(),
        kind: LayerKind::Text {
            text: "竖排PSD".to_string(),
            lines: 1,
            font_size: 28.0,
        },
        surface: vert.surface,
        x: 120,
        y: 30,
        opacity: 1.0,
        fill_opacity: 1.0,
        blend_mode: kalque_core::BlendMode::Normal,
        visible: true,
        is_helper: false,
        clip_to: None,
        vector_mask: None,
        styles: LayerStyles::default(),
        psd_meta: Some(Box::new(meta)),
        telemetry: PaintTelemetry::default(),
    });
    let psd = encode_psd_bytes(&scene);
    let doc = decode_psd_bytes(&psd, Path::new("vert_track.psd")).expect("decode vert_track.psd");
    let ti = doc.layers[0].psd_meta.as_ref().unwrap().text_info.as_ref().unwrap();
    assert!(ti.vertical, "Expected vertical WritingDirection=2 to round-trip in PSD TySh");
    assert_eq!(ti.runs[0].tracking, 150, "Expected ATE Tracking=150 to round-trip in PSD TySh");

    // Text along circular arc path
    let arc_chain = vec![sample_arc((160.0, 160.0), 100.0, -150.0, -30.0, 48)];
    let curved = render_text_along_path(
        &[TextSpanSpec {
            text: "CURVED PATH".to_string(),
            font_name: "sans".to_string(),
            px_size: 22.0,
            weight: 700,
            letter_spacing: 2.0,
            ..Default::default()
        }],
        &arc_chain,
        TextAlign::Center,
        0.0,
        0.0,
    );
    assert!(curved.output.surface.content_bbox(0.05).is_some());
}

#[test]
fn lineart_fill_closes_gap_pencil_is_1bit_and_quantize_dithers_palette() {
    // 1. Hand-drawn box with an intentional 10px open gap on the top edge `(45..55, 20)`
    let mut ink = TileSurface::new(100, 100);
    let mut tel = PaintTelemetry::default();
    let black = Srgb8::BLACK.to_premul_linear();
    let pen_1px = BrushSpec {
        radius: 0.5,
        hardness: 1.0,
        ..Default::default()
    };
    let strokes = vec![
        vec![(20.0, 20.0), (44.0, 20.0)],
        vec![(55.0, 20.0), (80.0, 20.0)],
        vec![(80.0, 20.0), (80.0, 80.0)],
        vec![(80.0, 80.0), (20.0, 80.0)],
        vec![(20.0, 80.0), (20.0, 20.0)],
    ];
    paint_pencil(
        &mut ink,
        &strokes,
        pen_1px,
        black,
        kalque_core::BlendMode::Normal,
        true,
        (0.0, 0.0),
        SymmetryMode::None,
        None,
        &mut tel,
    );

    // Verify 1px pencil produced strictly binary alpha (`0.0` or `1.0`), zero anti-aliasing!
    for y in 0..100 {
        for x in 0..100 {
            let a = ink.get(x, y).0[3];
            assert!(a < 1e-5 || a > 0.999, "Pencil must be strictly 1-bit without AA, got alpha={a}");
        }
    }

    // Fill interior at `(50, 50)` on a separate color layer referencing `ink` with `max_gap=16`
    let mut color_layer = TileSurface::new(100, 100);
    let cyan = Srgb8([56, 189, 248, 255]).to_premul_linear();
    let filled_px = lineart_bucket_fill(
        &mut color_layer,
        &ink,
        &[(50, 50)],
        cyan,
        0.30,
        16,
        1,
        LineArtDetectMode::Auto,
        kalque_core::BlendMode::Normal,
    );
    assert!(filled_px > 3000 && filled_px < 4200, "Expected ~3600 interior pixels filled, got {filled_px}");
    assert!(color_layer.get(50, 50).0[3] > 0.99, "Interior center must be filled");
    assert!(color_layer.get(5, 5).0[3] < 1e-5, "Exterior corner must NOT leak through closed 10px gap!");

    // 2. Dynamics gradient stroke + CIE Lab / GameBoy palette quantization
    let mut dyn_surf = TileSurface::new(120, 60);
    let mut dyn_spec = PaintDynamicsSpec::from_preset("calligraphy").unwrap();
    dyn_spec.color_stops = vec![
        (0.0, Srgb8([255, 0, 80, 255]).to_premul_linear()),
        (1.0, Srgb8([0, 220, 255, 255]).to_premul_linear()),
    ];
    paint_stroke_with_dynamics(
        &mut dyn_surf,
        &[vec![(10.0, 30.0), (110.0, 30.0)]],
        BrushSpec {
            radius: 12.0,
            hardness: 0.8,
            spacing: 0.1,
            ..Default::default()
        },
        cyan,
        kalque_core::BlendMode::Normal,
        (0.0, 0.0),
        SymmetryMode::None,
        Some(&dyn_spec),
        &mut tel,
    );

    let gb_pal = builtin_indexed_palette("gameboy").unwrap();
    let q_surf = quantize_indexed(
        &dyn_surf,
        4,
        Some(&gb_pal),
        IndexedDitherMode::Bayer4,
        1.0,
        Some(0.5),
    );
    let mut unique_colors = HashSet::new();
    for y in 0..60 {
        for x in 0..120 {
            let px = q_surf.get(x, y);
            if px.0[3] > 0.5 {
                unique_colors.insert(px.to_srgb8_dithered(0, 0).0);
            }
        }
    }
    assert!(unique_colors.len() <= 4 && !unique_colors.is_empty());
}

#[test]
fn gegl_offset_displace_noise_median_threshold_and_posterize_work() {
    // 1. Offset wrap invariance: shifting by `(dx, dy)` then `(-dx, -dy)` restores exact pixels!
    let noise_map = render_procedural_noise_surface(
        64,
        64,
        ProceduralNoiseKind::Perlin,
        16.0,
        3,
        0.5,
        2.0,
        42,
        Srgb8::BLACK.to_premul_linear(),
        Srgb8::WHITE.to_premul_linear(),
        true,
    );
    let shifted = apply_offset(&noise_map, 19, -27, OffsetEdgeMode::Wrap);
    let restored = apply_offset(&shifted, -19, 27, OffsetEdgeMode::Wrap);
    for y in 0..64 {
        for x in 0..64 {
            let a = noise_map.get(x, y).0;
            let b = restored.get(x, y).0;
            assert!((a[0] - b[0]).abs() < 1e-6);
        }
    }

    // 2. Displace map shifts pixels accurately when map R=1.0 (max +X shift)
    let mut src = TileSurface::new_filled(40, 40, Srgb8::BLACK.to_premul_linear());
    for y in 0..40 {
        for x in 20..40 {
            src.set(x, y, Srgb8::WHITE.to_premul_linear());
        }
    }
    let map_right = TileSurface::new_filled(40, 40, Srgb8([255, 128, 0, 255]).to_premul_linear());
    let disp = apply_displace(
        &src,
        &map_right,
        10.0,
        0.0,
        DisplaceMode::Cartesian,
        OffsetEdgeMode::Clamp,
        0.5,
    );
    // `(15, 20)` samples `(15 + 10 = 25, 20)` which is white!
    assert!(disp.get(15, 20).0[0] > 0.95);

    // 3. Median blur eliminates single-pixel impulse noise while preserving clean background
    let mut noisy_impulse = TileSurface::new_filled(16, 16, Srgb8::BLACK.to_premul_linear());
    noisy_impulse.set(8, 8, Srgb8::WHITE.to_premul_linear());
    let denoised = apply_median_blur(&noisy_impulse, 2, 0.5, MedianNeighborhood::Circle);
    assert!(denoised.get(8, 8).0[0] < 1e-4, "Median filter must remove isolated salt spike");

    // 4. Procedural noise modulation + Threshold + Posterize
    let modulated = apply_procedural_noise(
        &TileSurface::new_filled(32, 32, PremulRgba::from_perceptual_srgba(0.5, 0.5, 0.5, 1.0)),
        0.4,
        ProceduralNoiseKind::Worley,
        10.0,
        2,
        7,
        true,
        false,
    );
    let post = apply_posterize(&modulated, 3, false);
    for y in 0..32 {
        for x in 0..32 {
            let v = post.get(x, y).to_perceptual_srgba()[0];
            let near_level = (v - 0.0).abs() < 0.02 || (v - 0.5).abs() < 0.02 || (v - 1.0).abs() < 0.02;
            assert!(near_level, "3-level posterize must snap to 0.0, 0.5, or 1.0, got {v}");
        }
    }
    let bin = apply_threshold(&modulated, 0.5, 1.0, ThresholdChannel::Value);
    for y in 0..32 {
        for x in 0..32 {
            let v = bin.get(x, y).to_perceptual_srgba()[0];
            assert!(v < 1e-4 || v > 0.999);
        }
    }
}
