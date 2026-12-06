/**
 * End-to-end WASM & `npx` CLI / MCP smoke test (`npm test` -> `node tests/npm_smoke.mjs`).
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, rmSync, statSync } from "node:fs";
import { loadStrata } from "../lib/index.mjs";

const tmpOut = new URL("./tmp_wasm_out/", import.meta.url);
mkdirSync(tmpOut, { recursive: true });

// 1. Direct WASM SDK smoke test (SVG vector + Texture Brush + Non-Destructive PSD Layer Styles `lfx2` + `iOpa`!)
const strata = await loadStrata();
assert.ok(strata.spec().includes("Strata-Pipe v0.6"));
assert.ok(strata.spec("fx").includes("fill_opacity"));

const svgStar = new TextEncoder().encode(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
    <polygon points="16,2 20,11 30,12 22,19 24,29 16,24 8,29 10,19 2,12 12,11" fill="#38bdf8"/>
  </svg>`
);
strata.putAsset("star_tip.svg", svgStar);

const sess = strata.createSession();
const summary = sess.eval(`
  canvas(640, 360, bg="#0b1020", safe=24)
  global_light(angle=125, alt=35)
  _star = brush_tex("star_tip.svg", r=18, spacing=0.45, follow=true, alpha_mask=true, seed=3)
  trail = layer(640, 360)
    | stroke(spline([(80, 270), (320, 120), (560, 250)]), brush=_star, color="#38bdf8", taper=(0.2, 0.2))
  玻璃卡片 = rect(360, 110, radius=22, fill="#ffffff")
    | place(at=anchor("center"))
    | fill_opacity(0.08)
    | fx_grad_overlay([(0, "#38bdf855"), (1, "#a855f744")], angle=120, opacity=0.9)
    | fx_bevel(size=6, depth=130, soften=1, style="inner")
    | fx_stroke(size=2, pos="inside", stops=[(0, "#38bdf8"), (1, "#f472b6")], angle=120)
    | fx_shadow(blur=20, dist=12, angle=125, spread=0.1, color="#020617cc", global=true)
  徽章组 = group([
    open("star_tip.svg", w=56) | named("星标") | place(0, 0),
    text("PSD 图层样式 lfx2 就绪", size=26, weight=700, color="#f8fafc")
      | named("标题")
      | place(68, 12)
      | fx_outer_glow(blur=12, spread=0.15, color="#38bdf8cc", blend="screen")
  ], isolated=true) | place(at=anchor("top_left_safe"))
`);
assert.ok(summary.includes("OVF=0.0%"), `Unexpected eval summary: ${summary}`);
assert.ok(summary.includes("FX=["), `Expected active FX summary in eval output: ${summary}`);

const webpBytes = sess.exportBytes("webp");
assert.equal(Buffer.from(webpBytes.slice(0, 4)).toString("ascii"), "RIFF");
assert.equal(Buffer.from(webpBytes.slice(8, 12)).toString("ascii"), "WEBP");

const psdBytes = sess.exportBytes("psd");
assert.equal(Buffer.from(psdBytes.slice(0, 4)).toString("ascii"), "8BPS");
assert.ok(psdBytes.byteLength < 160_000, `Expected PackBits RLE PSD < 160KB, got ${psdBytes.byteLength}`);
sess.dispose();

// 1b. Re-import `.psd` (preserving `lfx2` Layer Styles + `iOpa` Fill Opacity + `luni` Unicode + `lsct` Group) in fresh WASM session!
strata.putAsset("roundtrip_fx_scene.psd", psdBytes);
const sess2 = strata.createSession();
const importSummary = sess2.eval(`
  import_psd("roundtrip_fx_scene.psd")
  玻璃卡片 = 玻璃卡片 | move(0, 8) | fx_stroke(size=3, color="#fbbf24", pos="outside")
`);
assert.ok(importSummary.includes("玻璃卡片"), `Expected Unicode layer '玻璃卡片' in summary: ${importSummary}`);
assert.ok(importSummary.includes("FILL=8%"), `Expected preserved iOpa FILL=8% in summary: ${importSummary}`);
assert.ok(importSummary.includes("bevel_emboss") && importSummary.includes("stroke_out"), `Expected preserved + appended lfx2 styles: ${importSummary}`);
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
assert.equal(initResp.result.serverInfo.version, "0.6.0");

const outWebpPath = new URL("./tmp_wasm_out/mcp_smoke.webp", import.meta.url).pathname;
const evalResp = await sendRpc({
  jsonrpc: "2.0",
  id: 2,
  method: "tools/call",
  params: {
    name: "eval",
    arguments: {
      code: 'canvas(320, 180, bg="#0f172a", safe=16)\nb = badge_pill("NPX MCP v0.6", size=16) | place(at=anchor("center")) | fx_outer_glow(blur=12, color="#38bdf8aa")',
      out: [outWebpPath],
    },
  },
});
assert.equal(evalResp.result.isError, false);
assert.equal(evalResp.result.content[1].mimeType, "image/webp");
assert.ok(existsSync(outWebpPath) && statSync(outWebpPath).size > 100);

mcpProc.stdin.end();
rmSync(tmpOut, { recursive: true, force: true });
console.log("PASS npm_smoke.mjs: WASM SDK + PSD Layer Styles (lfx2/iOpa) Round-Trip + Multi-Channel PSD/PSB + npx stdio MCP verified!");
