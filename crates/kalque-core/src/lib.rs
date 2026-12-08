//! `kalque-core`: Pure-Rust 1:1 GIMP-Structured Compositor & PSD/PSB Engine.
//!
//! Organized 1:1 following GNOME GIMP's C source tree so developers familiar with GIMP can navigate immediately:
//! - [`app::core`] (`gimpbuffer`, `gimpimage`, `gimplayer`, `gimpprojection`, `gimpbezierdesc`, `gimpbrush`, `gimppattern`,
//!   `gimpchannel_select`, `gimpdrawable_fill`, `gimpdrawable_transform`, `gimpdrawable_filters`, `gimpimagefile`, `gimpimage_audit`)
//! - [`app::operations`] (`layer_modes` [`gimp_color_space`, `gimp_layer_modes`, `gimpoperationlayermode_blend`],
//!   `gimpoperationlevels`, `gimpoperationcurves`, `gimpoperationhuesaturation`, `gimpoperationcolorbalance`,
//!   `gimpoperationpointfilter`, `gimpoperationdistance`)
//! - [`app::paint`] (`gimppaintcore_stroke`, `gimpbrushcore`, `gimpsmudge`, `gimpheal`, `gimpdodgeburn`)
//! - [`app::text`] (`gimpfont`, `gimpfontfactory`, `gimptextlayout`, `gimptextlayer`)
//! - [`plug_ins::file_psd`] (`psd`, `psd_util`, `psd_image_res_load`, `psd_thumb_load`, `psd_layer_res_load`,
//!   `psd_layer_res_patt`, `psd_layer_res_text`, `psd_layer_res_smart`, `psd_layer_res_lrfx`, `psd_lfx2_load`,
//!   `psd_lfx2_save`, `psd_layer_styles_render`, `psd_load`, `psd_channel_load`, `psd_export`)
//! - [`plug_ins::common`] (`file_png_jpg_webp_svg`)

pub mod app;
pub mod plug_ins;

