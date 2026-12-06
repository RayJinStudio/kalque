/**
 * Strata WebAssembly JS/Node SDK (`lib/index.mjs`) — zero npm dependencies.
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

export async function loadStrata(wasmUrlOrBytes) {
  if (!wasmUrlOrBytes && cachedModulePromise) {
    return cachedModulePromise;
  }
  const loader = async () => {
    const bytes =
      wasmUrlOrBytes instanceof Uint8Array
        ? wasmUrlOrBytes
        : readFileSync(wasmUrlOrBytes ?? new URL("../wasm/strata.wasm", import.meta.url));
    const { instance } = await WebAssembly.instantiate(bytes, {});
    const ex = instance.exports;

    const writeBytes = (u8) => {
      const len = u8.byteLength;
      const ptr = ex.strata_alloc(Math.max(1, len));
      if (len > 0) {
        new Uint8Array(ex.memory.buffer, ptr, len).set(u8);
      }
      return [ptr, len];
    };

    const writeStr = (s) => writeBytes(encoder.encode(s ?? ""));

    const readResultBytes = () => {
      const ptr = ex.strata_result_ptr();
      const len = ex.strata_result_len();
      const isErr = ex.strata_result_is_err() !== 0;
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
          ex.strata_font_put(fptr, flen, idx);
          ex.strata_free(fptr, Math.max(1, flen));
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
        ex.strata_asset_put(nPtr, nLen, dPtr, dLen);
        readResultBytes();
      } finally {
        ex.strata_free(nPtr, Math.max(1, nLen));
        ex.strata_free(dPtr, Math.max(1, dLen));
      }
    };

    const spec = (topic = null, gbnf = false) => {
      if (gbnf) {
        ex.strata_spec(1, 0, 0);
        return readResultStr();
      }
      if (topic) {
        const [tPtr, tLen] = writeStr(topic);
        try {
          ex.strata_spec(2, tPtr, tLen);
          return readResultStr();
        } finally {
          ex.strata_free(tPtr, Math.max(1, tLen));
        }
      }
      ex.strata_spec(0, 0, 0);
      return readResultStr();
    };

    class StrataSession {
      constructor() {
        this.id = ex.strata_session_new();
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
          ex.strata_eval(this.id, cPtr, cLen, strict ? 1 : 0, json ? 1 : 0);
          return readResultStr();
        } finally {
          ex.strata_free(cPtr, Math.max(1, cLen));
        }
      }

      inspect(layer = "") {
        const [lPtr, lLen] = writeStr(layer);
        try {
          ex.strata_inspect(this.id, lPtr, lLen);
          return readResultStr();
        } finally {
          ex.strata_free(lPtr, Math.max(1, lLen));
        }
      }

      tx(action, tag = "default") {
        const [aPtr, aLen] = writeStr(action);
        const [tPtr, tLen] = writeStr(tag);
        try {
          ex.strata_tx(this.id, aPtr, aLen, tPtr, tLen);
          return readResultStr();
        } finally {
          ex.strata_free(aPtr, Math.max(1, aLen));
          ex.strata_free(tPtr, Math.max(1, tLen));
        }
      }

      exportBytes(ext, { annotate = false, quality = 90 } = {}) {
        const [ePtr, eLen] = writeStr(ext);
        try {
          ex.strata_export_bytes(this.id, ePtr, eLen, annotate ? 1 : 0, quality);
          return readResultBytes();
        } finally {
          ex.strata_free(ePtr, Math.max(1, eLen));
        }
      }

      dispose() {
        if (this.id) {
          ex.strata_session_free(this.id);
          this.id = 0;
        }
      }
    }

    return {
      putAsset,
      spec,
      createSession: () => new StrataSession(),
      dirname,
    };
  };

  if (!wasmUrlOrBytes) {
    cachedModulePromise = loader();
    return cachedModulePromise;
  }
  return loader();
}
