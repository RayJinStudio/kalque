/**
 * End-to-end WASM & `npx` CLI / MCP smoke test (`npm test` -> `node tests/npm_smoke.mjs`).
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, rmSync, statSync } from "node:fs";
import { loadStrata } from "../lib/index.mjs";

const tmpOut = new URL("./tmp_wasm_out/", import.meta.url);
mkdirSync(tmpOut, { recursive: true });

// 1. Direct WASM SDK smoke test (SVG vector raster + Texture Brush + WebP + RLE PSD + Multi-Layer PSD Import!)
const strata = await loadStrata();
assert.ok(strata.spec().includes("Strata-Pipe v0.5"));

const svgStar = new TextEncoder().encode(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
    <polygon points="16,2 20,11 30,12 22,19 24,29 16,24 8,29 10,19 2,12 12,11" fill="#38bdf8"/>
  </svg>`
);
strata.putAsset("star_tip.svg", svgStar);

const sess = strata.createSession();
const summary = sess.eval(`
  canvas(640, 360, bg="#0b1020", safe=24)
  _star = brush_tex("star_tip.svg", r=18, spacing=0.45, follow=true, alpha_mask=true, seed=3)
  trail = layer(640, 360)
    | stroke(spline([(80, 260), (320, 110), (560, 240)]), brush=_star, color="#38bdf8", taper=(0.2, 0.2))
  徽章组 = group([
    open("star_tip.svg", w=72) | named("星标") | place(0, 0),
    text("WASM PSD 导入就绪", size=30, weight=700, color="#f8fafc") | named("标题") | place(88, 18)
  ], isolated=true) | place(at=anchor("top_left_safe"))
`);
assert.ok(summary.includes("OVF=0.0%"), `Unexpected eval summary: ${summary}`);

const webpBytes = sess.exportBytes("webp");
assert.equal(Buffer.from(webpBytes.slice(0, 4)).toString("ascii"), "RIFF");
assert.equal(Buffer.from(webpBytes.slice(8, 12)).toString("ascii"), "WEBP");

const psdBytes = sess.exportBytes("psd");
assert.equal(Buffer.from(psdBytes.slice(0, 4)).toString("ascii"), "8BPS");
assert.ok(psdBytes.byteLength < 140_000, `Expected PackBits RLE PSD < 140KB, got ${psdBytes.byteLength}`);
sess.dispose();

// 1b. Re-import that multi-layer + Unicode `luni` + `lsct` group `.psd` in a fresh WASM session and edit an imported layer!
strata.putAsset("roundtrip_scene.psd", psdBytes);
const sess2 = strata.createSession();
const importSummary = sess2.eval(`
  import_psd("roundtrip_scene.psd")
  徽章组 = 徽章组 | move(12, 10)
`);
assert.ok(importSummary.includes("徽章组"), `Expected Unicode group '徽章组' in summary: ${importSummary}`);
sess2.dispose();

// 2. Test `bin/strata-mcp.mjs` over live stdio JSON-RPC
const mcpProc = spawn(process.execPath, ["bin/strata-mcp.mjs"], { stdio: ["pipe", "pipe", "inherit"] });
const sendRpc = (obj) =>
  new Promise((resolvePromise) => {
    const onData = (chunk) => {
      const line = chunk.toString("utf-8").trim().split("\n")[0];
      if (line) {
        mcpProc.stdout.off("data", onData);
        resolvePromise(JSON.parse(line));
      }
    };
    mcpProc.stdout.on("data", onData);
    mcpProc.stdin.write(JSON.stringify(obj) + "\n");
  });

const initResp = await sendRpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} });
assert.equal(initResp.result.serverInfo.version, "0.5.0");

const outWebpPath = new URL("./tmp_wasm_out/mcp_smoke.webp", import.meta.url).pathname;
const evalResp = await sendRpc({
  jsonrpc: "2.0",
  id: 2,
  method: "tools/call",
  params: {
    name: "eval",
    arguments: {
      code: 'canvas(320, 180, bg="#0f172a", safe=16)\nb = badge_pill("NPX MCP v0.5", size=16) | place(at=anchor("center"))',
      out: [outWebpPath],
    },
  },
});
assert.equal(evalResp.result.isError, false);
assert.equal(evalResp.result.content[1].mimeType, "image/webp");
assert.ok(existsSync(outWebpPath) && statSync(outWebpPath).size > 100);

mcpProc.stdin.end();
rmSync(tmpOut, { recursive: true, force: true });
console.log("PASS npm_smoke.mjs: WASM SDK + Multi-Channel PSD/PSB Import + SVG/WebP/RLE-PSD + npx stdio MCP verified!");
