//! Mirrors GIMP `app/core/`.

pub mod gimpbezierdesc;
pub mod gimpbrush;
pub mod gimpbuffer;
pub mod gimpchannel_select;
pub mod gimpdrawable_fill;
pub mod gimpdrawable_filters;
pub mod gimpdrawable_transform;
pub mod gimpdynamics;
pub mod gimpimage;
pub mod gimpimage_audit;
pub mod gimpimage_convert_indexed;
pub mod gimpimagefile;
pub mod gimplayer;
pub mod gimplineart;
pub mod gimppattern;
pub mod gimpprojection;

pub use gimpbezierdesc::{
    bezier_ellipse_subpath, rasterize_vector_mask_window, vector_mask_pixel_bbox, BezierKnot,
    BezierSubpath, PsdBezierSubpath, PsdVectorMask, VectorPathOp,
};
pub use gimpbrush::{decode_gbr_bytes, encode_gbr_v2_bytes};
pub use gimpbuffer::{Tile64, TileSurface, TILE_PIXELS, TILE_SIZE};
pub use gimpdynamics::{DabDynamics, DynamicsSource, FadeRepeat, PaintDynamicsSpec};
pub use gimpimage::{CanvasScene, SceneState};
pub use gimpimage_audit::{audit_scene, render_annotated_preview, LayerAudit, SceneLintReport};
pub use gimpimage_convert_indexed::{builtin_indexed_palette, quantize_indexed, IndexedDitherMode};
pub use gimplayer::{union_children_bbox, Layer, LayerKind};
pub use gimplineart::{lineart_bucket_fill, LineArtDetectMode};
pub use gimppattern::{
    deterministic_pattern_uuid, lookup_psd_pattern, render_pattern_fill_surface, sample_pattern_at,
    PatternBitmap, PatternOverlayStyle, PsdPattern, PsdPatternFillSpec,
};
pub use gimpprojection::composite_layer_list;
