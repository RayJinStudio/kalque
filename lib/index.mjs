/**
 * Kalque WebAssembly JS/Node SDK (`lib/index.mjs`) — zero npm dependencies.
 * Includes GIMP-parity host SFNT header scanner & on-demand WASM font staging.
 */
import { closeSync, existsSync, openSync, readdirSync, readFileSync, readSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, extname, isAbsolute, join, resolve } from "node:path";

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");
const utf16beDecoder = new TextDecoder("utf-16be");

const SFNT_EXTS = new Set([".ttf", ".ttc", ".otf", ".otc"]);

function platformFontDirs() {
  const dirs = [];
  const add = (p) => {
    if (p && !dirs.includes(p)) dirs.push(p);
  };
  const custom = process.env.KALQUE_FONT_PATH;
  if (custom) {
    const sep = process.platform === "win32" ? ";" : ":";
    for (const part of custom.split(sep)) {
      if (part.trim()) add(part.trim());
    }
  }
  const winDir = process.env.SystemRoot || process.env.WINDIR;
  if (winDir) add(join(winDir, "Fonts"));
  add("C:/Windows/Fonts");
  if (process.env.LOCALAPPDATA) {
    add(join(process.env.LOCALAPPDATA, "Microsoft", "Windows", "Fonts"));
  }
  add("/System/Library/Fonts");
  add("/System/Library/Fonts/Supplemental");
  add("/Library/Fonts");
  const home = homedir();
  if (home) {
    add(join(home, "Library/Fonts"));
    add(join(home, ".local/share/fonts"));
    add(join(home, ".fonts"));
  }
  if (process.env.XDG_DATA_HOME) {
    add(join(process.env.XDG_DATA_HOME, "fonts"));
  }
  add("/usr/share/fonts");
  add("/usr/local/share/fonts");
  return dirs;
}

function readSlice(fd, offset, length) {
  if (length <= 0) return null;
  const buf = Buffer.allocUnsafe(length);
  try {
    const got = readSync(fd, buf, 0, length, offset);
    return got === length ? buf : null;
  } catch {
    return null;
  }
}

function isValidSfntMagic(b) {
  if (!b || b.length < 4) return false;
  const tag = b.toString("ascii", 0, 4);
  return (
    (b[0] === 0x00 && b[1] === 0x01 && b[2] === 0x00 && b[3] === 0x00) ||
    tag === "true" ||
    tag === "typ1" ||
    tag === "OTTO" ||
    tag === "ttcf"
  );
}

