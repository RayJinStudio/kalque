//! `kalque-mcp`: Zero-tokio synchronous stdio JSON-RPC 2.0 MCP server.

use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Instant;
use kalque_core::{audit_scene, write_export_path, ExportBlob};
use kalque_lang::{eval_session, spec_topic, EvalSession, SPEC_PIPE};

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn tools_schema() -> Value {
    json!([
        {
            "name": "eval",
            "description": format!("Run Kalque-Pipe (strict=true auto-rolls back; 6 lints; out[] exports .png/.jpg/.webp/.psd/.psb/.svg + inline image).\n{SPEC_PIPE}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string" },
                    "strict": { "type": "boolean" },
                    "annotate": { "type": "boolean", "description": "Overlay safe-zone, bboxes & brush spines." },
                    "quality": { "type": "integer", "description": "JPEG quality 1..100 (default 90)." },
                    "out": { "type": "array", "items": { "type": "string" }, "description": "Export paths (.png/.jpg returns inline, .psd, .psb, .svg)." }
                },
                "required": ["code"]
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": false
            }
        },
        {
            "name": "inspect",
            "description": "Read-only operator catalog (`topic='all'`), progressive topic spec, single-operator signature (`op`), or scene/layer lint report.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": {
                        "type": "string",
                        "enum": ["all", "ops", "fonts", "blend", "color", "adj", "vmask", "select", "warp", "text", "mask", "group", "paint", "psd", "io", "fx"],
                        "description": "Pass 'all' for full 105-operator catalog, 'fonts' for available system fonts, or a domain topic."
                    },
                    "filter": { "type": "string", "description": "Optional substring or |-separated filter when topic='fonts' (e.g. 'cjk', 'serif', 'kai|song')." },
                    "op": { "type": "string", "description": "Exact signature lookup for any single operator (e.g. 'fx_stroke', 'adj_curves')." },
                    "layer": { "type": "string" },
                    "lint": { "type": "boolean" }
                }
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        },
        {
            "name": "tx",
            "description": "O(1) CoW snapshot state control.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["checkpoint", "rollback", "undo", "reset"] },
                    "tag": { "type": "string" }
                },
                "required": ["action"]
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": false
            }
        },
        {
            "name": "export",
            "description": "Export scene to .png, .jpg/.jpeg, .webp, layered .psd / 64-bit .psb, .gbr, or .svg.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "quality": { "type": "integer" },
                    "annotate": { "type": "boolean" }
                },
                "required": ["paths"]
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }
    ])
}

