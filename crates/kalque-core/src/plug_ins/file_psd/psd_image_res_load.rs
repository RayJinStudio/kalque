//! 1:1 port of GIMP `plug-ins/file-psd/psd-image-res-load.c`:
//! Section 3 Image Resource Block reader (`1005` ResolutionInfo, `1006`/`1045`/`1053` Alpha Names/IDs,
//! `1007`/`1077` DisplayInfo, `1022` Quick Mask, `1024`/`1069` Layer State, `1025`/`2000..2999` Saved & Clipping Paths,
//! `1028`/`1034`/`1058`/`1060` IPTC/EXIF/XMP, `1032` Guides, `1033`/`1036` Thumbnails, `1037`/`1049` Global Light,
//! `1039`/`1043` ICC Profile, `1046`/`1047` Indexed Transparency, and `1065` Layer Comps).

use super::psd::{
    PsdAlphaDisplayInfo, PsdClippingPathInfo, PsdDocumentPath, PsdGuide, PsdLayerComp,
    PsdResolutionInfo,
};
use super::psd_layer_res_load::parse_raw_path_records_endian;
use super::psd_thumb_load::parse_res_thumbnail;
use super::psd_util::{decode_action_descriptor_endian, DescValue, PsdCursor};
use crate::app::core::gimpbuffer::TileSurface;
use crate::app::operations::layer_modes::{cielab_to_linear_rgb, PremulRgba, Srgb8};

pub(crate) struct PsdImageResources {
    pub(crate) resolution: PsdResolutionInfo,
    pub(crate) alpha_names: Vec<String>,
    pub(crate) alpha_ids: Vec<u32>,
    pub(crate) alpha_display: Vec<PsdAlphaDisplayInfo>,
    pub(crate) global_light_angle: i32,
    pub(crate) global_light_altitude: i32,
    pub(crate) effects_visible: bool,
    pub(crate) indexed_color_count: Option<u16>,
    pub(crate) indexed_transparent_index: Option<u16>,
    pub(crate) quick_mask_channel_id: Option<u16>,
    pub(crate) quick_mask_empty: bool,
    pub(crate) active_layer_index: Option<u16>,
    pub(crate) selected_layer_ids: Vec<u32>,
    pub(crate) guides: Vec<PsdGuide>,
    pub(crate) paths: Vec<PsdDocumentPath>,
    pub(crate) clipping_path: Option<PsdClippingPathInfo>,
    pub(crate) layer_comps: Vec<PsdLayerComp>,
    pub(crate) thumbnail: Option<TileSurface>,
    pub(crate) icc_profile: Option<Vec<u8>>,
    pub(crate) icc_untagged: bool,
    pub(crate) caption: Option<String>,
    pub(crate) iptc_data: Option<Vec<u8>>,
    pub(crate) exif_data: Option<Vec<u8>>,
    pub(crate) xmp_metadata: Option<String>,
}

