//! Mirrors GIMP `app/paint/`.

pub mod gimpbrushcore;
pub mod gimpdodgeburn;
pub mod gimpheal;
pub mod gimppaintcore_stroke;
pub mod gimppencil;
pub mod gimpsmudge;

pub use gimpbrushcore::{
    paint_stroke, paint_stroke_with_dynamics, paint_texture_stroke,
    paint_texture_stroke_with_dynamics, TextureBrushSpec,
};
pub use gimpdodgeburn::{paint_convolve_or_erase, paint_dodge_burn};
pub use gimpheal::{paint_clone, paint_heal_line, paint_heal_spot};
pub use gimppaintcore_stroke::{
    brush_mask, extract_alpha_contours, sample_arc, sample_catmull_rom, sample_cubic_bezier,
    BrushSpec, PaintTelemetry, SymmetryMode,
};
pub use gimppencil::paint_pencil;
pub use gimpsmudge::{paint_smudge, paint_smudge_with_dynamics};
