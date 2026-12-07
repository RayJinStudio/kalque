//! `kalque-wasm`: Zero-dependency `wasm32-unknown-unknown` C-ABI for Node.js (`npx`), Deno, Bun & Browsers.

use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use kalque_core::text::{resolve_font_query, GimpFont};
use kalque_core::vfs::{vfs_clear_assets, vfs_put_asset, vfs_set_default_font, vfs_set_font_catalog};
use kalque_core::{audit_scene, encode_scene_by_ext};
use kalque_lang::{eval_session, spec_topic, EvalSession, SPEC_PIPE, SPEC_PIPE_GBNF};

struct WasmHub {
    next_id: u32,
    sessions: BTreeMap<u32, EvalSession>,
    result_buf: Vec<u8>,
    result_is_err: u32,
}

impl WasmHub {
    fn new() -> Self {
        Self {
            next_id: 1,
            sessions: BTreeMap::new(),
            result_buf: Vec::new(),
            result_is_err: 0,
        }
    }

    fn set_ok(&mut self, bytes: Vec<u8>) -> u32 {
        self.result_buf = bytes;
        self.result_is_err = 0;
        self.result_buf.len() as u32
    }

    fn set_err(&mut self, msg: String) -> u32 {
        self.result_buf = msg.into_bytes();
        self.result_is_err = 1;
        self.result_buf.len() as u32
    }
}

thread_local! {
    static HUB: RefCell<WasmHub> = RefCell::new(WasmHub::new());
}

/// # Safety
/// Caller must pass a valid non-null pointer for `len` bytes when `len > 0`.
unsafe fn slice_to_utf8(ptr: *const u8, len: usize) -> Result<String, String> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err("null pointer".to_string());
    }
    // SAFETY: Validated non-null pointer and caller upholds linear memory slice bounds.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|e| format!("invalid utf-8: {e}"))
}

/// # Safety
/// Caller must pass a valid non-null pointer for `len` bytes when `len > 0`.
unsafe fn slice_to_vec(ptr: *const u8, len: usize) -> Vec<u8> {
    if len == 0 || ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: Validated non-null pointer and caller upholds linear memory slice bounds.
    unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
}

/// Allocate `len.max(1)` bytes in WASM linear memory for host-to-guest transfers.
#[no_mangle]
pub extern "C" fn kalque_alloc(len: usize) -> *mut u8 {
    let cap = len.max(1);
    let mut buf = vec![0_u8; cap];
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Free a buffer previously allocated by `kalque_alloc`.
///
/// # Safety
/// `ptr` and `len` must match a prior `kalque_alloc(len)` call.
#[no_mangle]
pub unsafe extern "C" fn kalque_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        let cap = len.max(1);
        // SAFETY: Matches `vec![0_u8; cap]` layout from `kalque_alloc`.
        let _ = unsafe { Vec::from_raw_parts(ptr, cap, cap) };
    }
}

#[no_mangle]
pub extern "C" fn kalque_result_ptr() -> *const u8 {
    HUB.with(|h| h.borrow().result_buf.as_ptr())
}

#[no_mangle]
pub extern "C" fn kalque_result_len() -> u32 {
    HUB.with(|h| h.borrow().result_buf.len() as u32)
}

#[no_mangle]
pub extern "C" fn kalque_result_is_err() -> u32 {
    HUB.with(|h| h.borrow().result_is_err)
}

#[no_mangle]
pub extern "C" fn kalque_session_new() -> u32 {
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        let id = hub.next_id;
        hub.next_id += 1;
        hub.sessions.insert(id, EvalSession::default());
        id
    })
}

#[no_mangle]
pub extern "C" fn kalque_session_free(id: u32) {
    HUB.with(|h| {
        h.borrow_mut().sessions.remove(&id);
    });
}

/// Stage an input file (`.png`, `.jpg`, `.webp`, `.svg`, `.gbr`, `.ttf`) into WASM virtual memory.
///
/// # Safety
/// Pointers must be valid for their respective lengths.
#[no_mangle]
pub unsafe extern "C" fn kalque_asset_put(
    name_ptr: *const u8,
    name_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> u32 {
    // SAFETY: Delegated to validated helper functions on WASM linear memory.
    let key = match unsafe { slice_to_utf8(name_ptr, name_len) } {
        Ok(k) => k,
        Err(e) => return HUB.with(|h| h.borrow_mut().set_err(e)),
    };
    // SAFETY: Validated slice bounds.
    let bytes = unsafe { slice_to_vec(data_ptr, data_len) };
    vfs_put_asset(&key, bytes);
    HUB.with(|h| h.borrow_mut().set_ok(b"OK".to_vec()))
}

#[no_mangle]
pub extern "C" fn kalque_assets_clear() {
    vfs_clear_assets();
}

/// Inject a default `.ttf`/`.ttc` font buffer into WASM so CJK/Latin typography renders outlines.
///
/// # Safety
/// `data_ptr` must be valid for `data_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn kalque_font_put(data_ptr: *const u8, data_len: usize, index: u32) {
    // SAFETY: Validated slice copy from linear memory.
    let bytes = unsafe { slice_to_vec(data_ptr, data_len) };
    if !bytes.is_empty() {
        vfs_set_default_font(bytes, index);
    }
}