pub(crate) fn parse_image_resources(res_bytes: &[u8]) -> PsdImageResources {
    let mut cur = PsdCursor::new(res_bytes);
    let mut resolution = PsdResolutionInfo::default();
    let mut pascal_names = Vec::new();
    let mut uni_names = Vec::new();
    let mut alpha_ids = Vec::new();
    let mut display_1007 = Vec::new();
    let mut display_1077 = Vec::new();
    // GIMP `psd-load.c` initializes `global_light_angle = 30` when `1037` is absent (`load_resource_1037`)
    let mut global_light_angle = 30_i32;
    let mut global_light_altitude = 30_i32;
    let mut effects_visible = true;
    let mut indexed_color_count = None;
    let mut indexed_transparent_index = None;
    let mut quick_mask_channel_id = None;
    let mut quick_mask_empty = true;
    let mut active_layer_index = None;
    let mut selected_layer_ids = Vec::new();
    let mut guides = Vec::new();
    let mut paths = Vec::new();
    let mut clipping_path = None;
    let mut layer_comps = Vec::new();
    let mut thumb_1033 = None;
    let mut thumb_1036 = None;
    let mut icc_profile = None;
    let mut icc_untagged = false;
    let mut caption = None;
    let mut iptc_data = None;
    let mut exif_data = None;
    let mut xmp_metadata = None;

    while cur.remaining() >= 10 {
        let Ok(sig) = cur.read_fourcc() else { break };
        if &sig != b"8BIM" && &sig != b"MeSa" && &sig != b"PHUT" && &sig != b"AgHg" {
            break;
        }
        let Ok(res_id) = cur.read_u16() else { break };
        let Ok(name_len) = cur.read_u8() else { break };
        let Ok(name_bytes) = cur.read_slice(name_len as usize) else {
            break;
        };
        let res_name = String::from_utf8_lossy(name_bytes).into_owned();
        if (1 + name_len as usize) % 2 != 0 && cur.skip(1).is_err() {
            break;
        }
        let Ok(data_len_u32) = cur.read_u32() else { break };
        let data_len = data_len_u32 as usize;
        let data_start = cur.pos;
        if data_start + data_len > res_bytes.len() {
            break;
        }
        let slice = &res_bytes[data_start..data_start + data_len];

        if &sig == b"8BIM" {
            match res_id {
                1005 => {
                    if let Some(r) = parse_res_1005(slice) {
                        resolution = r;
                    }
                }
                1006 => {
                    let mut sub = PsdCursor::new(slice);
                    while sub.remaining() >= 1 {
                        let Ok(slen) = sub.read_u8() else { break };
                        let Ok(sbytes) = sub.read_slice(slen as usize) else {
                            break;
                        };
                        pascal_names.push(String::from_utf8_lossy(sbytes).into_owned());
                    }
                }
                1007 => {
                    display_1007 = parse_res_display_info(slice, false);
                }
                1008 if !slice.is_empty() => {
                    let slen = (slice[0] as usize).min(slice.len() - 1);
                    caption = Some(String::from_utf8_lossy(&slice[1..1 + slen]).into_owned());
                }
                1022 if data_len >= 3 => {
                    quick_mask_channel_id = Some(u16::from_be_bytes([slice[0], slice[1]]));
                    quick_mask_empty = slice[2] != 0;
                }
                1024 if data_len >= 2 => {
                    active_layer_index = Some(u16::from_be_bytes([slice[0], slice[1]]));
                }
                1025 | 2000..=2998 => {
                    if let Some(p) = parse_res_document_path(res_id, &res_name, slice) {
                        paths.push(p);
                    }
                }
                1028 if !slice.is_empty() => {
                    iptc_data = Some(slice.to_vec());
                }
                1032 => {
                    guides = parse_res_1032_guides(slice);
                }
                1033 => {
                    thumb_1033 = parse_res_thumbnail(slice, true);
                }
                1036 => {
                    thumb_1036 = parse_res_thumbnail(slice, false);
                }
                1037 if data_len >= 4 => {
                    global_light_angle = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
                }
                1039 if !slice.is_empty() => {
                    icc_profile = Some(slice.to_vec());
                }
                1041 if data_len >= 1 => {
                    icc_untagged = slice[0] != 0;
                }
                1042 if data_len >= 1 => {
                    effects_visible = slice[0] != 0;
                }
                1045 => {
                    let mut sub = PsdCursor::new(slice);
                    while sub.remaining() >= 4 {
                        let Ok(u16_count) = sub.read_u32() else { break };
                        let cnt = u16_count as usize;
                        if sub.remaining() < cnt * 2 {
                            break;
                        }
                        let mut units = Vec::with_capacity(cnt);
                        for _ in 0..cnt {
                            if let Ok(u) = sub.read_u16() {
                                if u != 0 {
                                    units.push(u);
                                }
                            }
                        }
                        uni_names.push(String::from_utf16_lossy(&units));
                    }
                }
                1046 if data_len >= 2 => {
                    let cnt = i16::from_be_bytes([slice[0], slice[1]]);
                    if (1..=256).contains(&cnt) {
                        indexed_color_count = Some(cnt as u16);
                    }
                }
                1047 if data_len >= 2 => {
                    let tidx = i16::from_be_bytes([slice[0], slice[1]]);
                    if (0..=255).contains(&tidx) {
                        indexed_transparent_index = Some(tidx as u16);
                    }
                }
                1049 if data_len >= 4 => {
                    global_light_altitude = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
                }
                1053 if data_len >= 4 => {
                    let cnt = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]) as usize;
                    alpha_ids.clear();
                    for i in 0..cnt {
                        let off = 4 + i * 4;
                        if off + 4 <= slice.len() {
                            alpha_ids.push(u32::from_be_bytes([
                                slice[off],
                                slice[off + 1],
                                slice[off + 2],
                                slice[off + 3],
                            ]));
                        }
                    }
                }
                1058 | 1059 if !slice.is_empty() => {
                    exif_data = Some(slice.to_vec());
                }
                1060 if !slice.is_empty() => {
                    xmp_metadata = Some(String::from_utf8_lossy(slice).into_owned());
                }
                1065 => {
                    layer_comps = parse_res_1065_layer_comps(slice);
                }
                1069 if data_len >= 2 => {
                    let cnt = u16::from_be_bytes([slice[0], slice[1]]) as usize;
                    selected_layer_ids.clear();
                    for i in 0..cnt {
                        let off = 2 + i * 4;
                        if off + 4 <= slice.len() {
                            selected_layer_ids.push(u32::from_be_bytes([
                                slice[off],
                                slice[off + 1],
                                slice[off + 2],
                                slice[off + 3],
                            ]));
                        }
                    }
                }
                1077 => {
                    display_1077 = parse_res_display_info(slice, true);
                }
                2999 => {
                    clipping_path = parse_res_2999_clipping_path(slice);
                }
                _ => {}
            }
        }

        let padded_data = (data_len + 1) & !1;
        if cur
            .seek((data_start + padded_data).min(res_bytes.len()))
            .is_err()
        {
            break;
        }
    }

    PsdImageResources {
        resolution,
        alpha_names: if !uni_names.is_empty() {
            uni_names
        } else {
            pascal_names
        },
        alpha_ids,
        alpha_display: if !display_1077.is_empty() {
            display_1077
        } else {
            display_1007
        },
        global_light_angle,
        global_light_altitude,
        effects_visible,
        indexed_color_count,
        indexed_transparent_index,
        quick_mask_channel_id,
        quick_mask_empty,
        active_layer_index,
        selected_layer_ids,
        guides,
        paths,
        clipping_path,
        layer_comps,
        thumbnail: thumb_1036.or(thumb_1033),
        icc_profile,
        icc_untagged,
        caption,
        iptc_data,
        exif_data,
        xmp_metadata,
    }
}


