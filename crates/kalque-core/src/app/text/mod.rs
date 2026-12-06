//! Mirrors GIMP `app/text/`.

pub mod gimptextlayer;
pub mod gimptextlayout;

pub use gimptextlayer::{render_psd_text_layer, PsdTextLayerInfo, PsdTextStyleRun};
pub use gimptextlayout::{render_badge_pill, render_text_block, TextAlign, TextRenderOutput};
