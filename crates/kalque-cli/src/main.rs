//! `kalque`: Command-line interface for headless evaluation, visual linting, JPEG/PNG/WebP/PSD/PSB/SVG export & spec output.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use kalque_core::{write_export_path, CanvasScene};
use kalque_lang::{eval_script, spec_topic, SPEC_PIPE, SPEC_PIPE_GBNF};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "fonts" => {
            let filter = args.get(1).map(String::as_str);
            println!("{}", kalque_core::text::format_font_catalog_for_agent(filter));
            ExitCode::SUCCESS
        }
        "spec" => {
            if args.len() >= 2 && args[1] == "--gbnf" {
                println!("{SPEC_PIPE_GBNF}");
                return ExitCode::SUCCESS;
            }
            if args.len() >= 3 && args[1] == "--topic" {
                match spec_topic(&args[2]) {
                    Ok(doc) => {
                        println!("{doc}");
                        return ExitCode::SUCCESS;
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            println!("{SPEC_PIPE}");
            ExitCode::SUCCESS
        }
        "eval" | "lint" => {
            let is_lint_only = args[0] == "lint";
            let mut strict = false;
            let mut annotate = false;
            let mut json_out = false;
            let mut quality: u8 = 90;
            let mut outs: Vec<PathBuf> = Vec::new();
            let mut script_path: Option<PathBuf> = None;

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--strict" => strict = true,
                    "--annotate" => annotate = true,
                    "--json" => json_out = true,
                    "--quality" | "-q" => {
                        i += 1;
                        if let Some(q_str) = args.get(i) {
                            quality = q_str.parse::<u8>().unwrap_or(90).clamp(1, 100);
                        }
                    }
                    "--out" | "-o" => {
                        i += 1;
                        if let Some(p) = args.get(i) {
                            outs.push(PathBuf::from(p));
                        }
                    }
                    other if !other.starts_with('-') => {
                        script_path = Some(PathBuf::from(other));
                    }
                    other => {
                        eprintln!("Unknown flag '{other}'");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }

            let (script, base_dir) = match script_path {
                Some(ref p) => match std::fs::read_to_string(p) {
                    Ok(s) => (
                        s,
                        p.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")),
                    ),
                    Err(e) => {
                        eprintln!("Failed reading '{}': {e}", p.display());
                        return ExitCode::FAILURE;
                    }
                },
                None => {
                    let mut buf = String::new();
                    if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
                        eprintln!("Failed reading stdin: {e}");
                        return ExitCode::FAILURE;
                    }
                    (buf, std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
                }
            };

            let t0 = Instant::now();
            let mut scene = CanvasScene::new();
            match eval_script(&mut scene, &script, &base_dir, strict) {
                Ok(report) => {
                    let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
                    if !is_lint_only {
                        for p in &outs {
                            if let Err(e) = write_export_path(&scene, p, annotate, quality) {
                                eprintln!("Export error: {e}");
                                return ExitCode::FAILURE;
                            }
                        }
                    }
                    if json_out {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
                    } else {
                        println!("{}", report.format_compact(elapsed));
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("eval error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("Unknown command '{other}'");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "kalque — Pure-Rust headless 2D compositor & brush/smudge engine for AI agents\n\
         Usage:\n  \
           kalque spec [--topic fonts|blend|color|select|warp|text|mask|group|paint|psd | --gbnf]\n  \
           kalque fonts [filter]\n  \
           kalque eval [--strict] [--annotate] [--quality 90] [--json] [--out out.png|jpg|webp|psd|psb|svg|gbr] [script.kq]\n  \
           kalque lint [--json] [script.kq]"
    );
}