function cmapHasCodepoint(fd, cmapOff, cmapLen, cp) {
  if (cmapLen < 12) return null;
  const hdr = readSlice(fd, cmapOff, 4);
  if (!hdr) return null;
  const numTables = Math.min(hdr.readUInt16BE(2), 32);
  if (4 + numTables * 8 > cmapLen) return null;
  const recs = readSlice(fd, cmapOff + 4, numTables * 8);
  if (!recs) return null;

  let bestOff = -1;
  let bestPrio = 0;
  for (let i = 0; i < numTables; i++) {
    const plat = recs.readUInt16BE(i * 8);
    const enc = recs.readUInt16BE(i * 8 + 2);
    const subOff = recs.readUInt32BE(i * 8 + 4);
    let prio = 0;
    if ((plat === 3 && enc === 10) || (plat === 0 && enc === 4)) prio = 4;
    else if ((plat === 0 && enc === 3) || (plat === 3 && enc === 1)) prio = 3;
    else if (plat === 0) prio = 2;
    if (prio > bestPrio && subOff < cmapLen) {
      bestPrio = prio;
      bestOff = cmapOff + subOff;
    }
  }
  if (bestOff < 0) return null;

  const fHdr = readSlice(fd, bestOff, 16);
  if (!fHdr) return null;
  const fmt = fHdr.readUInt16BE(0);
  if (fmt === 12) {
    const nGroups = Math.min(fHdr.readUInt32BE(12), 16384);
    const gbuf = readSlice(fd, bestOff + 16, nGroups * 12);
    if (!gbuf) return null;
    let lo = 0;
    let hi = nGroups;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      const base = mid * 12;
      const startC = gbuf.readUInt32BE(base);
      const endC = gbuf.readUInt32BE(base + 4);
      const startGid = gbuf.readUInt32BE(base + 8);
      if (cp < startC) hi = mid;
      else if (cp > endC) lo = mid + 1;
      else return startGid + (cp - startC) !== 0;
    }
    return false;
  }
  if (fmt === 4 && cp <= 0xffff) {
    const subLen = fHdr.readUInt16BE(2);
    if (subLen < 24 || subLen > 65535) return null;
    const sbuf = readSlice(fd, bestOff, subLen);
    if (!sbuf) return null;
    const segCountX2 = sbuf.readUInt16BE(6);
    const segCount = segCountX2 >>> 1;
    if (segCount === 0 || 16 + segCountX2 * 4 > sbuf.length) return null;
    const endOff = 14;
    const startOff = 16 + segCountX2;
    const deltaOff = 16 + segCountX2 * 2;
    const rangeOff = 16 + segCountX2 * 3;
    let lo = 0;
    let hi = segCount;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (sbuf.readUInt16BE(endOff + mid * 2) < cp) lo = mid + 1;
      else hi = mid;
    }
    if (lo >= segCount) return false;
    const startC = sbuf.readUInt16BE(startOff + lo * 2);
    if (cp < startC || cp === 0xffff) return false;
    const idDelta = sbuf.readInt16BE(deltaOff + lo * 2);
    const idRangeOffset = sbuf.readUInt16BE(rangeOff + lo * 2);
    if (idRangeOffset === 0) return ((cp + idDelta) & 0xffff) !== 0;
    const glyphWordOff = rangeOff + lo * 2 + idRangeOffset + (cp - startC) * 2;
    if (glyphWordOff + 2 > sbuf.length) return false;
    const rawGid = sbuf.readUInt16BE(glyphWordOff);
    return rawGid !== 0 && ((rawGid + idDelta) & 0xffff) !== 0;
  }
  return null;
}

function classifyScript(family, psname, hasHan, hasKana, hasHangul, hasCyrl, hasArab, hasDeva) {
  const up = ` ${family.toUpperCase()} ${psname.toUpperCase()} `;
  if (hasHan) {
    if (up.includes(" SC") || up.includes(" TC") || up.includes(" HK") || up.includes("SC-") || up.includes("TC-") || up.includes("CJKSC") || up.includes("CJKTC")) {
      return "hani";
    }
    if (up.includes(" JP") || up.includes("JP-") || up.includes("CJKJP")) return "japa";
    if (up.includes(" KR") || up.includes("KR-") || up.includes("CJKKR")) return "hang";
  }
  if (hasHangul) return "hang";
  if (hasKana && hasHan) {
    const low = family.toLowerCase();
    const zhHint =
      low.includes("yahei") ||
      low.includes("simsun") ||
      low.includes("simhei") ||
      low.includes("kaiti") ||
      low.includes("fangsong") ||
      low.includes("dengxian") ||
      low.includes("youyuan") ||
      low.includes("lisu") ||
      low.includes("stxihei") ||
      low.includes("stsong") ||
      low.includes("stkai") ||
      low.includes("pingfang") ||
      low.includes("heiti") ||
      low.includes("songti") ||
      low.includes("jhenghei") ||
      low.includes("mingliu") ||
      low.includes("wenquanyi") ||
      low.includes("droid sans fallback");
    return zhHint ? "hani" : "japa";
  }
  if (hasHan) return "hani";
  if (hasKana) return "japa";
  if (hasArab) return "arab";
  if (hasDeva) return "deva";
  if (hasCyrl && family.toLowerCase().includes("cyr")) return "cyrl";
  return "latn";
}

