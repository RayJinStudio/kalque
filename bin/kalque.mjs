#!/usr/bin/env node
/**
 * `kalque` / `npx kalque` — Cross-platform WebAssembly CLI entry point.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, extname } from "node:path";
import { performance } from "node:perf_hooks";
import { loadKalque } from "../lib/index.mjs";

const args = process.argv.slice(2);

if (args.length === 0 || args[0] === "--help" || args[0] === "-h") {
  console.log(
    "kalque (WASM) — Pure-Rust headless 2D compositor & brush engine\n" +
      "Usage:\n" +
      "  kalque spec [--topic fonts|blend|color|select|warp|text|mask|group|paint|psd | --gbnf]\n" +
      "  kalque fonts [filter]\n" +
      "  kalque eval [--strict] [--annotate] [--quality 90] [--json] [--out out.png|jpg|webp|psd|psb|svg|gbr] [script.kq]\n" +
      "  kalque lint [--json] [script.kq]\n" +
      "  kalque mcp"
  );
  process.exit(0);
}

if (args[0] === "--version" || args[0] === "-V") {
  const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf-8"));
  console.log(pkg.version);
  process.exit(0);
}

const cmd = args[0];
if (cmd === "mcp") {
  await import("./kalque-mcp.mjs");
} else if (cmd === "fonts") {
  const kalque = await loadKalque();
  console.log(kalque.listFonts(args[1] ?? null));
  process.exit(0);
} else if (cmd === "spec") {
  const kalque = await loadKalque();
  if (args[1] === "--gbnf") {
    console.log(kalque.spec(null, true));
  } else if (args[1] === "--topic" && args[2]) {
    console.log(kalque.spec(args[2], false));
  } else {
    console.log(kalque.spec(null, false));
  }
  process.exit(0);
} else if (cmd === "eval" || cmd === "lint") {
  const kalque = await loadKalque();
  let strict = false;
  let annotate = false;
  let json = false;
  let quality = 90;
  const outs = [];
  let scriptPath = null;

  for (let i = 1; i < args.length; i++) {
    const a = args[i];
    if (a === "--strict") strict = true;
    else if (a === "--annotate") annotate = true;
    else if (a === "--json") json = true;
    else if (a === "--quality" || a === "-q") quality = Number(args[++i] ?? 90);
    else if (a === "--out" || a === "-o") outs.push(args[++i]);
    else if (!a.startsWith("-")) scriptPath = a;
  }

  const code = scriptPath ? readFileSync(scriptPath, "utf-8") : readFileSync(0, "utf-8");
  const baseDir = scriptPath ? dirname(scriptPath) : process.cwd();
  const sess = kalque.createSession();
  const t0 = performance.now();
  try {
    const outText = sess.eval(code, { strict, json, baseDir });
    const ms = (performance.now() - t0).toFixed(1);
    if (cmd === "eval") {
      for (const p of outs) {
        const dir = dirname(p);
        if (dir && dir !== ".") mkdirSync(dir, { recursive: true });
        const ext = extname(p).replace(/^\./, "");
        const bytes = sess.exportBytes(ext, { annotate, quality });
        writeFileSync(p, bytes);
      }
    }
    console.log(json ? outText : outText.replace("0.0ms", `${ms}ms`));
  } catch (err) {
    console.error(`eval error: ${err.message}`);
    process.exit(1);
  } finally {
    sess.dispose();
  }
} else {
  console.error(`Unknown command '${cmd}'`);
  process.exit(1);
}
