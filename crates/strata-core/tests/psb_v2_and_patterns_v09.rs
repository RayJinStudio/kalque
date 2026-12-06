#![allow(unused_imports)]
use strata_core::*;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;


#[test]
fn psb_v2_64bit_export_and_30020px_large_document_roundtrip() {
    // 1. Multi-layer PSB (`version == 2`) with groups, adjustments, vector mask & styles
    let mut scene = CanvasScene::new();
    scene.current.width = 160;
    scene.current.height = 120;
    scene.current.resolution_ppi = (300.0, 300.0);

    let mut base = Layer {
        name: "PSB底板".to_string(),
        kind: LayerKind::Shape,
        surface: TileSurface::new_filled(120, 80, Srgb8([30, 64, 175, 255]).to_premul_linear()),
        x: 20,
        y: 20,
        opacity: 1.0,
        fill_opacity: 0.9,
        blend_mode: BlendMode::Normal,
        visible: true,
        is_helper: false,
        clip_to: None,
        vector_mask: Some(PsdVectorMask {
            invert: false,
            not_linked: false,
            disabled: false,
            even_odd: false,
            initial_fill_all: false,
            subpaths: vec![bezier_ellipse_subpath(0.5, 0.5, 0.35, 0.30, VectorPathOp::Combine)],
        }),
        styles: LayerStyles {
            drop_shadows: vec![ShadowStyle::default()],
            ..Default::default()
        },
        psd_meta: None,
        telemetry: PaintTelemetry::default(),
    };
    base.styles.enabled = true;
    scene.upsert_layer(base);

    let psb_bytes = encode_psb_bytes(&scene);
    assert_eq!(&psb_bytes[0..4], b"8BPS");
    assert_eq!(u16::from_be_bytes([psb_bytes[4], psb_bytes[5]]), 2);

    let doc = decode_psd_bytes(&psb_bytes, Path::new("test_v09.psb")).expect("decode v09 psb");
    assert_eq!(doc.version, 2);
    assert_eq!(doc.width, 160);
    assert_eq!(doc.height, 120);
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].name, "PSB底板");
    assert!((doc.layers[0].fill_opacity - 0.9).abs() < 0.02);
    assert!(doc.layers[0].vector_mask.is_some());

    // 2. Ultra-wide `30,020 x 8` canvas (> 30,000 px PSD v1 limit!):
    //    PSD v1 must reject, while PSB v2 (`encode_psd_version_bytes(..., 2)` & auto-promoting `encode_psd_bytes`) succeeds!
    let mut big = CanvasScene::new();
    big.current.width = 30_020;
    big.current.height = 8;
    let mut marker = TileSurface::new(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            marker.set(x, y, Srgb8([250, 80, 40, 255]).to_premul_linear());
        }
    }
    big.upsert_layer(Layer {
        name: "FarRightTile".to_string(),
        kind: LayerKind::Raster,
        surface: marker,
        x: 30_010,
        y: 0,
        opacity: 1.0,
        fill_opacity: 1.0,
        blend_mode: BlendMode::Normal,
        visible: true,
        is_helper: false,
        clip_to: None,
        vector_mask: None,
        styles: LayerStyles::default(),
        psd_meta: None,
        telemetry: PaintTelemetry::default(),
    });

    assert!(encode_psd_version_bytes(&big, 1).is_err());
    let big_psb = encode_psd_version_bytes(&big, 2).expect("encode 30,020px PSB");
    assert_eq!(u16::from_be_bytes([big_psb[4], big_psb[5]]), 2);

    let big_doc = decode_psd_bytes(&big_psb, Path::new("ultra_wide.psb")).expect("decode 30,020px PSB");
    assert_eq!(big_doc.version, 2);
    assert_eq!(big_doc.width, 30_020);
    assert_eq!(big_doc.height, 8);
    assert_eq!(big_doc.layers.len(), 1);
    assert_eq!(big_doc.layers[0].x, 30_010);
    let far_px = big_doc.layers[0].surface.get(4, 4).to_srgb8_dithered(0, 0).0;
    assert!(far_px[0] > 240 && far_px[1] < 100 && far_px[3] == 255, "Got {far_px:?}");
}


