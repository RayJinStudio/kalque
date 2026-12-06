//! In-memory Virtual Asset Store (`vfs`) enabling 100% Native = `wasm32-unknown-unknown` file parity.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

thread_local! {
    static VIRTUAL_ASSETS: RefCell<BTreeMap<String, Vec<u8>>> = const { RefCell::new(BTreeMap::new()) };
    static VIRTUAL_DEFAULT_FONT: RefCell<Option<(Vec<u8>, u32)>> = const { RefCell::new(None) };
}

/// Register or overwrite an in-memory file buffer (used by WASM hosts / `npx` bridge / unit tests).
pub fn vfs_put_asset(key: &str, bytes: Vec<u8>) {
    VIRTUAL_ASSETS.with(|cell| {
        let mut map = cell.borrow_mut();
        if let Some(fname) = Path::new(key).file_name().and_then(|s| s.to_str()) {
            map.insert(fname.to_string(), bytes.clone());
        }
        map.insert(key.to_string(), bytes);
    });
}

pub fn vfs_clear_assets() {
    VIRTUAL_ASSETS.with(|cell| cell.borrow_mut().clear());
}

/// Register an in-memory default `.ttf`/`.ttc` font buffer (used by WASM hosts so CJK/Latin renders identically).
pub fn vfs_set_default_font(bytes: Vec<u8>, collection_index: u32) {
    VIRTUAL_DEFAULT_FONT.with(|cell| {
        *cell.borrow_mut() = Some((bytes, collection_index));
    });
}

pub fn vfs_get_default_font() -> Option<(Vec<u8>, u32)> {
    VIRTUAL_DEFAULT_FONT.with(|cell| cell.borrow().clone())
}

/// Read asset bytes from virtual memory table first, falling back to OS filesystem on native targets.
pub fn read_asset_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let raw_str = path.to_string_lossy();
    let from_vfs = VIRTUAL_ASSETS.with(|cell| {
        let map = cell.borrow();
        if let Some(b) = map.get(raw_str.as_ref()) {
            return Some(b.clone());
        }
        if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
            if let Some(b) = map.get(fname) {
                return Some(b.clone());
            }
        }
        None
    });
    if let Some(bytes) = from_vfs {
        return Ok(bytes);
    }
    std::fs::read(path).map_err(|e| format!("Failed to read '{}': {e}", path.display()))
}