/// Parse Image Resource `1005` (`ResolutionInfo`, 16 bytes, `load_resource_1005`).
pub fn parse_res_1005(slice: &[u8]) -> Option<PsdResolutionInfo> {
    if slice.len() < 16 {
        return None;
    }
    let h_fixed = i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let h_res_unit = u16::from_be_bytes([slice[4], slice[5]]);
    let width_unit = u16::from_be_bytes([slice[6], slice[7]]);
    let v_fixed = i32::from_be_bytes([slice[8], slice[9], slice[10], slice[11]]);
    let v_res_unit = u16::from_be_bytes([slice[12], slice[13]]);
    let height_unit = u16::from_be_bytes([slice[14], slice[15]]);

    let h_ppi = (h_fixed as f32 / 65536.0).max(1.0);
    let v_ppi = (v_fixed as f32 / 65536.0).max(1.0);
    Some(PsdResolutionInfo {
        h_res_ppi: h_ppi,
        h_res_unit,
        width_unit,
        v_res_ppi: v_ppi,
        v_res_unit,
        height_unit,
    })
}

/// Parse Image Resource `1007` (`DisplayInfo`, `N * 14` bytes) or `1077` (`DisplayInfoNew`, `4 + N * 13` bytes),
/// matching GIMP `load_resource_1007` & `load_resource_1077` (`psd-image-res-load.c` lines 675–803 & 1665–1790).
pub fn parse_res_display_info(slice: &[u8], is_1077: bool) -> Vec<PsdAlphaDisplayInfo> {
    let mut out = Vec::new();
    let (mut pos, stride) = if is_1077 {
        if slice.len() < 4 {
            return out;
        }
        (4_usize, 13_usize)
    } else {
        (0_usize, 14_usize)
    };

    while pos + stride <= slice.len() {
        let cspace = i16::from_be_bytes([slice[pos], slice[pos + 1]]);
        let c0 = u16::from_be_bytes([slice[pos + 2], slice[pos + 3]]);
        let c1 = u16::from_be_bytes([slice[pos + 4], slice[pos + 5]]);
        let c2 = u16::from_be_bytes([slice[pos + 6], slice[pos + 7]]);
        let c3 = u16::from_be_bytes([slice[pos + 8], slice[pos + 9]]);
        let opacity = i16::from_be_bytes([slice[pos + 10], slice[pos + 11]]).clamp(0, 100) as u8;
        let kind = slice[pos + 12];
        pos += stride;

        let color = convert_psd_display_color(cspace, [c0, c1, c2, c3]);
        out.push(PsdAlphaDisplayInfo {
            color,
            opacity,
            kind,
            color_space: cspace,
        });
    }
    out
}