// Backwards-compatible flat module facades for downstream crates (`kalque-lang`, `kalque-cli`, `kalque-mcp`, `kalque-wasm`):
pub mod color {
    pub use crate::app::operations::layer_modes::*;
}
pub mod tile {
    pub use crate::app::core::gimpbuffer::*;
}
pub mod scene {
    pub use crate::app::core::gimpimage::*;
    pub use crate::app::core::gimplayer::*;
    pub use crate::app::core::gimpprojection::*;
}
pub mod paint {
    pub use crate::app::paint::*;
}
pub mod filters {
    pub use crate::app::core::gimpdrawable_filters::*;
    pub use crate::app::core::gimpdrawable_transform::{
        crop_surface, fit_surface, flip_surface, resize_bilinear, rotate_surface,
    };
    pub use crate::app::core::gimpimage_convert_indexed::{
        builtin_indexed_palette, quantize_indexed, IndexedDitherMode,
    };
    pub use crate::app::operations::{
        apply_color_balance, apply_curves, apply_displace, apply_hsl, apply_levels,
        apply_levels_full, apply_median_blur, apply_offset, apply_posterize,
        apply_procedural_noise, apply_threshold, render_procedural_noise_surface, DisplaceMode,
        MedianNeighborhood, OffsetEdgeMode, ProceduralNoiseKind, ThresholdChannel,
    };
}
pub mod select {
    pub use crate::app::core::gimpchannel_select::*;
    pub use crate::app::core::gimplineart::{lineart_bucket_fill, LineArtDetectMode};
}
pub mod warp {
    pub use crate::app::core::gimpdrawable_transform::{
        paint_warp, perspective_warp, resize_lanczos3,
    };
}
pub mod shapes {
    pub use crate::app::core::gimpbrush::*;
    pub use crate::app::core::gimpdrawable_fill::*;
    pub use crate::app::core::gimpimagefile::{
        decode_jpeg_bytes, decode_png_bytes, decode_svg_bytes, decode_webp_bytes,
        load_image_bytes_sized, load_image_file, load_image_file_sized,
    };
}
pub mod text {
    pub use crate::app::text::gimpfont::*;
    pub use crate::app::text::gimpfontfactory::*;
    pub use crate::app::text::gimptext_path::*;
    pub use crate::app::text::gimptextlayout::*;
}
pub mod lint {
    pub use crate::app::core::gimpimage_audit::*;
}
pub mod vfs {
    pub use crate::app::core::gimpimagefile::{
        read_asset_bytes, vfs_clear_assets, vfs_get_default_font, vfs_put_asset,
        vfs_set_default_font,
    };
    pub use crate::app::text::gimpfontfactory::{vfs_clear_font_catalog, vfs_set_font_catalog};
}
pub mod export {
    pub use crate::plug_ins::common::file_png_jpg_webp_svg::*;
    pub use crate::plug_ins::file_psd::psd_export::*;
    pub use crate::plug_ins::file_psd::psd_util::{packbits_decode_row, packbits_encode_row};
}
pub mod psd {
    pub use crate::plug_ins::file_psd::psd::*;
    pub use crate::plug_ins::file_psd::psd_load::decode_psd_bytes;
    pub use crate::plug_ins::file_psd::psd_util::parse_psd_blend_key;
}
pub mod psd_fx {
    pub use crate::plug_ins::file_psd::psd_layer_res_load::{
        parse_gdfl_fill_block, parse_gdfl_fill_block_endian, parse_soco_fill_block,
        parse_soco_fill_block_endian,
    };
    pub use crate::plug_ins::file_psd::psd_layer_res_lrfx::*;
    pub use crate::plug_ins::file_psd::psd_layer_styles_render::*;
    pub use crate::plug_ins::file_psd::psd_lfx2_load::*;
    pub use crate::plug_ins::file_psd::psd_lfx2_save::*;
    pub use crate::plug_ins::file_psd::psd_util::{
        decode_action_descriptor, decode_action_descriptor_endian, encode_action_descriptor,
        ActionDescriptor, DescRefItem, DescValue,
    };
}
pub mod psd_adj_vec {
    pub use crate::app::core::gimpbezierdesc::*;
    pub use crate::app::operations::*;
    pub use crate::plug_ins::file_psd::psd_layer_res_load::*;
}
pub mod psd_pattern {
    pub use crate::app::core::gimppattern::*;
    pub use crate::plug_ins::file_psd::psd_layer_res_patt::*;
}
pub mod psd_smart_text {
    pub use crate::app::text::gimptextlayer::*;
    pub use crate::plug_ins::file_psd::psd::{
        PsdAlphaDisplayInfo, PsdClippingPathInfo, PsdDocumentPath, PsdGuide, PsdLayerComp,
        PsdLayerMeta, PsdResolutionInfo,
    };
    pub use crate::plug_ins::file_psd::psd_image_res_load::{
        parse_res_1005, parse_res_1032_guides, parse_res_1065_layer_comps,
        parse_res_2999_clipping_path, parse_res_display_info, parse_res_document_path,
    };
    pub use crate::plug_ins::file_psd::psd_layer_res_smart::*;
    pub use crate::plug_ins::file_psd::psd_layer_res_text::*;
    pub use crate::plug_ins::file_psd::psd_thumb_load::parse_res_thumbnail;
    pub use crate::plug_ins::file_psd::psd_util::{encode_tdta, parse_tdta, TdtaNode};
}