/// Inject the host's scanned `Vec<GimpFont>` metadata catalog (JSON) into WASM (`GimpFontFactory`).
///
/// # Safety
/// `json_ptr` must be valid for `json_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn kalque_font_catalog_put(json_ptr: *const u8, json_len: usize) -> u32 {
    // SAFETY: Validated UTF-8 read from WASM linear memory.
    let raw = match unsafe { slice_to_utf8(json_ptr, json_len) } {
        Ok(s) => s,
        Err(e) => return HUB.with(|h| h.borrow_mut().set_err(e)),
    };
    match serde_json::from_str::<Vec<GimpFont>>(&raw) {
        Ok(fonts) => {
            let count = fonts.len();
            vfs_set_font_catalog(fonts);
            HUB.with(|h| h.borrow_mut().set_ok(format!("{count}").into_bytes()))
        }
        Err(e) => HUB.with(|h| h.borrow_mut().set_err(format!("invalid font catalog json: {e}"))),
    }
}

/// Resolve a font query against the WASM `GimpFontFactory` catalog and return JSON `{"file_path","index","matched"}`.
///
/// # Safety
/// `query_ptr` must be valid for `query_len` bytes when `query_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn kalque_font_resolve(
    query_ptr: *const u8,
    query_len: usize,
    weight: u32,
    italic: u32,
    needs_cjk: u32,
) -> u32 {
    // SAFETY: Validated UTF-8 read from WASM linear memory.
    let query = match unsafe { slice_to_utf8(query_ptr, query_len) } {
        Ok(s) => s,
        Err(e) => return HUB.with(|h| h.borrow_mut().set_err(e)),
    };
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        if let Some(choice) = resolve_font_query(
            &query,
            (weight.clamp(100, 950)) as u16,
            italic != 0,
            needs_cjk != 0,
        ) {
            let payload = json!({
                "file_path": choice.font.file_path,
                "index": choice.font.index,
                "family": choice.font.family,
                "matched": choice.matched_requested,
            });
            hub.set_ok(payload.to_string().into_bytes())
        } else {
            hub.set_ok(b"null".to_vec())
        }
    })
}

/// Retrieve `SPEC_PIPE` (`mode=0`), `SPEC_PIPE_GBNF` (`mode=1`), or `spec_topic` (`mode=2`).
///
/// # Safety
/// `topic_ptr` must be valid for `topic_len` bytes when `topic_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn kalque_spec(mode: u32, topic_ptr: *const u8, topic_len: usize) -> u32 {
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        match mode {
            0 => hub.set_ok(SPEC_PIPE.as_bytes().to_vec()),
            1 => hub.set_ok(SPEC_PIPE_GBNF.as_bytes().to_vec()),
            _ => {
                // SAFETY: Validated UTF-8 read from WASM linear memory.
                let topic = match unsafe { slice_to_utf8(topic_ptr, topic_len) } {
                    Ok(s) => s,
                    Err(e) => return hub.set_err(e),
                };
                match spec_topic(&topic) {
                    Ok(doc) => hub.set_ok(doc.as_bytes().to_vec()),
                    Err(e) => hub.set_err(e),
                }
            }
        }
    })
}

/// Evaluate `Kalque-Pipe` code on session `id`, storing compact summary text (or error) in result buffer.
///
/// # Safety
/// `code_ptr` must be valid for `code_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn kalque_eval(id: u32, code_ptr: *const u8, code_len: usize, strict: u32, json_mode: u32) -> u32 {
    // SAFETY: Validated UTF-8 read from WASM linear memory.
    let code = match unsafe { slice_to_utf8(code_ptr, code_len) } {
        Ok(s) => s,
        Err(e) => return HUB.with(|h| h.borrow_mut().set_err(e)),
    };
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        let Some(sess) = hub.sessions.get_mut(&id) else {
            return hub.set_err(format!("Unknown session {id}"));
        };
        match eval_session(sess, &code, Path::new("."), strict != 0) {
            Ok(report) => {
                let text = if json_mode != 0 {
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                } else {
                    report.format_compact(0.0)
                };
                hub.set_ok(text.into_bytes())
            }
            Err(e) => hub.set_err(e),
        }
    })
}

