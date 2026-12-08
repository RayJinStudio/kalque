#![allow(unused_imports)]
use kalque_core::*;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;


#[test]
fn psd_tysh_tdta_engine_data_and_txt2_affine_text_reconstruction_work() {
    // 1) Directly verify GIMP `parse_tdta` (`psd-util.c`) on raw PostScript/PDF EngineData with UTF-16BE,
    // escaped parens `\(`, `\)`, CJK glyphs, `FontSet`, multi-run `StyleRun`, and `ParagraphRun`!
    let mut raw_tdta = Vec::new();
    raw_tdta.extend_from_slice(b"<<\n  /EngineDict <<\n    /StyleRun <<\n      /RunArray [\n        << /StyleSheet << /StyleSheetData << /Font 0 /FontSize 34.0 /FauxBold true /Underline true /FillColor << /Type 1 /Values [ 1.0 0.98 0.75 0.14 ] >> >> >> >>\n        << /StyleSheet << /StyleSheetData << /Font 1 /FontSize 26.0 /FauxItalic true /FillColor << /Type 1 /Values [ 1.0 0.22 0.74 0.97 ] >> >> >> >>\n      ]\n      /RunLengthArray [ 6 5 ]\n    >>\n    /ParagraphRun << /RunArray [ << /ParagraphSheet << /Properties << /Justification 2 >> >> >> ] >>\n  >>\n  /ResourceDict <<\n    /FontSet [\n      << /Name (");
    raw_tdta.extend_from_slice(&[0xFE, 0xFF]);
    for u in "NotoSansCJK-Bold".encode_utf16() {
        raw_tdta.extend_from_slice(&u.to_be_bytes());
    }
    raw_tdta.extend_from_slice(b") >>\n      << /Name (");
    raw_tdta.extend_from_slice(&[0xFE, 0xFF]);
    for u in "DejaVuSans(Sub)".encode_utf16() {
        for b in u.to_be_bytes() {
            if matches!(b, b'(' | b')' | b'\\') {
                raw_tdta.push(b'\\');
            }
            raw_tdta.push(b);
        }
    }
    raw_tdta.extend_from_slice(b") >>\n    ]\n  >>\n>>");

    let parsed_tdta = parse_tdta(&raw_tdta).expect("parse_tdta failed");
    let fset = parsed_tdta
        .get("ResourceDict")
        .unwrap()
        .get("FontSet")
        .unwrap()
        .as_slice()
        .unwrap();
    assert_eq!(fset.len(), 2);
    assert_eq!(fset[0].get("Name").unwrap().as_str(), Some("NotoSansCJK-Bold"));
    assert_eq!(fset[1].get("Name").unwrap().as_str(), Some("DejaVuSans(Sub)"));

    // 2) Build a PSD containing a `TySh` text layer with 0x0 empty channel pixels + 1.25x scale & slight rotation
    // plus global `Txt2` engine resource, and verify `decode_psd_bytes` reconstructs `LayerKind::Text` & crisp glyph pixels!
    let theta = -8.0_f64.to_radians();
    let scale = 1.2_f64;
    let tysh_info = PsdTextLayerInfo {
        transform: [
            scale * theta.cos(),
            scale * theta.sin(),
            -scale * theta.sin(),
            scale * theta.cos(),
            24.0,
            78.0,
        ],
        text: "KALQUE视觉".to_string(),
        anti_alias: true,
        align: text::TextAlign::Center,
        box_bounds: None,
        runs: vec![
            PsdTextStyleRun {
                char_len: 6,
                font_name: "NotoSansCJK-Bold".to_string(),
                font_size: 28.0,
                bold: true,
                italic: false,
                underline: true,
                strikethrough: false,
                fill_color: Srgb8([251, 191, 36, 255]).to_premul_linear(),
                tracking: 40,
            },
            PsdTextStyleRun {
                char_len: 2,
                font_name: "NotoSansCJK-Regular".to_string(),
                font_size: 26.0,
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
                fill_color: Srgb8([56, 189, 248, 255]).to_premul_linear(),
                tracking: 0,
            },
        ],
        warp_style: Some("warpNone".to_string()),
        warp_value: 0.0,
        line_height_mult: 1.25,
        vertical: false,
    };
    let tysh_payload = encode_tysh_block(&tysh_info);
    let decoded_tysh = parse_tysh_block(&tysh_payload, true, false).expect("parse_tysh_block failed");
    assert_eq!(decoded_tysh.text, "KALQUE视觉");
    assert_eq!(decoded_tysh.runs.len(), 2);
    assert!(decoded_tysh.runs[0].underline);

    // Assemble minimal PSD with 0x0 raster bounds + `TySh` + global `Txt2`
    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS\x00\x01\x00\x00\x00\x00\x00\x00\x00\x04");
    psd.extend_from_slice(&140_u32.to_be_bytes()); // rows
    psd.extend_from_slice(&260_u32.to_be_bytes()); // cols
    psd.extend_from_slice(&8_u16.to_be_bytes());
    psd.extend_from_slice(&3_u16.to_be_bytes());
    psd.extend_from_slice(&0_u32.to_be_bytes()); // color mode
    psd.extend_from_slice(&0_u32.to_be_bytes()); // image resources

    let mut extra = Vec::new();
    extra.extend_from_slice(&0_u32.to_be_bytes()); // mask
    extra.extend_from_slice(&0_u32.to_be_bytes()); // blend ranges
    extra.extend_from_slice(b"\x04Type\x00\x00\x00"); // 8-byte padded Pascal name
    let mut padded_tysh = tysh_payload.clone();
    while padded_tysh.len() % 4 != 0 {
        padded_tysh.push(0);
    }
    extra.extend_from_slice(b"8BIMTySh");
    extra.extend_from_slice(&(padded_tysh.len() as u32).to_be_bytes());
    extra.extend_from_slice(&padded_tysh);

    let mut li = Vec::new();
    li.extend_from_slice(&1_i16.to_be_bytes()); // 1 layer
    for _ in 0..4 {
        li.extend_from_slice(&0_i32.to_be_bytes()); // 0x0 empty pixel bounds -> forces TySh text reconstruction!
    }
    li.extend_from_slice(&4_u16.to_be_bytes());
    for cid in [0_i16, 1, 2, -1] {
        li.extend_from_slice(&cid.to_be_bytes());
        li.extend_from_slice(&2_u32.to_be_bytes());
    }
    li.extend_from_slice(b"8BIMnorm\xff\x00\x00\x00");
    li.extend_from_slice(&(extra.len() as u32).to_be_bytes());
    li.extend_from_slice(&extra);
    for _ in 0..4 {
        li.extend_from_slice(&0_u16.to_be_bytes()); // raw empty channel
    }
    if li.len() % 2 != 0 {
        li.push(0);
    }

    let mut lmi = Vec::new();
    lmi.extend_from_slice(&(li.len() as u32).to_be_bytes());
    lmi.extend_from_slice(&li);
    lmi.extend_from_slice(&0_u32.to_be_bytes()); // global mask
    // Global `Txt2` block
    let mut txt2_padded = raw_tdta.clone();
    while txt2_padded.len() % 4 != 0 {
        txt2_padded.push(b' ');
    }
    lmi.extend_from_slice(b"8BIMTxt2");
    lmi.extend_from_slice(&(txt2_padded.len() as u32).to_be_bytes());
    lmi.extend_from_slice(&txt2_padded);

    psd.extend_from_slice(&(lmi.len() as u32).to_be_bytes());
    psd.extend_from_slice(&lmi);
    psd.extend_from_slice(&0_u16.to_be_bytes());
    psd.resize(psd.len() + 260 * 140 * 4, 0);

    let doc = decode_psd_bytes(&psd, Path::new("tysh_test.psd")).expect("decode tysh_test.psd");
    assert!(doc.global_text_engine_data.is_some());
    assert_eq!(doc.layers.len(), 1);
    match &doc.layers[0].kind {
        LayerKind::Text { text, .. } => assert_eq!(text, "KALQUE视觉"),
        other => panic!("Expected LayerKind::Text, got {other:?}"),
    }
    assert!(
        doc.layers[0].surface.allocated_tile_count() > 0,
        "Empty-channel TySh layer must reconstruct non-empty glyph pixels!"
    );
}