fn convert_psd_display_color(cspace: i16, c: [u16; 4]) -> PremulRgba {
    match cspace {
        0 => {
            // RGB (`0..65535`)
            PremulRgba::from_perceptual_srgba(
                f32::from(c[0]) / 65535.0,
                f32::from(c[1]) / 65535.0,
                f32::from(c[2]) / 65535.0,
                1.0,
            )
        }
        1 => {
            // HSB (`0..65535` -> H `0..360`, S `0..1`, V `0..1`)
            let h = (f32::from(c[0]) / 65535.0) * 6.0;
            let s = f32::from(c[1]) / 65535.0;
            let v = f32::from(c[2]) / 65535.0;
            let i = h.floor() as i32;
            let f = h - h.floor();
            let p = v * (1.0 - s);
            let q = v * (1.0 - s * f);
            let t = v * (1.0 - s * (1.0 - f));
            let (r, g, b) = match i.rem_euclid(6) {
                0 => (v, t, p),
                1 => (q, v, p),
                2 => (p, v, t),
                3 => (p, q, v),
                4 => (t, p, v),
                _ => (v, p, q),
            };
            PremulRgba::from_perceptual_srgba(r, g, b, 1.0)
        }
        2 => {
            // CMYK (`0` = 100% ink, `65535` = 0% ink in PSD DisplayInfo!)
            let cw = f32::from(c[0]) / 65535.0;
            let mw = f32::from(c[1]) / 65535.0;
            let yw = f32::from(c[2]) / 65535.0;
            let kw = f32::from(c[3]) / 65535.0;
            PremulRgba::from_perceptual_srgba(cw * kw, mw * kw, yw * kw, 1.0)
        }
        7 => {
            // Lab (`L`: `0..10000` -> `0..100`, `a`/`b`: `-12800..12700` -> `-128..127`)
            let l_star = (c[0] as i16 as f32 / 100.0).clamp(0.0, 100.0);
            let a_star = (c[1] as i16 as f32 / 100.0).clamp(-128.0, 127.0);
            let b_star = (c[2] as i16 as f32 / 100.0).clamp(-128.0, 127.0);
            let [rl, gl, bl] = cielab_to_linear_rgb([l_star, a_star, b_star]);
            PremulRgba::from_straight_linear(rl.clamp(0.0, 1.0), gl.clamp(0.0, 1.0), bl.clamp(0.0, 1.0), 1.0)
        }
        8 => {
            // Grayscale (`0..10000`, `0` = white, `10000` = 100% black ink in PSD!)
            let g = (1.0 - (f32::from(c[0]) / 10000.0)).clamp(0.0, 1.0);
            PremulRgba::from_perceptual_srgba(g, g, g, 1.0)
        }
        _ => Srgb8([255, 0, 0, 255]).to_premul_linear(),
    }
}

