//! `strata-wasm`: Zero-bindgen portable C-ABI / WebAssembly interface for Node.js (`npx`), Deno, Bun & browsers.

use serde_json::json;
use std::path::Path;
use strata_core::{encode_png_bytes, encode_psd_bytes, CanvasScene};
use strata_lang::{eval_script, SPEC_PIPE};

pub struct WasmSession {
    pub scene: CanvasScene,
}

impl Default for WasmSession {
    fn default() -> Self {
        Self::new()
    }
}

impl WasmSession {
    pub fn new() -> Self {
        Self {
            scene: CanvasScene::new(),
        }
    }

    pub fn eval_to_json(&mut self, code: &str, strict: bool) -> String {
        match eval_script(&mut self.scene, code, Path::new("."), strict) {
            Ok(report) => json!({
                "ok": true,
                "summary": report.format_compact(0.0),
                "report": report,
            })
            .to_string(),
            Err(e) => json!({ "ok": false, "error": e }).to_string(),
        }
    }

    pub fn render_png(&self) -> Result<Vec<u8>, String> {
        encode_png_bytes(&self.scene.flatten())
    }

    pub fn export_psd(&self) -> Vec<u8> {
        encode_psd_bytes(&self.scene)
    }

    pub fn spec() -> &'static str {
        SPEC_PIPE
    }
}