#[test]
fn psd_smart_object_sold_llnk_embedded_png_nested_psd_and_external_link_warp_work() {
    // 1) Create an embedded PNG asset (pure Emerald `#10b981`)
    let png_surf = TileSurface::new_filled(40, 40, Srgb8([16, 185, 129, 255]).to_premul_linear());
    let png_bytes = encode_png_bytes(&png_surf).expect("encode smart png");

    // 2) Create a nested child `.psd` Smart Object asset (pure Gold `#f59e0b`)!
    let mut child_scene = CanvasScene::new();
    child_scene.current.width = 32;
    child_scene.current.height = 32;
    child_scene.current.bg_color = Srgb8([245, 158, 11, 255]).to_premul_linear();
    let nested_psd_bytes = encode_psd_bytes(&child_scene);

    // 3) Register an external linked PNG in VFS to verify GIMP `get_linked_layer` `liFE` resolution!
    let ext_surf = TileSurface::new_filled(24, 24, Srgb8([236, 72, 153, 255]).to_premul_linear());
    let ext_png_bytes = encode_png_bytes(&ext_surf).expect("encode ext png");
    vfs::vfs_put_asset("/virtual_psd_dir/linked_badge.png", ext_png_bytes);

    let lnk2_payload = encode_lnk2_block(&[
        PsdLinkedAsset {
            link_id: "uuid-png-001".to_string(),
            original_filename: "emerald_card.png".to_string(),
            file_type: *b"PNGf",
            creator: *b"8BIM",
            kind: PsdLinkKind::EmbeddedData,
            embedded_bytes: png_bytes,
            external_full_path: None,
            external_rel_path: None,
            child_doc_id: None,
            mod_time: None,
            locked: false,
        },
        PsdLinkedAsset {
            link_id: "uuid-psd-002".to_string(),
            original_filename: "nested_gold.psd".to_string(),
            file_type: *b"8BPS",
            creator: *b"8BIM",
            kind: PsdLinkKind::EmbeddedData,
            embedded_bytes: nested_psd_bytes,
            external_full_path: None,
            external_rel_path: None,
            child_doc_id: None,
            mod_time: None,
            locked: false,
        },
        PsdLinkedAsset {
            link_id: "uuid-ext-003".to_string(),
            original_filename: "linked_badge.png".to_string(),
            file_type: *b"PNGf",
            creator: *b"8BIM",
            kind: PsdLinkKind::ExternalFile,
            embedded_bytes: Vec::new(),
            external_full_path: None,
            external_rel_path: Some("linked_badge.png".to_string()),
            child_doc_id: None,
            mod_time: None,
            locked: false,
        },
    ]);

    let make_so_layer_extra = |name: &str, uuid: &str, quad: [(f32, f32); 4]| -> Vec<u8> {
        let mut ex = Vec::new();
        ex.extend_from_slice(&0_u32.to_be_bytes());
        ex.extend_from_slice(&0_u32.to_be_bytes());
        ex.push(name.len() as u8);
        ex.extend_from_slice(name.as_bytes());
        let pad = (4 - ((1 + name.len()) % 4)) % 4;
        ex.resize(ex.len() + pad, 0);

        let mut sold = encode_sold_block(&PsdSmartObjectInfo {
            link_id: uuid.to_string(),
            source_width: 40.0,
            source_height: 40.0,
            resolution_ppi: 72.0,
            transform_quad: Some(quad),
            non_affine_quad: Some(quad),
            page_number: 1,
        });
        while sold.len() % 4 != 0 {
            sold.push(0);
        }
        ex.extend_from_slice(b"8BIMSoLd");
        ex.extend_from_slice(&(sold.len() as u32).to_be_bytes());
        ex.extend_from_slice(&sold);
        ex
    };

    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS\x00\x01\x00\x00\x00\x00\x00\x00\x00\x04");
    psd.extend_from_slice(&120_u32.to_be_bytes());
    psd.extend_from_slice(&200_u32.to_be_bytes());
    psd.extend_from_slice(&8_u16.to_be_bytes());
    psd.extend_from_slice(&3_u16.to_be_bytes());
    psd.extend_from_slice(&0_u32.to_be_bytes());
    psd.extend_from_slice(&0_u32.to_be_bytes());

    let specs = [
        ("so_png", "uuid-png-001", [(10.0, 15.0), (65.0, 20.0), (60.0, 85.0), (12.0, 80.0)]),
        ("so_psd", "uuid-psd-002", [(75.0, 20.0), (130.0, 20.0), (130.0, 80.0), (75.0, 80.0)]),
        ("so_ext", "uuid-ext-003", [(140.0, 25.0), (190.0, 25.0), (190.0, 75.0), (140.0, 75.0)]),
    ];
    let mut li = Vec::new();
    li.extend_from_slice(&(specs.len() as i16).to_be_bytes());
    for (nm, uuid, q) in &specs {
        for _ in 0..4 {
            li.extend_from_slice(&0_i32.to_be_bytes()); // empty bounds -> unpacks from `lnk2`!
        }
        li.extend_from_slice(&4_u16.to_be_bytes());
        for cid in [0_i16, 1, 2, -1] {
            li.extend_from_slice(&cid.to_be_bytes());
            li.extend_from_slice(&2_u32.to_be_bytes());
        }
        li.extend_from_slice(b"8BIMnorm\xff\x00\x00\x00");
        let ex = make_so_layer_extra(nm, uuid, *q);
        li.extend_from_slice(&(ex.len() as u32).to_be_bytes());
        li.extend_from_slice(&ex);
    }
    for _ in 0..(specs.len() * 4) {
        li.extend_from_slice(&0_u16.to_be_bytes());
    }
    if li.len() % 2 != 0 {
        li.push(0);
    }

    let mut lmi = Vec::new();
    lmi.extend_from_slice(&(li.len() as u32).to_be_bytes());
    lmi.extend_from_slice(&li);
    lmi.extend_from_slice(&0_u32.to_be_bytes());
    lmi.extend_from_slice(b"8BIMlnk2");
    lmi.extend_from_slice(&(lnk2_payload.len() as u32).to_be_bytes());
    lmi.extend_from_slice(&lnk2_payload);

    psd.extend_from_slice(&(lmi.len() as u32).to_be_bytes());
    psd.extend_from_slice(&lmi);
    psd.extend_from_slice(&0_u16.to_be_bytes());
    psd.resize(psd.len() + 200 * 120 * 4, 0);

    let doc = decode_psd_bytes(&psd, Path::new("/virtual_psd_dir/master.psd")).expect("decode smart object psd");
    assert_eq!(doc.linked_assets.len(), 3);
    let flat = doc.composite_surface();

    // 1) Perspective-warped embedded PNG at `(36, 50)` -> Emerald (`G > 0.65`)
    let p_em = flat.get(36, 50).to_perceptual_srgba();
    assert!(p_em[1] > 0.65 && p_em[0] < 0.25, "Expected emerald smart object at (36,50), got {p_em:?}");
    // 2) Recursively decoded nested `.psd` Smart Object at `(100, 50)` -> Gold (`R > 0.85, G > 0.55`)
    let p_gd = flat.get(100, 50).to_perceptual_srgba();
    assert!(p_gd[0] > 0.85 && p_gd[1] > 0.55 && p_gd[2] < 0.2, "Expected nested PSD gold at (100,50), got {p_gd:?}");
    // 3) External `liFE` relative link `linked_badge.png` at `(165, 50)` -> Pink (`R > 0.85, B > 0.50`)
    let p_pk = flat.get(165, 50).to_perceptual_srgba();
    assert!(p_pk[0] > 0.85 && p_pk[2] > 0.50, "Expected external liFE pink at (165,50), got {p_pk:?}");
}