function parseSingleSfntFace(fd, normPath, faceIndex, faceOff, lookupCounter) {
  const dirHdr = readSlice(fd, faceOff, 12);
  if (!dirHdr) return null;
  const numTables = Math.min(dirHdr.readUInt16BE(4), 128);
  if (numTables === 0) return null;
  const recs = readSlice(fd, faceOff + 12, numTables * 16);
  if (!recs) return null;

  let nameRec = null;
  let os2Rec = null;
  let headRec = null;
  let postRec = null;
  let cmapRec = null;
  for (let i = 0; i < numTables; i++) {
    const b = i * 16;
    const tag = recs.toString("ascii", b, b + 4);
    const off = recs.readUInt32BE(b + 8);
    const len = recs.readUInt32BE(b + 12);
    if (tag === "name") nameRec = [off, len];
    else if (tag === "OS/2") os2Rec = [off, len];
    else if (tag === "head") headRec = [off, len];
    else if (tag === "post") postRec = [off, len];
    else if (tag === "cmap") cmapRec = [off, len];
  }
  if (!nameRec || nameRec[1] < 6) return null;
  const nbuf = readSlice(fd, nameRec[0], Math.min(nameRec[1], 65536));
  if (!nbuf) return null;
  const count = Math.min(nbuf.readUInt16BE(2), 512);
  const strStorage = nbuf.readUInt16BE(4);
  if (6 + count * 12 > nbuf.length || strStorage >= nbuf.length) return null;

  let familyEn = "";
  let prefFamilyEn = "";
  let subEn = "";
  let prefSubEn = "";
  let fullEn = "";
  let psname = "";
  let familyLoc = "";
  let prefFamilyLoc = "";
  let fullLoc = "";
  let locIsZhCn = false;

  for (let i = 0; i < count; i++) {
    const r = 6 + i * 12;
    const plat = nbuf.readUInt16BE(r);
    const enc = nbuf.readUInt16BE(r + 2);
    const lang = nbuf.readUInt16BE(r + 4);
    const nid = nbuf.readUInt16BE(r + 6);
    const slen = nbuf.readUInt16BE(r + 8);
    const soff = nbuf.readUInt16BE(r + 10);
    if (nid !== 1 && nid !== 2 && nid !== 4 && nid !== 6 && nid !== 16 && nid !== 17) continue;
    const start = strStorage + soff;
    const end = start + slen;
    if (end > nbuf.length) continue;

    let decoded = "";
    if (plat === 0 || (plat === 3 && (enc === 1 || enc === 10))) {
      decoded = utf16beDecoder.decode(nbuf.subarray(start, end)).replace(/\0/g, "").trim();
    } else if (plat === 1 && enc === 0 && lang === 0) {
      decoded = nbuf.toString("latin1", start, end).replace(/[^\x20-\x7e]/g, "").trim();
    } else {
      continue;
    }
    if (!decoded) continue;

    const isEn = plat === 0 || (plat === 1 && lang === 0) || (plat === 3 && (lang === 0x0409 || (lang & 0xff) === 0x09));
    const isCjkLang = plat === 3 && (lang === 0x0804 || lang === 0x0404 || lang === 0x0c04 || lang === 0x1004 || lang === 0x0411 || lang === 0x0412);
    const isZhCn = plat === 3 && lang === 0x0804;

    if (nid === 6) {
      if (!psname || isEn) psname = decoded;
      continue;
    }
    if (isEn) {
      const ov = plat === 3 && lang === 0x0409;
      if (nid === 1 && (!familyEn || ov)) familyEn = decoded;
      else if (nid === 2 && (!subEn || ov)) subEn = decoded;
      else if (nid === 4 && (!fullEn || ov)) fullEn = decoded;
      else if (nid === 16 && (!prefFamilyEn || ov)) prefFamilyEn = decoded;
      else if (nid === 17 && (!prefSubEn || ov)) prefSubEn = decoded;
    } else if (isCjkLang) {
      const ov = isZhCn && !locIsZhCn;
      if (isZhCn) locIsZhCn = true;
      if (nid === 1 && (!familyLoc || ov)) familyLoc = decoded;
      else if (nid === 4 && (!fullLoc || ov)) fullLoc = decoded;
      else if (nid === 16 && (!prefFamilyLoc || ov)) prefFamilyLoc = decoded;
    }
  }

  const family = prefFamilyEn || familyEn || prefFamilyLoc || familyLoc;
  if (!family || family.startsWith(".")) return null;
  const style = prefSubEn || subEn || "Regular";
  const fullname = fullEn || (style.toLowerCase() === "regular" ? family : `${family} ${style}`);
  const rawLocFam = prefFamilyLoc && prefFamilyLoc !== family ? prefFamilyLoc : familyLoc && familyLoc !== family ? familyLoc : undefined;
  const localized_family = rawLocFam && /[^\x00-\x7f]/.test(rawLocFam) ? rawLocFam : undefined;
  const localized_fullname = fullLoc && fullLoc !== fullname ? fullLoc : undefined;

  let font_version = 0;
  let macStyle = 0;
  if (headRec && headRec[1] >= 46) {
    const hbuf = readSlice(fd, headRec[0], 46);
    if (hbuf) {
      font_version = hbuf.readInt32BE(4);
      macStyle = hbuf.readUInt16BE(44);
    }
  }

  let weight = 400;
  let width = 5;
  let slant = (macStyle & 0x02) !== 0 ? "italic" : "normal";
  const ur = [0, 0, 0, 0];
  let is_monospace = false;
  let is_serif = false;
  let is_script_kai = false;

  if (os2Rec && os2Rec[1] >= 64) {
    const obuf = readSlice(fd, os2Rec[0], Math.min(os2Rec[1], 78));
    if (obuf) {
      const rw = obuf.readUInt16BE(4);
      weight = rw >= 1 && rw <= 9 ? rw * 100 : rw >= 100 && rw <= 950 ? rw : (macStyle & 1) !== 0 ? 700 : 400;
      const rwd = obuf.readUInt16BE(6);
      if (rwd >= 1 && rwd <= 9) width = rwd;
      const famClass = (obuf.readInt16BE(30) >> 8) & 0xff;
      if (famClass >= 1 && famClass <= 7) is_serif = true;
      else if (famClass === 10) is_script_kai = true;
      if (obuf[32] === 2) {
        if (obuf[33] >= 2 && obuf[33] <= 10) is_serif = true;
        if (obuf[35] === 9) is_monospace = true;
      } else if (obuf[32] === 3) {
        is_script_kai = true;
      }
      ur[0] = obuf.readUInt32BE(42);
      ur[1] = obuf.readUInt32BE(46);
      ur[2] = obuf.readUInt32BE(50);
      ur[3] = obuf.readUInt32BE(54);
      const fsSel = obuf.readUInt16BE(62);
      if ((fsSel & (1 << 9)) !== 0) slant = "oblique";
      else if ((fsSel & 1) !== 0) slant = "italic";
    }
  }

  if (postRec && postRec[1] >= 16) {
    const pbuf = readSlice(fd, postRec[0], 16);
    if (pbuf) {
      if (pbuf.readUInt32BE(12) !== 0) is_monospace = true;
      if (slant === "normal" && pbuf.readInt32BE(4) !== 0) slant = "italic";
    }
  }

  const sLow = style.toLowerCase();
  if (weight === 400) {
    if (sLow.includes("black") || sLow.includes("heavy")) weight = 900;
    else if (sLow.includes("extrabold") || sLow.includes("ultrabold")) weight = 800;
    else if (sLow.includes("semibold") || sLow.includes("demibold")) weight = 600;
    else if (sLow.includes("bold")) weight = 700;
    else if (sLow.includes("medium")) weight = 500;
    else if (sLow.includes("extralight") || sLow.includes("ultralight")) weight = 200;
    else if (sLow.includes("light")) weight = 300;
    else if (sLow.includes("thin")) weight = 100;
  }
  if (slant === "normal") {
    if (sLow.includes("oblique")) slant = "oblique";
    else if (sLow.includes("italic")) slant = "italic";
  }

  const combined = `${family.toLowerCase()} ${psname.toLowerCase()} ${localized_family ?? ""}`;
  if (
    (combined.includes("mono") && !combined.includes("monotype")) ||
    combined.includes("console") ||
    combined.includes("consolas") ||
    combined.includes("courier") ||
    combined.includes("等宽")
  ) {
    is_monospace = true;
  }
  if (combined.includes("dengxian") || combined.includes("等线")) {
    is_script_kai = false;
  } else if (combined.includes("kai") || combined.includes("fangsong") || combined.includes("楷") || combined.includes("仿宋") || combined.includes("行书") || combined.includes("隶书")) {
    is_script_kai = true;
  } else if (
    (combined.includes("serif") && !combined.includes("sans")) ||
    combined.includes("song") ||
    combined.includes("ming") ||
    combined.includes("mincho") ||
    combined.includes("batang") ||
    combined.includes("宋") ||
    combined.includes("明体") ||
    combined.includes("明朝")
  ) {
    is_serif = true;
  }

  const hasBit = (bit) => (ur[bit >>> 5] & (1 << (bit & 31))) !== 0;
  const checkCp = (cp, bit) => {
    if (cmapRec) {
      const r = cmapHasCodepoint(fd, cmapRec[0], cmapRec[1], cp);
      if (r !== null) return r;
    }
    return hasBit(bit);
  };
  const hasHan = checkCp(0x6c38, 59);
  const hasKana = checkCp(0x3042, 49);
  const hasHangul = checkCp(0xd55c, 56);
  const primary_script = classifyScript(family, psname, hasHan, hasKana, hasHangul, hasBit(9), hasBit(13), hasBit(15));

  return {
    lookup_name: `gimpfont${lookupCounter.val++}`,
    fullname,
    family,
    ...(localized_family ? { localized_family } : {}),
    ...(localized_fullname ? { localized_fullname } : {}),
    style,
    psname: psname || `${family.replace(/\s+/g, "")}-${style.replace(/\s+/g, "")}`,
    file_path: normPath,
    index: faceIndex,
    weight,
    width,
    slant,
    font_version,
    primary_script,
    covers_cjk: hasHan,
    is_monospace,
    is_serif,
    is_script_kai,
    is_alias: false,
  };
}

