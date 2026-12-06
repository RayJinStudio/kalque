/**
 * Kalque WebAssembly JS/Node SDK (`lib/index.mjs`) — zero npm dependencies.
 */
import { existsSync, readFileSync } from "node:fs";
import { dirname, isAbsolute, resolve } from "node:path";

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

const SYSTEM_FONT_CANDIDATES = [
  ["/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2],
  ["/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0],
  ["/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", 0],
  ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0],
  ["/System/Library/Fonts/PingFang.ttc", 0],
  ["C:/Windows/Fonts/msyh.ttc", 0],
];

let cachedModulePromise = null;

export async function loadKalque(wasmUrlOrBytes) {
  if (!wasmUrlOrBytes && cachedModulePromise) {
    return cachedModulePromise;
  }
  const loader = async () => {
    const bytes =
      wasmUrlOrBytes instanceof Uint8Array
        ? wasmUrlOrBytes
        : readFileSync(wasmUrlOrBytes ?? new URL("../wasm/kalque.wasm", import.meta.url));
    const { instance } = await WebAssembly.instantiate(bytes, {});
    const ex = instance.exports;

    const writeBytes = (u8) => {
      const len = u8.byteLength;
      const ptr = ex.kalque_alloc(Math.max(1, len));
      if (len > 0) {
        new Uint8Array(ex.memory.buffer, ptr, len).set(u8);
      }
      return [ptr, len];
    };

    const writeStr = (s) => writeBytes(encoder.encode(s ?? ""));

    const readResultBytes = () => {
      const ptr = ex.kalque_result_ptr();
      const len = ex.kalque_result_len();
      const isErr = ex.kalque_result_is_err() !== 0;
      const copy = new Uint8Array(ex.memory.buffer.slice(ptr, ptr + len));
      if (isErr) {
        throw new Error(decoder.decode(copy));
      }
      return copy;
    };

    const readResultStr = () => decoder.decode(readResultBytes());

    // Auto-inject host system font once if available so WASM typography matches native outlines
    for (const [fontPath, idx] of SYSTEM_FONT_CANDIDATES) {
      if (existsSync(fontPath)) {
        try {
          const fbytes = readFileSync(fontPath);
          const [fptr, flen] = writeBytes(fbytes);
          ex.kalque_font_put(fptr, flen, idx);
          ex.kalque_free(fptr, Math.max(1, flen));
          break;
        } catch {
          // Ignore unreadable system font
        }
      }
    }

    const putAsset = (name, dataBytes) => {
      const u8 = dataBytes instanceof Uint8Array ? dataBytes : new Uint8Array(dataBytes);
      const [nPtr, nLen] = writeStr(name);
      const [dPtr, dLen] = writeBytes(u8);
      try {
        ex.kalque_asset_put(nPtr, nLen, dPtr, dLen);
        readResultBytes();
      } finally {
        ex.kalque_free(nPtr, Math.max(1, nLen));
        ex.kalque_free(dPtr, Math.max(1, dLen));
      }
    };

    const spec = (topic = null, gbnf = false) => {
      if (gbnf) {
        ex.kalque_spec(1, 0, 0);
        return readResultStr();
      }
      if (topic) {
        const [tPtr, tLen] = writeStr(topic);
        try {
          ex.kalque_spec(2, tPtr, tLen);
          return readResultStr();
        } finally {
          ex.kalque_free(tPtr, Math.max(1, tLen));
        }
      }
      ex.kalque_spec(0, 0, 0);
      return readResultStr();
    };

    class KalqueSession {
      constructor() {
        this.id = ex.kalque_session_new();
      }

      /** Automatically pre-load `open("...")` & `brush_tex("...")` local files referenced in `code`. */
      stageReferencedFiles(code, baseDir = process.cwd()) {
        const re = /\b(?:open|brush_tex|import_psd|define_pattern|pattern_fill|fx_pattern_overlay)\s*\(\s*["']([^"']+)["']/g;
        let m;
        while ((m = re.exec(code)) !== null) {
          const rawPath = m[1];
          const full = isAbsolute(rawPath) ? rawPath : resolve(baseDir, rawPath);
          if (existsSync(full)) {
            putAsset(rawPath, readFileSync(full));
          }
        }
      }

      eval(code, { strict = true, json = false, baseDir = process.cwd() } = {}) {
        this.stageReferencedFiles(code, baseDir);
        const [cPtr, cLen] = writeStr(code);
        try {
          ex.kalque_eval(this.id, cPtr, cLen, strict ? 1 : 0, json ? 1 : 0);
          return readResultStr();
        } finally {
          ex.kalque_free(cPtr, Math.max(1, cLen));
        }
      }

      inspect(layer = "") {
        const [lPtr, lLen] = writeStr(layer);
        try {
          ex.kalque_inspect(this.id, lPtr, lLen);
          return readResultStr();
        } finally {
          ex.kalque_free(lPtr, Math.max(1, lLen));
        }
      }

      tx(action, tag = "default") {
        const [aPtr, aLen] = writeStr(action);
        const [tPtr, tLen] = writeStr(tag);
        try {
          ex.kalque_tx(this.id, aPtr, aLen, tPtr, tLen);
          return readResultStr();
        } finally {
          ex.kalque_free(aPtr, Math.max(1, aLen));
          ex.kalque_free(tPtr, Math.max(1, tLen));
        }
      }

      exportBytes(ext, { annotate = false, quality = 90 } = {}) {
        const [ePtr, eLen] = writeStr(ext);
        try {
          ex.kalque_export_bytes(this.id, ePtr, eLen, annotate ? 1 : 0, quality);
          return readResultBytes();
        } finally {
          ex.kalque_free(ePtr, Math.max(1, eLen));
        }
      }

      dispose() {
        if (this.id) {
          ex.kalque_session_free(this.id);
          this.id = 0;
        }
      }
    }

    return {
      putAsset,
      spec,
      createSession: () => new KalqueSession(),
      dirname,
    };
  };

  if (!wasmUrlOrBytes) {
    cachedModulePromise = loader();
    return cachedModulePromise;
  }
  return loader();
}