/// Parse Image Resource `1032` (`Grid & Guides`, `load_resource_1032` in `psd-image-res-load.c` lines 948–1010).
pub fn parse_res_1032_guides(slice: &[u8]) -> Vec<PsdGuide> {
    if slice.len() < 16 {
        return Vec::new();
    }
    let _version = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let count = u32::from_be_bytes([slice[12], slice[13], slice[14], slice[15]]) as usize;
    let mut guides = Vec::with_capacity(count.min(4096));
    let mut pos = 16_usize;
    for _ in 0..count {
        if pos + 5 > slice.len() {
            break;
        }
        let loc_fixed = i32::from_be_bytes([slice[pos], slice[pos + 1], slice[pos + 2], slice[pos + 3]]);
        let dir = slice[pos + 4];
        pos += 5;
        let position_px = (loc_fixed as f32) / 32.0;
        if position_px.is_finite() && position_px.abs() <= 300_000.0 {
            guides.push(PsdGuide {
                position_px,
                vertical: dir == 0, // `PSD_VERTICAL == 0`
            });
        }
    }
    guides
}


/// Parse Image Resource `1025` (`Working Path`) or `2000..=2998` (`Saved Paths`, `load_resource_2000`).
/// Unlike layer `vmsk`, document path resources have NO 8-byte header — they start directly with 26-byte path records!
pub fn parse_res_document_path(res_id: u16, res_name: &str, slice: &[u8]) -> Option<PsdDocumentPath> {
    if slice.len() < 26 {
        return None;
    }
    let (subpaths, _) = parse_raw_path_records_endian(slice, false).ok()?;
    let is_working_path = res_id == 1025;
    let name = if is_working_path {
        "Working Path".to_string()
    } else if !res_name.is_empty() {
        res_name.to_string()
    } else {
        format!("Path {}", res_id.saturating_sub(1999))
    };
    Some(PsdDocumentPath {
        resource_id: res_id,
        name,
        is_working_path,
        is_clipping_path: false,
        subpaths,
    })
}

/// Parse Image Resource `2999` (`Clipping Path Name`, `load_resource_2999` lines 1891–1949).
pub fn parse_res_2999_clipping_path(slice: &[u8]) -> Option<PsdClippingPathInfo> {
    if slice.is_empty() {
        return None;
    }
    let nlen = slice[0] as usize;
    if 1 + nlen > slice.len() {
        return None;
    }
    let path_name = String::from_utf8_lossy(&slice[1..1 + nlen]).into_owned();
    let mut pos = 1 + nlen;
    if pos % 2 != 0 && pos < slice.len() {
        pos += 1;
    }
    let mut flatness = 0.2_f32;
    if pos + 4 <= slice.len() {
        let flat_int = i16::from_be_bytes([slice[pos], slice[pos + 1]]);
        let flat_frac = u16::from_be_bytes([slice[pos + 2], slice[pos + 3]]);
        flatness = (f32::from(flat_int) + (f32::from(flat_frac) - 0.5) / 65536.0).clamp(0.2, 100.0);
    }
    Some(PsdClippingPathInfo {
        path_name,
        flatness,
    })
}

/// Parse Image Resource `1065` (`Layer Comps`, `load_resource_1065`).
pub fn parse_res_1065_layer_comps(slice: &[u8]) -> Vec<PsdLayerComp> {
    if slice.len() < 8 {
        return Vec::new();
    }
    let _desc_ver = u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    let Ok((desc, _)) = decode_action_descriptor_endian(&slice[4..], false) else {
        return Vec::new();
    };
    let mut comps = Vec::new();
    if let Some(list) = desc.get_list("list") {
        for item in list {
            if let DescValue::Objc(c) = item {
                let name = match c.get("Nm  ") {
                    Some(DescValue::Text(s)) => s.clone(),
                    _ => String::new(),
                };
                let comp_id = c.get_f64("compID", 0.0) as i32;
                let captured_info = c.get_f64("capturedInfo", 0.0) as i32;
                let comment = match c.get("comment") {
                    Some(DescValue::Text(s)) => s.clone(),
                    _ => String::new(),
                };
                comps.push(PsdLayerComp {
                    name,
                    comp_id,
                    captured_info,
                    comment,
                });
            }
        }
    }
    comps
}