let cachedHostCatalog = null;

function scanHostFontCatalog() {
  if (cachedHostCatalog) return cachedHostCatalog;
  const fonts = [];
  const seen = new Set();
  const counter = { val: 0 };

  const walk = (dir, depth) => {
    if (depth > 6) return;
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const ent of entries) {
      if (ent.name.startsWith(".")) continue;
      const full = join(dir, ent.name);
      if (ent.isDirectory()) {
        walk(full, depth + 1);
      } else if (ent.isFile() || ent.isSymbolicLink()) {
        const ext = extname(ent.name).toLowerCase();
        if (!SFNT_EXTS.has(ext)) continue;
        const normPath = full.replace(/\\/g, "/");
        const key = normPath.toLowerCase();
        if (seen.has(key)) continue;
        seen.add(key);

        let fd = -1;
        try {
          fd = openSync(full, "r");
          const magic = readSlice(fd, 0, 4);
          if (!isValidSfntMagic(magic)) continue;
          if (magic.toString("ascii", 0, 4) === "ttcf") {
            const thdr = readSlice(fd, 4, 8);
            if (!thdr) continue;
            const nFonts = Math.min(thdr.readUInt32BE(4), 64);
            const offs = readSlice(fd, 12, nFonts * 4);
            if (!offs) continue;
            for (let i = 0; i < nFonts; i++) {
              const f = parseSingleSfntFace(fd, normPath, i, offs.readUInt32BE(i * 4), counter);
              if (f) fonts.push(f);
            }
          } else {
            const f = parseSingleSfntFace(fd, normPath, 0, 0, counter);
            if (f) fonts.push(f);
          }
        } catch {
          // Ignore unreadable or locked font file
        } finally {
          if (fd >= 0) {
            try {
              closeSync(fd);
            } catch {}
          }
        }
      }
    }
  };

  for (const root of platformFontDirs()) {
    walk(root, 0);
  }
  fonts.sort((a, b) => a.family.localeCompare(b.family) || a.weight - b.weight || a.index - b.index);
  cachedHostCatalog = fonts;
  return fonts;
}