#[test]
fn psd_all_gimp_image_resources_1005_to_2999_bgr_1033_thumb_and_indexed_1047_work() {
    // Build an Indexed-color PSD with:
    // - `1005` 300x300 PPI, `1008` Caption, `1022` Quick Mask, `1024` + `1069` Selection IDs,
    // - `1025` Working Path + `2000` Saved Path `"HeroMask"` + `2999` Clipping Path `"HeroMask"`,
    // - `1032` Guides (`64.5` vertical, `32.0` horizontal),
    // - `1033` BGR-swapped JPEG Thumbnail (stores pure Blue `[0, 0, 255]` in JPEG -> must swap to Red `[255, 0, 0]`!),
    // - `1039` ICC Profile + `1058` Exif + `1060` XMP + `1065` Layer Comps,
    // - `1046` Indexed color count (`4`) + `1047` Transparent palette index (`0` -> `alpha == 0.0`!),
    // - `1077` `DisplayInfoNew` spot channel color + `1053` `alpha_id`.
    let mut pal = [0_u8; 768];
    // Index 0 = Magenta (will be made transparent by `1047`!), Index 1 = Pure Green `[20, 220, 80]`
    pal[0] = 255; pal[512] = 255;
    pal[1] = 20; pal[256 + 1] = 220; pal[512 + 1] = 80;

    let push_res = |buf: &mut Vec<u8>, id: u16, name: &str, data: &[u8]| {
        buf.extend_from_slice(b"8BIM");
        buf.extend_from_slice(&id.to_be_bytes());
        buf.push(name.len() as u8);
        buf.extend_from_slice(name.as_bytes());
        if (1 + name.len()) % 2 != 0 {
            buf.push(0);
        }
        buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
        buf.extend_from_slice(data);
        if data.len() % 2 != 0 {
            buf.push(0);
        }
    };

    let mut ires = Vec::new();
    // 1005: 300 PPI (`300 * 65536`)
    let mut r1005 = Vec::new();
    r1005.extend_from_slice(&(300_i32 * 65536).to_be_bytes());
    r1005.extend_from_slice(&[0, 1, 0, 1]);
    r1005.extend_from_slice(&(300_i32 * 65536).to_be_bytes());
    r1005.extend_from_slice(&[0, 1, 0, 1]);
    push_res(&mut ires, 1005, "", &r1005);

    // 1008: Caption Pascal string
    push_res(&mut ires, 1008, "", b"\x0bKalque GIMP");

    // 1022: Quick mask on channel 2 (`base=1`, `extra[1]` -> channel index 2), `empty = false`
    push_res(&mut ires, 1022, "", &[0, 2, 0]);

    // 1024 + 1069: Layer state = 0, Selection ID = 42
    push_res(&mut ires, 1024, "", &0_u16.to_be_bytes());
    let mut r1069 = Vec::new();
    r1069.extend_from_slice(&1_u16.to_be_bytes());
    r1069.extend_from_slice(&42_u32.to_be_bytes());
    push_res(&mut ires, 1069, "", &r1069);

    // 1025 Working Path + 2000 Saved Path `"HeroMask"` + 2999 Clipping Path `"HeroMask"`
    let ell = bezier_ellipse_subpath(0.5, 0.5, 0.3, 0.3, VectorPathOp::Combine);
    let raw_path = encode_raw_path_records(&[ell]);
    push_res(&mut ires, 1025, "", &raw_path);
    push_res(&mut ires, 2000, "HeroMask", &raw_path);
    let mut r2999 = Vec::new();
    r2999.push(8);
    r2999.extend_from_slice(b"HeroMask");
    r2999.push(0); // pad to even
    r2999.extend_from_slice(&2_i16.to_be_bytes()); // flatness int = 2
    r2999.extend_from_slice(&32768_u16.to_be_bytes()); // ~0.5
    r2999.extend_from_slice(&0_u16.to_be_bytes());
    push_res(&mut ires, 2999, "", &r2999);

    // 1032 Guides: 64.5 px vertical (`64.5 * 32 = 2064`), 32.0 px horizontal (`32 * 32 = 1024`)
    let mut r1032 = Vec::new();
    r1032.extend_from_slice(&1_u32.to_be_bytes());
    r1032.extend_from_slice(&576_u32.to_be_bytes());
    r1032.extend_from_slice(&576_u32.to_be_bytes());
    r1032.extend_from_slice(&2_u32.to_be_bytes());
    r1032.extend_from_slice(&2064_i32.to_be_bytes());
    r1032.push(0); // vertical
    r1032.extend_from_slice(&1024_i32.to_be_bytes());
    r1032.push(1); // horizontal
    push_res(&mut ires, 1032, "", &r1032);

    // 1033 BGR Thumbnail: encode a pure Blue `(0, 0, 255)` JPEG -> `1033` BGR swap must decode as pure Red!
    let bgr_src = TileSurface::new_filled(16, 16, Srgb8([0, 0, 255, 255]).to_premul_linear());
    let jpg_bytes = encode_jpeg_bytes(&bgr_src, 98).expect("encode thumb jpg");
    let mut r1033 = Vec::new();
    r1033.extend_from_slice(&1_i32.to_be_bytes()); // format = 1 (kJpegRGB)
    r1033.extend_from_slice(&16_i32.to_be_bytes());
    r1033.extend_from_slice(&16_i32.to_be_bytes());
    r1033.extend_from_slice(&48_i32.to_be_bytes());
    r1033.extend_from_slice(&(16_i32 * 48).to_be_bytes());
    r1033.extend_from_slice(&(jpg_bytes.len() as i32).to_be_bytes());
    r1033.extend_from_slice(&24_i16.to_be_bytes());
    r1033.extend_from_slice(&1_i16.to_be_bytes());
    r1033.extend_from_slice(&jpg_bytes);
    push_res(&mut ires, 1033, "", &r1033);

    // 1039 ICC, 1046/1047 Indexed count & transparent index, 1058 Exif, 1060 XMP, 1065 Layer Comps
    push_res(&mut ires, 1039, "", b"FAKE_ICC_PROFILE");
    push_res(&mut ires, 1046, "", &4_i16.to_be_bytes());
    push_res(&mut ires, 1047, "", &0_i16.to_be_bytes()); // index 0 is transparent!
    push_res(&mut ires, 1058, "", b"Exif\x00\x00II*");
    push_res(&mut ires, 1060, "", b"<x:xmpmeta>kalque</x:xmpmeta>");

    let mut comp_item = ActionDescriptor::new("Comp");
    comp_item.push("Nm  ", DescValue::Text("Dark Hero Variant".to_string()));
    comp_item.push("compID", DescValue::Long(7));
    comp_item.push("capturedInfo", DescValue::Long(3));
    let mut comp_root = ActionDescriptor::new("null");
    comp_root.push("list", DescValue::VlLs(vec![DescValue::Objc(comp_item)]));
    let mut r1065 = Vec::new();
    r1065.extend_from_slice(&16_u32.to_be_bytes());
    r1065.extend_from_slice(&encode_action_descriptor(&comp_root));
    push_res(&mut ires, 1065, "", &r1065);

    // 1045 Unicode Alpha Names (`Spot Cyan`, `Mask Tmp`) + 1053 Alpha IDs + 1077 DisplayInfoNew
    let mut r1045 = Vec::new();
    for nm in ["Spot Cyan", "Mask Tmp"] {
        let u: Vec<u16> = nm.encode_utf16().collect();
        r1045.extend_from_slice(&(u.len() as u32).to_be_bytes());
        for ch in u {
            r1045.extend_from_slice(&ch.to_be_bytes());
        }
    }
    push_res(&mut ires, 1045, "", &r1045);
    let mut r1053 = Vec::new();
    r1053.extend_from_slice(&2_u32.to_be_bytes());
    r1053.extend_from_slice(&101_u32.to_be_bytes());
    r1053.extend_from_slice(&102_u32.to_be_bytes());
    push_res(&mut ires, 1053, "", &r1053);

    let mut r1077 = Vec::new();
    r1077.extend_from_slice(&1_u32.to_be_bytes()); // version = 1
    // Ch 0: RGB Cyan `(0, 65535, 65535)`, opacity 85%, kind = 2 (spot!)
    r1077.extend_from_slice(&0_i16.to_be_bytes());
    r1077.extend_from_slice(&0_u16.to_be_bytes());
    r1077.extend_from_slice(&65535_u16.to_be_bytes());
    r1077.extend_from_slice(&65535_u16.to_be_bytes());
    r1077.extend_from_slice(&0_u16.to_be_bytes());
    r1077.extend_from_slice(&85_i16.to_be_bytes());
    r1077.push(2);
    // Ch 1: Quick mask red `(65535, 0, 0)`, opacity 50%, kind = 1
    r1077.extend_from_slice(&0_i16.to_be_bytes());
    r1077.extend_from_slice(&65535_u16.to_be_bytes());
    r1077.extend_from_slice(&0_u16.to_be_bytes());
    r1077.extend_from_slice(&0_u16.to_be_bytes());
    r1077.extend_from_slice(&0_u16.to_be_bytes());
    r1077.extend_from_slice(&50_i16.to_be_bytes());
    r1077.push(1);
    push_res(&mut ires, 1077, "", &r1077);

    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS\x00\x01\x00\x00\x00\x00\x00\x00");
    psd.extend_from_slice(&3_u16.to_be_bytes()); // 1 Indexed base + 2 extra channels!
    psd.extend_from_slice(&4_u32.to_be_bytes()); // rows = 4
    psd.extend_from_slice(&4_u32.to_be_bytes()); // cols = 4
    psd.extend_from_slice(&8_u16.to_be_bytes()); // bps = 8
    psd.extend_from_slice(&2_u16.to_be_bytes()); // Indexed color mode = 2
    psd.extend_from_slice(&768_u32.to_be_bytes());
    psd.extend_from_slice(&pal);
    psd.extend_from_slice(&(ires.len() as u32).to_be_bytes());
    psd.extend_from_slice(&ires);
    psd.extend_from_slice(&0_u32.to_be_bytes()); // flat (0 layers)

    // Section 5: Raw (`0`), 4x4 pixels * 3 planes
    psd.extend_from_slice(&0_u16.to_be_bytes());
    // Plane 0 (Indexed): left half = index 0 (transparent via `1047`!), right half = index 1 (Green!)
    for _y in 0..4 {
        psd.extend_from_slice(&[0, 0, 1, 1]);
    }
    // Plane 1 (Spot Cyan, `kind = 2` -> `0` = 100% spot ink!)
    psd.extend_from_slice(&[0_u8; 16]);
    // Plane 2 (Quick Mask, `1022` `channel_id == 2`)
    psd.extend_from_slice(&[200_u8; 16]);

    let doc = decode_psd_bytes(&psd, Path::new("indexed_resources.psd")).expect("decode indexed_resources.psd");
    assert!((doc.resolution.h_res_ppi - 300.0).abs() < 0.01);
    assert_eq!(doc.caption.as_deref(), Some("Kalque GIMP"));
    assert_eq!(doc.indexed_color_count, Some(4));
    assert_eq!(doc.indexed_transparent_index, Some(0));
    assert_eq!(doc.selected_layer_ids, vec![42]);
    assert_eq!(doc.guides.len(), 2);
    assert!((doc.guides[0].position_px - 64.5).abs() < 0.01 && doc.guides[0].vertical);
    assert!((doc.guides[1].position_px - 32.0).abs() < 0.01 && !doc.guides[1].vertical);
    assert_eq!(doc.paths.len(), 2);
    assert!(doc.paths.iter().any(|p| p.is_working_path));
    assert!(doc.paths.iter().any(|p| p.name == "HeroMask" && p.is_clipping_path));
    assert_eq!(doc.clipping_path.as_ref().unwrap().path_name, "HeroMask");
    assert_eq!(doc.layer_comps.len(), 1);
    assert_eq!(doc.layer_comps[0].name, "Dark Hero Variant");
    assert_eq!(doc.icc_profile.as_deref(), Some(b"FAKE_ICC_PROFILE".as_slice()));
    assert!(doc.exif_data.is_some());
    assert_eq!(doc.xmp_metadata.as_deref(), Some("<x:xmpmeta>kalque</x:xmpmeta>"));

    // Verify `1033` BGR thumbnail swapped Blue -> Red!
    let thumb = doc.thumbnail.as_ref().expect("missing 1033 thumbnail");
    let tpx = thumb.get(8, 8).to_perceptual_srgba();
    assert!(tpx[0] > 0.90 && tpx[2] < 0.10, "1033 BGR thumbnail must swap B->R to Red, got {tpx:?}");

    // Verify `1047` transparent index `0` vs opaque green index `1`!
    let merged = doc.composite_surface();
    assert!(merged.get(0, 0).0[3] < 0.01, "Palette index 0 must be transparent via 1047!");
    let gpx = merged.get(3, 2).to_perceptual_srgba();
    assert!(gpx[1] > 0.80 && gpx[3] > 0.99, "Palette index 1 must be opaque green, got {gpx:?}");

    // Verify `1077` Spot Cyan (`kind = 2` inverted ink + Cyan tint) & `1022` Quick Mask!
    assert_eq!(doc.extra_channels.len(), 2);
    assert_eq!(doc.extra_channels[0].name, "Spot Cyan");
    assert_eq!(doc.extra_channels[0].channel_id, Some(101));
    assert_eq!(doc.extra_channels[0].display_opacity, 85);
    let spx = doc.extra_channels[0].surface.get(2, 2).to_perceptual_srgba();
    assert!(spx[0] < 0.05 && spx[1] > 0.95 && spx[2] > 0.95 && spx[3] > 0.99);
    assert!(doc.extra_channels[1].is_quick_mask);
    assert_eq!(doc.extra_channels[1].name, "Quick Mask");
}


