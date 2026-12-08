//! Mirrors GIMP `app/text/`.

pub mod gimpfont;
pub mod gimpfontfactory;
pub mod gimptext_path;
pub mod gimptextlayer;
pub mod gimptextlayout;

pub use gimpfont::{
    is_sfnt_extension, is_valid_sfnt_magic, parse_sfnt_bytes_faces, parse_sfnt_file_faces,
    FontCategory, FontScript, FontSlant, GimpFont,
};
pub use gimpfontfactory::{
    fonts_get_list, format_font_catalog_for_agent, get_available_fonts, is_semantic_font_alias,
    parse_font_bytes_into_descriptors, pick_semantic_font, platform_font_directories,
    resolve_font_query, resolve_font_query_in, scan_system_font_catalog, suggest_similar_families,
    vfs_clear_font_catalog, vfs_set_font_catalog, ResolvedFontChoice,
};
pub use gimptext_path::{render_text_along_path, warp_surface_along_path, TextOnPathOutput};
pub use gimptextlayer::{render_psd_text_layer, PsdTextLayerInfo, PsdTextStyleRun};
pub use gimptextlayout::{
    clear_font_vec_cache, render_badge_pill, render_rich_text_block, render_text_block,
    render_text_block_styled, TextAlign, TextRenderOutput, TextSpanSpec,
};