#[test]
fn patt_virtual_memory_array_and_ptfl_pattern_fill_roundtrip() {
    // Build a 4x4 semi-transparent checkerboard pattern
    let mut pat_surf = TileSurface::new(4, 4);
    for y in 0..4 {
        for x in 0..4 {
            if (x + y) % 2 == 0 {
                pat_surf.set(x, y, Srgb8([240, 60, 90, 255]).to_premul_linear());
            } else {
                pat_surf.set(x, y, Srgb8([40, 190, 250, 128]).to_premul_linear());
            }
        }
    }
    let pat = PsdPattern::from_surface("Checker4x4", Some("11112222-3333-4444-8555-666677778888"), pat_surf);
    let patt_bytes = encode_patt_block(std::slice::from_ref(&pat));
    let decoded_pats = parse_patt_block(&patt_bytes).expect("parse Patt block");
    assert_eq!(decoded_pats.len(), 1);
    assert_eq!(decoded_pats[0].name, "Checker4x4");
    assert_eq!(decoded_pats[0].pattern_id, "11112222-3333-4444-8555-666677778888");
    assert_eq!(decoded_pats[0].width, 4);
    assert_eq!(decoded_pats[0].height, 4);
    let p00 = decoded_pats[0].surface.get(0, 0).to_srgb8_dithered(0, 0).0;
    let p10 = decoded_pats[0].surface.get(1, 0).to_srgb8_dithered(1, 0).0;
    assert!(p00[0] > 230 && p00[3] == 255);
    assert!(p10[2] > 235 && (124..=132).contains(&p10[3]), "Semi-transparent slot 25 alpha preserved, got {p10:?}");

    // Also test ZIP-compressed (`compression = 2`) VirtualMemoryArray decoding inside `Patt`!
    let mut zip_enc = ZlibEncoder::new(Vec::new(), Compression::default());
    zip_enc.write_all(&[200_u8, 20, 200, 20]).unwrap();
    let zdata = zip_enc.finish().unwrap();
    let vma_len = 23 + zdata.len();
    let mut vmal = Vec::new();
    vmal.extend_from_slice(&0_i32.to_be_bytes());
    vmal.extend_from_slice(&0_i32.to_be_bytes());
    vmal.extend_from_slice(&2_i32.to_be_bytes());
    vmal.extend_from_slice(&2_i32.to_be_bytes());
    vmal.extend_from_slice(&1_u32.to_be_bytes()); // Grayscale 1 channel + 2 mask slots
    vmal.extend_from_slice(&1_u32.to_be_bytes()); // written = 1
    vmal.extend_from_slice(&(vma_len as u32).to_be_bytes());
    vmal.extend_from_slice(&8_u32.to_be_bytes());
    vmal.extend_from_slice(&0_i32.to_be_bytes());
    vmal.extend_from_slice(&0_i32.to_be_bytes());
    vmal.extend_from_slice(&2_i32.to_be_bytes());
    vmal.extend_from_slice(&2_i32.to_be_bytes());
    vmal.extend_from_slice(&8_u16.to_be_bytes());
    vmal.push(2_u8); // compression = 2 (ZIP)
    vmal.extend_from_slice(&zdata);
    vmal.extend_from_slice(&0_u32.to_be_bytes()); // user mask = 0
    vmal.extend_from_slice(&0_u32.to_be_bytes()); // sheet mask = 0

    let mut pbody = Vec::new();
    pbody.extend_from_slice(&1_u32.to_be_bytes());
    pbody.extend_from_slice(&1_u32.to_be_bytes()); // Grayscale = 1
    pbody.extend_from_slice(&2_i16.to_be_bytes());
    pbody.extend_from_slice(&2_i16.to_be_bytes());
    pbody.extend_from_slice(&3_u32.to_be_bytes()); // "Zip"
    for ch_u16 in "Zip".encode_utf16() {
        pbody.extend_from_slice(&ch_u16.to_be_bytes());
    }
    pbody.push(6);
    pbody.extend_from_slice(b"zip-id");
    pbody.extend_from_slice(&3_u32.to_be_bytes());
    pbody.extend_from_slice(&(vmal.len() as u32).to_be_bytes());
    pbody.extend_from_slice(&vmal);
    let mut zip_patt = Vec::new();
    zip_patt.extend_from_slice(&(pbody.len() as u32).to_be_bytes());
    zip_patt.extend_from_slice(&pbody);
    while zip_patt.len() % 4 != 0 {
        zip_patt.push(0);
    }
    let zp = parse_patt_block(&zip_patt).expect("decode ZIP Patt");
    assert_eq!(zp.len(), 1);
    assert_eq!(zp[0].name, "Zip");
    assert!(zp[0].surface.get(0, 0).to_srgb8_dithered(0, 0).0[0] > 190);
    assert!(zp[0].surface.get(1, 0).to_srgb8_dithered(0, 0).0[0] < 30);

    // Full scene `PtFl` + `Patt` roundtrip across BOTH `.psd` and `.psb`!
    let mut scene = CanvasScene::new();
    scene.current.width = 64;
    scene.current.height = 64;
    scene.define_pattern(pat.clone());
    let mut pf_spec = PsdPatternFillSpec {
        pattern_id: pat.pattern_id.clone(),
        pattern_name: pat.name.clone(),
        scale_pct: 100.0,
        angle_deg: 0.0,
        align_with_layer: true,
        linked: true,
        phase: (2.0, 1.0),
        bitmap: None,
    };
    assert!(pf_spec.resolve_from_patterns(&scene.current.patterns));
    let pf_surf = render_pattern_fill_surface(64, 64, 0, 0, None, &pf_spec);
    let mut meta = PsdLayerMeta::default();
    meta.pattern_fill = Some(pf_spec);
    scene.upsert_layer(Layer {
        name: "PatternBG".to_string(),
        kind: LayerKind::Raster,
        surface: pf_surf,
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
        psd_meta: Some(Box::new(meta)),
        telemetry: PaintTelemetry::default(),
    });

    for (ver, fname) in [(1_u16, "ptfl.psd"), (2_u16, "ptfl.psb")] {
        let bytes = encode_psd_version_bytes(&scene, ver).expect("encode PtFl doc");
        let rdoc = decode_psd_bytes(&bytes, Path::new(fname)).expect("decode PtFl doc");
        assert_eq!(rdoc.version, ver);
        assert_eq!(rdoc.patterns.len(), 1);
        assert_eq!(rdoc.patterns[0].pattern_id, pat.pattern_id);
        let l_pf = rdoc.layers[0]
            .psd_meta
            .as_ref()
            .and_then(|m| m.pattern_fill.as_ref())
            .expect("PtFl preserved on layer");
        assert_eq!(l_pf.phase, (2.0, 1.0));
        // At `(2, 1)` with `phase = (2, 1)`, `dx = 0, dy = 0` -> hits pattern texel `(0, 0)` (Red `#f03c5a`)!
        let hit = rdoc.layers[0].surface.get(2, 1).to_srgb8_dithered(0, 0).0;
        assert!(hit[0] > 230 && hit[1] < 80, "Expected red checker hit at phase anchor (2,1), got {hit:?}");
    }
}