/** Extract `(fontQuery, weight, italic)` tuples from `text(...)` invocations in `Kalque-Pipe` code. */
function extractTextFontRequests(code) {
  const out = [];
  const callRe = /\btext\s*\(([^)]*)\)/g;
  let m;
  while ((m = callRe.exec(code)) !== null) {
    const inner = m[1];
    let font = null;
    const kwFont = /\bfont\s*=\s*["']([^"']+)["']/.exec(inner);
    if (kwFont) {
      font = kwFont[1];
    } else {
      // Check 2nd positional string arg: `text("hello", "SimHei", ...)`
      const pos2 = /^\s*(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|[^,]+)\s*,\s*["']([^"']+)["']/.exec(inner);
      if (pos2) font = pos2[1];
    }
    const kwWeight = /\bweight\s*=\s*(\d+)/.exec(inner);
    const weight = kwWeight ? Number(kwWeight[1]) : 600;
    const italic = /\bitalic\s*=\s*true\b/.test(inner);
    if (font) {
      out.push({ font, weight, italic });
    } else if (weight !== 600 || italic) {
      out.push({ font: "cjk", weight, italic });
    }
  }
  return out;
}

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

    const stagedFontPaths = new Set();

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

    const resolveFontInWasm = (query, weight = 600, italic = false, needsCjk = true) => {
      if (typeof ex.kalque_font_resolve !== "function") return null;
      const [qPtr, qLen] = writeStr(query);
      try {
        ex.kalque_font_resolve(qPtr, qLen, weight, italic ? 1 : 0, needsCjk ? 1 : 0);
        const res = JSON.parse(readResultStr());
        return res;
      } catch {
        return null;
      } finally {
        ex.kalque_free(qPtr, Math.max(1, qLen));
      }
    };

    const stageHostFontOnce = (filePath, setAsDefaultIdx = null) => {
      if (!filePath || !existsSync(filePath)) return false;
      try {
        if (!stagedFontPaths.has(filePath) || setAsDefaultIdx !== null) {
          const fbytes = readFileSync(filePath);
          if (!stagedFontPaths.has(filePath)) {
            putAsset(filePath, fbytes);
            stagedFontPaths.add(filePath);
          }
          if (setAsDefaultIdx !== null) {
            const [fptr, flen] = writeBytes(fbytes);
            try {
              ex.kalque_font_put(fptr, flen, setAsDefaultIdx);
            } finally {
              ex.kalque_free(fptr, Math.max(1, flen));
            }
          }
        }
        return true;
      } catch {
        return false;
      }
    };

    // 1. Scan host font headers (~10ms) and populate WASM `GimpFontFactory` catalog
    const hostCatalog = scanHostFontCatalog();
    if (hostCatalog.length > 0 && typeof ex.kalque_font_catalog_put === "function") {
      const [jPtr, jLen] = writeStr(JSON.stringify(hostCatalog));
      try {
        ex.kalque_font_catalog_put(jPtr, jLen);
        readResultBytes();
      } catch {
        // Ignore catalog serialization mismatch
      } finally {
        ex.kalque_free(jPtr, Math.max(1, jLen));
      }
    }

    // 2. Stage primary host CJK fallback font once so default `text(...)` / `badge_pill(...)` works immediately
    const defaultCjk = resolveFontInWasm("cjk-sans", 600, false, true);
    if (defaultCjk && defaultCjk.file_path) {
      stageHostFontOnce(defaultCjk.file_path, defaultCjk.index ?? 0);
    }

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

    const listFonts = (filter = null) => spec(filter ? `fonts:${filter}` : "fonts", false);

    class KalqueSession {
      constructor() {
        this.id = ex.kalque_session_new();
      }

      /** Automatically pre-load referenced image/pattern files & on-demand system/local fonts in `code`. */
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

        for (const req of extractTextFontRequests(code)) {
          const ext = extname(req.font).toLowerCase();
          if (SFNT_EXTS.has(ext) || req.font.includes("/") || req.font.includes("\\")) {
            const full = isAbsolute(req.font) ? req.font : resolve(baseDir, req.font);
            if (existsSync(full) && !stagedFontPaths.has(req.font)) {
              putAsset(req.font, readFileSync(full));
              stagedFontPaths.add(req.font);
              continue;
            }
          }
          const resolved = resolveFontInWasm(req.font, req.weight, req.italic, false);
          if (resolved && resolved.file_path) {
            stageHostFontOnce(resolved.file_path, null);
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
      listFonts,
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