fn handle_tool_call(session: &mut EvalSession, name: &str, args: &Value) -> Value {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    match name {
        "eval" => {
            let Some(code) = args.get("code").and_then(Value::as_str) else {
                return mcp_err("Missing required parameter 'code'");
            };
            let strict = args.get("strict").and_then(Value::as_bool).unwrap_or(true);
            let annotate = args.get("annotate").and_then(Value::as_bool).unwrap_or(false);
            let quality = args
                .get("quality")
                .and_then(Value::as_u64)
                .unwrap_or(90)
                .clamp(1, 100) as u8;
            let t0 = Instant::now();
            match eval_session(session, code, &cwd, strict) {
                Ok(report) => {
                    let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
                    let mut text = report.format_compact(elapsed);
                    let mut blobs: Vec<ExportBlob> = Vec::new();
                    if let Some(arr) = args.get("out").and_then(Value::as_array) {
                        for item in arr {
                            if let Some(p_str) = item.as_str() {
                                let p = Path::new(p_str);
                                match write_export_path(&session.scene, p, annotate, quality) {
                                    Ok((sz, opt_blob)) => {
                                        text.push_str(&format!("\nout: {p_str} ({}KB)", sz / 1024));
                                        if let Some(b) = opt_blob {
                                            blobs.push(b);
                                        }
                                    }
                                    Err(e) => return mcp_err(&e),
                                }
                            }
                        }
                    }
                    mcp_ok(&text, &blobs)
                }
                Err(e) => mcp_err(&e),
            }
        }
        "inspect" => {
            if let Some(op) = args.get("op").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return match spec_topic(op) {
                    Ok(doc) => mcp_ok(&doc, &[]),
                    Err(e) => mcp_err(&e),
                };
            }
            if let Some(topic) = args.get("topic").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let flt = args.get("filter").and_then(Value::as_str).filter(|s| !s.is_empty());
                let query = if topic.eq_ignore_ascii_case("fonts") && flt.is_some() {
                    format!("fonts:{}", flt.unwrap_or_default())
                } else {
                    topic.to_string()
                };
                return match spec_topic(&query) {
                    Ok(doc) => mcp_ok(&doc, &[]),
                    Err(e) => mcp_err(&e),
                };
            }
            let report = audit_scene(&session.scene);
            if let Some(lname) = args.get("layer").and_then(Value::as_str) {
                if let Some(la) = report.layers.iter().find(|l| l.name == lname) {
                    let s = serde_json::to_string_pretty(la).unwrap_or_default();
                    return mcp_ok(&s, &[]);
                }
                return mcp_err(&format!("Layer '{lname}' not found"));
            }
            let s = serde_json::to_string_pretty(&report).unwrap_or_default();
            mcp_ok(&s, &[])
        }
        "tx" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let tag = args.get("tag").and_then(Value::as_str).unwrap_or("default");
            match action {
                "checkpoint" => {
                    session.scene.checkpoint(tag);
                    mcp_ok(&format!("OK checkpoint '{tag}' saved"), &[])
                }
                "rollback" => match session.scene.rollback(tag) {
                    Ok(()) => mcp_ok(&format!("OK rolled back to '{tag}'"), &[]),
                    Err(e) => mcp_err(&e),
                },
                "undo" => match session.scene.undo() {
                    Ok(()) => mcp_ok("OK undo applied", &[]),
                    Err(e) => mcp_err(&e),
                },
                "reset" => {
                    session.scene.reset();
                    session.macros.clear();
                    mcp_ok("OK scene & macros reset", &[])
                }
                _ => mcp_err(&format!("Unknown tx action '{action}'")),
            }
        }
        "export" => {
            let annotate = args.get("annotate").and_then(Value::as_bool).unwrap_or(false);
            let quality = args
                .get("quality")
                .and_then(Value::as_u64)
                .unwrap_or(90)
                .clamp(1, 100) as u8;
            let Some(arr) = args.get("paths").and_then(Value::as_array) else {
                return mcp_err("Missing 'paths' array");
            };
            let mut msg = String::new();
            let mut blobs = Vec::new();
            for item in arr {
                if let Some(p_str) = item.as_str() {
                    match write_export_path(&session.scene, Path::new(p_str), annotate, quality) {
                        Ok((sz, opt_blob)) => {
                            msg.push_str(&format!("exported {p_str} ({sz} bytes)\n"));
                            if let Some(b) = opt_blob {
                                blobs.push(b);
                            }
                        }
                        Err(e) => return mcp_err(&e),
                    }
                }
            }
            mcp_ok(msg.trim_end(), &blobs)
        }
        _ => mcp_err(&format!("Unknown tool '{name}'")),
    }
}

fn mcp_ok(text: &str, blobs: &[ExportBlob]) -> Value {
    let mut content = vec![json!({ "type": "text", "text": text })];
    for blob in blobs {
        content.push(json!({
            "type": "image",
            "data": base64_encode(&blob.bytes),
            "mimeType": blob.mime
        }));
    }
    json!({
        "isError": false,
        "content": content
    })
}

fn mcp_err(msg: &str) -> Value {
    json!({
        "isError": true,
        "content": [{ "type": "text", "text": msg }]
    })
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut session = EvalSession::default();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                let _ = writeln!(stdout, "{err_resp}");
                let _ = stdout.flush();
                continue;
            }
        };

        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let id = req.get("id").cloned();

        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }

        let resp_body = match method {
            "initialize" => json!({
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "kalque-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools_schema() }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let tname = params.get("name").and_then(Value::as_str).unwrap_or("");
                let targs = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                handle_tool_call(&mut session, tname, &targs)
            }
            other => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("Method not found: {other}") }
                });
                let _ = writeln!(stdout, "{err_resp}");
                let _ = stdout.flush();
                continue;
            }
        };

        let full_resp = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": resp_body
        });
        let _ = writeln!(stdout, "{full_resp}");
        let _ = stdout.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tools_declare_explicit_boolean_annotations() {
        let schema = tools_schema();
        let Some(tools) = schema.as_array() else {
            panic!("tools_schema() must return a JSON array");
        };
        assert_eq!(tools.len(), 4);

        let expected = [
            ("eval", (false, true, false, false)),
            ("inspect", (true, false, true, false)),
            ("tx", (false, true, false, false)),
            ("export", (false, true, true, false)),
        ];

        for (name, (ro, destr, idem, open_world)) in expected {
            let Some(tool) = tools
                .iter()
                .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
            else {
                panic!("missing tool '{name}'");
            };
            assert_eq!(
                tool.get("annotations"),
                Some(&json!({
                    "readOnlyHint": ro,
                    "destructiveHint": destr,
                    "idempotentHint": idem,
                    "openWorldHint": open_world
                })),
                "unexpected annotations on tool '{name}'"
            );
        }
    }
}