/// Inspect scene or single layer as JSON.
///
/// # Safety
/// `layer_ptr` must be valid for `layer_len` bytes when `layer_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn kalque_inspect(id: u32, layer_ptr: *const u8, layer_len: usize) -> u32 {
    // SAFETY: Validated UTF-8 read from WASM linear memory.
    let lname = match unsafe { slice_to_utf8(layer_ptr, layer_len) } {
        Ok(s) => s,
        Err(e) => return HUB.with(|h| h.borrow_mut().set_err(e)),
    };
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        let Some(sess) = hub.sessions.get(&id) else {
            return hub.set_err(format!("Unknown session {id}"));
        };
        let report = audit_scene(&sess.scene);
        if !lname.is_empty() {
            if let Some(la) = report.layers.iter().find(|l| l.name == lname) {
                return hub.set_ok(serde_json::to_vec_pretty(la).unwrap_or_default());
            }
            return hub.set_err(format!("Layer '{lname}' not found"));
        }
        hub.set_ok(serde_json::to_vec_pretty(&report).unwrap_or_default())
    })
}

/// Execute CoW snapshot `tx` command (`checkpoint`, `rollback`, `undo`, `reset`).
///
/// # Safety
/// Pointers must be valid for their lengths.
#[no_mangle]
pub unsafe extern "C" fn kalque_tx(
    id: u32,
    act_ptr: *const u8,
    act_len: usize,
    tag_ptr: *const u8,
    tag_len: usize,
) -> u32 {
    // SAFETY: Validated UTF-8 reads from WASM linear memory.
    let action = unsafe { slice_to_utf8(act_ptr, act_len) }.unwrap_or_default();
    let tag = unsafe { slice_to_utf8(tag_ptr, tag_len) }.unwrap_or_else(|_| "default".to_string());
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        let Some(sess) = hub.sessions.get_mut(&id) else {
            return hub.set_err(format!("Unknown session {id}"));
        };
        let tag_ref = if tag.is_empty() { "default" } else { &tag };
        match action.as_str() {
            "checkpoint" => {
                sess.scene.checkpoint(tag_ref);
                hub.set_ok(format!("OK checkpoint '{tag_ref}' saved").into_bytes())
            }
            "rollback" => match sess.scene.rollback(tag_ref) {
                Ok(()) => hub.set_ok(format!("OK rolled back to '{tag_ref}'").into_bytes()),
                Err(e) => hub.set_err(e),
            },
            "undo" => match sess.scene.undo() {
                Ok(()) => hub.set_ok(b"OK undo applied".to_vec()),
                Err(e) => hub.set_err(e),
            },
            "reset" => {
                sess.scene.reset();
                sess.macros.clear();
                hub.set_ok(b"OK scene & macros reset".to_vec())
            }
            _ => hub.set_err(format!("Unknown tx action '{action}'")),
        }
    })
}

/// Encode scene to binary format (`png`, `jpg`, `webp`, `psd`, `psb`, `svg`, `gbr`) in memory.
///
/// # Safety
/// `ext_ptr` must be valid for `ext_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn kalque_export_bytes(
    id: u32,
    ext_ptr: *const u8,
    ext_len: usize,
    annotate: u32,
    quality: u32,
) -> u32 {
    // SAFETY: Validated UTF-8 read from WASM linear memory.
    let ext = match unsafe { slice_to_utf8(ext_ptr, ext_len) } {
        Ok(s) => s,
        Err(e) => return HUB.with(|h| h.borrow_mut().set_err(e)),
    };
    HUB.with(|h| {
        let mut hub = h.borrow_mut();
        let Some(sess) = hub.sessions.get(&id) else {
            return hub.set_err(format!("Unknown session {id}"));
        };
        let q = quality.clamp(1, 100) as u8;
        match encode_scene_by_ext(&sess.scene, &ext, annotate != 0, q) {
            Ok((bytes, _)) => hub.set_ok(bytes),
            Err(e) => hub.set_err(e),
        }
    })
}

/// Minimal health probe returning JSON version info.
#[no_mangle]
pub extern "C" fn kalque_version_json() -> u32 {
    HUB.with(|h| {
        h.borrow_mut().set_ok(
            json!({ "name": "kalque-wasm", "version": env!("CARGO_PKG_VERSION") })
                .to_string()
                .into_bytes(),
        )
    })
}