#[test]
fn psd_mib8_ibm_pc_little_endian_mixr_and_merged_white_unblend_work() {
    // Construct a PSD whose Global Layer Block uses `"MIB8"` + `"ryaL"` (`ibm_pc_format = true` Little-Endian!),
    // containing:
    // - Layer 0: Red square with `"MIB8"` + `"inul"` (`luni`), `"diyl"` (`lyid = 777`), `"rlcl"` (`lclr = 5`)
    // - Layer 1: `"MIB8"` + `"rxim"` (`mixr` Monochrome Channel Mixer `[50%, 30%, 20%, +10%]` in LE i16s!)
    // - Section 5: Semi-transparent (`alpha = 128`) pure Blue `(0, 0, 200)` blended over white (`R=127, G=127, B=227`)
    //   with `Mtrn` (`nrmM` in `MIB8`) -> verifies white-backdrop unblending `(c + a - 1.0) / a`!
    let mut l0_extra = Vec::new();
    l0_extra.extend_from_slice(&0_u32.to_le_bytes());
    l0_extra.extend_from_slice(&0_u32.to_le_bytes());
    l0_extra.extend_from_slice(b"\x03Box");
    // `MIB8` + `inul` (`luni` reversed!)
    l0_extra.extend_from_slice(b"MIB8inul");
    l0_extra.extend_from_slice(&12_u32.to_le_bytes());
    l0_extra.extend_from_slice(&4_u32.to_le_bytes());
    for u in "LE图层".encode_utf16() {
        l0_extra.extend_from_slice(&u.to_le_bytes());
    }
    // `MIB8` + `diyl` (`lyid` reversed!) = 777
    l0_extra.extend_from_slice(b"MIB8diyl");
    l0_extra.extend_from_slice(&4_u32.to_le_bytes());
    l0_extra.extend_from_slice(&777_u32.to_le_bytes());
    // `MIB8` + `rlcl` (`lclr` reversed!) = 5
    l0_extra.extend_from_slice(b"MIB8rlcl");
    l0_extra.extend_from_slice(&8_u32.to_le_bytes());
    l0_extra.extend_from_slice(&5_u16.to_le_bytes());
    l0_extra.extend_from_slice(&[0_u8; 6]);

    let mut l1_extra = Vec::new();
    l1_extra.extend_from_slice(&0_u32.to_le_bytes());
    l1_extra.extend_from_slice(&0_u32.to_le_bytes());
    l1_extra.extend_from_slice(b"\x03Mix");
    // `MIB8` + `rxim` (`mixr` reversed!): version=1, mono=1, row0=[100%, 0%, 0%, 0, 0] in LE!
    let mut mixr_le = Vec::with_capacity(44);
    mixr_le.extend_from_slice(&1_i16.to_le_bytes());
    mixr_le.extend_from_slice(&1_u16.to_le_bytes()); // monochrome = true!
    mixr_le.extend_from_slice(&50_i16.to_le_bytes()); // R = 50%
    mixr_le.extend_from_slice(&0_i16.to_le_bytes());
    mixr_le.extend_from_slice(&0_i16.to_le_bytes());
    mixr_le.extend_from_slice(&0_i16.to_le_bytes());
    mixr_le.extend_from_slice(&10_i16.to_le_bytes()); // +10% constant offset!
    mixr_le.resize(44, 0);
    l1_extra.extend_from_slice(b"MIB8rxim");
    l1_extra.extend_from_slice(&44_u32.to_le_bytes());
    l1_extra.extend_from_slice(&mixr_le);

    let mut layr_le = Vec::new();
    layr_le.extend_from_slice(&(-2_i16).to_le_bytes()); // 2 layers, negative -> has_merged_transparency!
    // Record 0: 8x8 Red `[200, 20, 20, 255]`
    layr_le.extend_from_slice(&0_i32.to_le_bytes());
    layr_le.extend_from_slice(&0_i32.to_le_bytes());
    layr_le.extend_from_slice(&8_i32.to_le_bytes());
    layr_le.extend_from_slice(&8_i32.to_le_bytes());
    layr_le.extend_from_slice(&4_u16.to_le_bytes());
    for cid in [0_i16, 1, 2, -1] {
        layr_le.extend_from_slice(&cid.to_le_bytes());
        layr_le.extend_from_slice(&66_u32.to_le_bytes()); // 2-byte comp + 64 raw bytes
    }
    layr_le.extend_from_slice(b"MIB8mron\xff\x00\x00\x00"); // `mron` -> `norm` in LE!
    layr_le.extend_from_slice(&(l0_extra.len() as u32).to_le_bytes());
    layr_le.extend_from_slice(&l0_extra);

    // Record 1: 0x0 `mixr` Adjustment layer
    for _ in 0..4 {
        layr_le.extend_from_slice(&0_i32.to_le_bytes());
    }
    layr_le.extend_from_slice(&4_u16.to_le_bytes());
    for cid in [0_i16, 1, 2, -1] {
        layr_le.extend_from_slice(&cid.to_le_bytes());
        layr_le.extend_from_slice(&2_u32.to_le_bytes());
    }
    layr_le.extend_from_slice(b"MIB8mron\xff\x00\x00\x00");
    layr_le.extend_from_slice(&(l1_extra.len() as u32).to_le_bytes());
    layr_le.extend_from_slice(&l1_extra);

    // Channel payloads for Layer 0 (comp = 0 LE, 64 bytes each)
    for val in [200_u8, 20, 20, 255] {
        layr_le.extend_from_slice(&0_u16.to_le_bytes());
        layr_le.extend_from_slice(&[val; 64]);
    }
    // Channel payloads for Layer 1 (comp = 0 LE, empty)
    for _ in 0..4 {
        layr_le.extend_from_slice(&0_u16.to_le_bytes());
    }
    while layr_le.len() % 4 != 0 {
        layr_le.push(0);
    }

    let mut lmi = Vec::new();
    lmi.extend_from_slice(&0_u32.to_be_bytes()); // inline Layer Info = 0 -> forces reading `MIB8ryaL`!
    lmi.extend_from_slice(&0_u32.to_be_bytes()); // global mask = 0
    lmi.extend_from_slice(b"MIB8ryaL"); // `ryaL` -> `Layr` in LE!
    lmi.extend_from_slice(&(layr_le.len() as u32).to_le_bytes());
    lmi.extend_from_slice(&layr_le);

    let mut psd = Vec::new();
    psd.extend_from_slice(b"8BPS\x00\x01\x00\x00\x00\x00\x00\x00");
    psd.extend_from_slice(&4_u16.to_be_bytes());
    psd.extend_from_slice(&8_u32.to_be_bytes());
    psd.extend_from_slice(&8_u32.to_be_bytes());
    psd.extend_from_slice(&8_u16.to_be_bytes());
    psd.extend_from_slice(&3_u16.to_be_bytes());
    psd.extend_from_slice(&0_u32.to_be_bytes());
    psd.extend_from_slice(&0_u32.to_be_bytes());
    psd.extend_from_slice(&(lmi.len() as u32).to_be_bytes());
    psd.extend_from_slice(&lmi);

    // Section 5 Merged Image: straight Blue `(0, 0, 200)` at `alpha = 128` blended over white -> `[127, 127, 227, 128]`
    psd.extend_from_slice(&0_u16.to_be_bytes());
    psd.extend_from_slice(&[127_u8; 64]);
    psd.extend_from_slice(&[127_u8; 64]);
    psd.extend_from_slice(&[227_u8; 64]);
    psd.extend_from_slice(&[128_u8; 64]);

    let doc = decode_psd_bytes(&psd, Path::new("mib8_le.psd")).expect("decode mib8_le.psd");
    assert!(doc.ibm_pc_format);
    assert!(doc.has_merged_transparency);
    assert_eq!(doc.layers.len(), 2);
    assert_eq!(doc.layers[0].name, "LE图层");
    assert_eq!(doc.layers[0].psd_meta.as_ref().unwrap().layer_id, Some(777));
    assert_eq!(doc.layers[0].psd_meta.as_ref().unwrap().color_tag, 5);

    // Layer stack composite: `r = 200/255 = 0.784` -> Monochrome `mixr` `0.5 * 0.784 + 0.10 = 0.492` neutral gray!
    let flat = doc.composite_surface();
    let gpx = flat.get(4, 4).to_perceptual_srgba();
    assert!((gpx[0] - 0.492).abs() < 0.03 && (gpx[0] - gpx[1]).abs() < 0.01 && (gpx[1] - gpx[2]).abs() < 0.01);

    // Section 5 Merged surface: white-backdrop unblending must recover pure Blue (`r ~ 0, g ~ 0, b ~ 0.78, a ~ 0.502`)!
    let msurf = doc.merged_surface.as_ref().unwrap();
    let mpx = msurf.get(4, 4).to_perceptual_srgba();
    assert!(mpx[0] < 0.02 && mpx[1] < 0.02 && (mpx[2] - 0.78).abs() < 0.04 && (mpx[3] - 0.502).abs() < 0.02, "Got {mpx:?}");
}

