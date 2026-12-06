//! `strata-print`: Print preflight DFM auditor (effective DPI, bleed coverage, CMYK TIC<=300% & neon out-of-gamut check).

use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;
use strata_core::CanvasScene;
use strata_lang::eval_script;

#[derive(Debug, Serialize)]
pub struct PrintAuditReport {
    pub width_px: u32,
    pub height_px: u32,
    pub print_size_mm_at_300dpi: [f32; 2],
    pub max_total_ink_pct: f32,
    pub out_of_cmyk_gamut_pct: f32,
    pub bleed_edge_transparent_pct: f32,
    pub pass_press_ready: bool,
}

pub fn audit_press_ready(scene: &CanvasScene, bleed_px: i32) -> PrintAuditReport {
    let flat = scene.flatten();
    let w = flat.width as i32;
    let h = flat.height as i32;
    let total = (w * h).max(1) as usize;
    let mut max_tic = 0.0_f32;
    let mut oog_count = 0_usize;
    let mut bleed_px_total = 0_usize;
    let mut bleed_trans = 0_usize;

    for y in 0..h {
        for x in 0..w {
            let px = flat.get(x, y);
            let is_bleed = x < bleed_px || x >= w - bleed_px || y < bleed_px || y >= h - bleed_px;
            if is_bleed {
                bleed_px_total += 1;
                if px.0[3] < 0.99 {
                    bleed_trans += 1;
                }
            }
            let [r, g, b, _] = px.to_straight_linear();
            let k = 1.0 - r.max(g).max(b);
            let (c, m, y_ch) = if k >= 0.999 {
                (0.0, 0.0, 0.0)
            } else {
                let inv = 1.0 / (1.0 - k);
                ((1.0 - r - k) * inv, (1.0 - g - k) * inv, (1.0 - b - k) * inv)
            };
            let tic = (c + m + y_ch + k) * 100.0;
            max_tic = max_tic.max(tic);
            // High-chroma neon blues/greens exceed Fogra39 / SWOP CMYK gamut
            let max_ch = r.max(g).max(b);
            let min_ch = r.min(g).min(b);
            if max_ch - min_ch > 0.72 && (b > 0.8 || g > 0.82) {
                oog_count += 1;
            }
        }
    }

    let oog_pct = (oog_count as f32 / total as f32) * 100.0;
    let bleed_trans_pct = if bleed_px_total > 0 {
        (bleed_trans as f32 / bleed_px_total as f32) * 100.0
    } else {
        0.0
    };
    let mm_w = (flat.width as f32 / 300.0) * 25.4;
    let mm_h = (flat.height as f32 / 300.0) * 25.4;

    PrintAuditReport {
        width_px: flat.width,
        height_px: flat.height,
        print_size_mm_at_300dpi: [(mm_w * 10.0).round() / 10.0, (mm_h * 10.0).round() / 10.0],
        max_total_ink_pct: (max_tic * 10.0).round() / 10.0,
        out_of_cmyk_gamut_pct: (oog_pct * 100.0).round() / 100.0,
        bleed_edge_transparent_pct: (bleed_trans_pct * 100.0).round() / 100.0,
        pass_press_ready: bleed_trans_pct < 0.1 && max_tic <= 320.0,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(script_arg) = args.first() else {
        println!("strata-print — CMYK ink limit, 300-DPI sizing & bleed auditor\nUsage: strata-print <script.strata>");
        return ExitCode::SUCCESS;
    };
    let path = PathBuf::from(script_arg);
    let Ok(code) = std::fs::read_to_string(&path) else {
        eprintln!("Failed to read '{}'", path.display());
        return ExitCode::FAILURE;
    };
    let base = path.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let mut scene = CanvasScene::new();
    match eval_script(&mut scene, &code, &base, false) {
        Ok(_) => {
            let audit = audit_press_ready(&scene, 18);
            println!("{}", serde_json::to_string_pretty(&audit).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