// Top-level ergonomic re-exports:
pub use app::core::{
    audit_scene, bezier_ellipse_subpath, builtin_indexed_palette, deterministic_pattern_uuid,
    lineart_bucket_fill, lookup_psd_pattern, quantize_indexed, rasterize_vector_mask_window,
    render_annotated_preview, render_pattern_fill_surface, sample_pattern_at, union_children_bbox,
    vector_mask_pixel_bbox, BezierKnot, BezierSubpath, CanvasScene, DabDynamics, DynamicsSource,
    FadeRepeat, IndexedDitherMode, Layer, LayerKind, LineArtDetectMode, PaintDynamicsSpec,
    PatternBitmap, PatternOverlayStyle, PsdPattern, PsdPatternFillSpec, PsdVectorMask,
    SceneLintReport, TileSurface, VectorPathOp,
};
pub use app::operations::{
    apply_displace, apply_median_blur, apply_offset, apply_posterize, apply_procedural_noise,
    apply_threshold, render_procedural_noise_surface, wcag_contrast_ratio, AdjustmentSpec,
    BlendMode, DisplaceMode, LevelsChannel, MedianNeighborhood, OffsetEdgeMode, PremulRgba,
    ProceduralNoiseKind, PsdBlackWhiteSpec, PsdChannelMixerSpec, PsdColorBalanceSpec,
    PsdCurvesSpec, PsdExposureSpec, PsdHueSatSpec, PsdLevelsSpec, PsdPhotoFilterSpec, Srgb8,
    ThresholdChannel, DEFAULT_HUE_RAMPS,
};
pub use app::paint::{paint_pencil, BrushSpec, PaintTelemetry, SymmetryMode, TextureBrushSpec};
pub use app::text::{
    render_psd_text_layer, render_rich_text_block, render_text_along_path, warp_surface_along_path,
    PsdTextLayerInfo, PsdTextStyleRun, TextOnPathOutput, TextSpanSpec,
};
pub use plug_ins::common::{
    encode_jpeg_bytes, encode_png_bytes, encode_scene_by_ext, encode_svg_blueprint,
    encode_webp_bytes, write_export_path, ExportBlob,
};
pub use plug_ins::file_psd::psd_layer_res_load::{
    encode_adjustment_block, encode_blnc_block, encode_curv_block, encode_expa_block,
    encode_hue2_block, encode_levl_block, encode_mixr_block, encode_raw_path_records,
    encode_vmsk_block, parse_blnc_block, parse_curv_block, parse_hue_block, parse_levl_block,
    parse_mixr_block, parse_vmsk_block, parse_vscg_block, parse_vstk_block,
};
pub use plug_ins::file_psd::psd_layer_res_lrfx::{
     parse_lrfx_block, BevelKind, BevelStyle, ColorOverlayStyle, GlowStyle, GradientOverlayStyle,
    LayerStyles, SatinStyle, ShadowStyle, StrokePosition, StrokeStyle, StyleFill, StyleGradKind,
};
pub use plug_ins::file_psd::psd_layer_res_patt::{
    encode_patt_block, encode_ptfl_fill_block, parse_patt_block, parse_ptfl_fill_block,
};
pub use plug_ins::file_psd::psd_layer_res_smart::{
    encode_lnk2_block, encode_sold_block, materialize_smart_object_layer, parse_llnk_block,
    parse_lpla_block, PsdLinkKind, PsdLinkedAsset, PsdSmartObjectInfo,
};
pub use plug_ins::file_psd::psd_layer_res_text::{encode_tysh_block, parse_tysh_block};
pub use plug_ins::file_psd::psd_lfx2_load::parse_lfx2_block;
pub use plug_ins::file_psd::psd_lfx2_save::encode_lfx2_payload;
pub use plug_ins::file_psd::{
    decode_action_descriptor, decode_psd_bytes, encode_action_descriptor, encode_psb_bytes,
    encode_psd_bytes, encode_psd_version_bytes, encode_tdta, import_psd_into_scene, load_psd_file,
    load_psd_merged_surface, packbits_decode_row, packbits_encode_row, parse_tdta,
    ActionDescriptor, DescRefItem, DescValue, PsdAlphaDisplayInfo, PsdClippingPathInfo,
    PsdColorMode, PsdDocument, PsdDocumentPath, PsdExtraChannel, PsdGuide, PsdLayerComp,
    PsdLayerMeta, PsdResolutionInfo, TdtaNode, PSB_V2_MAX_DIM, PSD_V1_MAX_DIM,
};
