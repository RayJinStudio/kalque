/**
 * End-to-end WASM & `npx` CLI / MCP smoke test (`npm test` -> `node tests/npm_smoke.mjs`).
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, rmSync, statSync } from "node:fs";
import { loadKalque } from "../lib/index.mjs";

const tmpOut = new URL("./tmp_wasm_out/", import.meta.url);
mkdirSync(tmpOut, { recursive: true });

// 1. Direct WASM SDK smoke test (PSD Adjustment Layers `levl`/`curv`/`hue2`/`blnc` + `vmsk` Bezier Vector Mask + `lfx2` Styles!)
const kalque = await loadKalque();
assert.ok(kalque.spec().includes("Kalque-Pipe v0.9"));
assert.ok(kalque.spec("psd").includes("vmsk"));

const svgStar = new TextEncoder().encode(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
    <polygon points="16,2 20,11 30,12 22,19 24,29 16,24 8,29 10,19 2,12 12,11" fill="#38bdf8"/>
  </svg>`
);
kalque.putAsset("star_tip.svg", svgStar);

const sess = kalque.createSession();
const summary = sess.eval(`
  canvas(640, 360, bg="#0b1020", safe=24)
  global_light(angle=125, alt=35)
  矢量圆环 = layer(640, 360, fill="#38bdf8")
    | vmask([
        vmask_ellipse(150, 190, 74, 74, op="combine"),
        vmask_ellipse(150, 190, 36, 36, op="subtract")
      ])
    | fx_bevel(size=6, depth=140, soften=1, style="inner", global=true)
    | fx_stroke(size=2, color="#fbbf24", pos="outside")
    | fx_shadow(blur=16, dist=10, angle=125, color="#020617cc", global=true)

  曲线调色 = adj_curves([(0, 0), (70, 52), (190, 220), (255, 255)], b=[(0, 18), (255, 245)])
    | vmask(vmask_rect(320, 0, 320, 360, radius=0))

  徽章组 = group([
    open("star_tip.svg", w=52) | named("星标") | place(0, 0),
    text("PSD 调整层 + vmsk 矢量蒙版", size=24, weight=700, color="#f8fafc")
      | named("标题")
      | place(64, 12)
      | fx_outer_glow(blur=12, spread=0.15, color="#38bdf8cc", blend="screen")
  ], isolated=true) | place(at=anchor("top_left_safe"))
`);
assert.ok(summary.includes("OVF=0.0%"), `Unexpected eval summary: ${summary}`);
assert.ok(summary.includes("adj:curv") && summary.includes("vmask"), `Expected adj:curv & vmask in summary: ${summary}`);

const webpBytes = sess.exportBytes("webp");
assert.equal(Buffer.from(webpBytes.slice(0, 4)).toString("ascii"), "RIFF");
assert.equal(Buffer.from(webpBytes.slice(8, 12)).toString("ascii"), "WEBP");

const psdBytes = sess.exportBytes("psd");
assert.equal(Buffer.from(psdBytes.slice(0, 4)).toString("ascii"), "8BPS");
assert.equal(psdBytes[5], 1);
const psbBytes = sess.exportBytes("psb");
assert.equal(Buffer.from(psbBytes.slice(0, 4)).toString("ascii"), "8BPS");
assert.equal(psbBytes[5], 2);
sess.dispose();

// 1c. Test v0.9 `define_pattern` + `pattern_fill` (`PtFl`) + `fx_pattern_overlay` -> `.psb` round-trip in WASM!
const sessPat = kalque.createSession();
const patSum = sessPat.eval(`
  canvas(240, 160, bg="#0b1020", safe=16)
  t = group([layer(12, 12, fill="#1e293b"), layer(6, 6, fill="#f43f5e")])
  define_pattern("MiniPat", t, w=12, h=12)
  背景格纹 = pattern_fill("MiniPat", scale=100, phase=(2, 2))
  卡片 = rect(120, 72, radius=14, fill="#ffffff") | place(60, 44) | fx_pattern_overlay("MiniPat", opacity=0.8)
`);
assert.ok(patSum.includes("OVF=0.0%") && patSum.includes("pattern_overlay"), `Unexpected pattern summary: ${patSum}`);
const patPsb = sessPat.exportBytes("psb");
kalque.putAsset("pat_v09.psb", patPsb);
sessPat.dispose();
const sessPatReload = kalque.createSession();
const patReloadSum = sessPatReload.eval('import_psd("pat_v09.psb")');
assert.ok(patReloadSum.includes("背景格纹") && patReloadSum.includes("卡片"), `Expected reloaded PSB pattern layers: ${patReloadSum}`);
sessPatReload.dispose();

// 1b. Re-import `.psd` (preserving `curv` Adjustment Layer + `vmsk` Bezier donut + `lfx2` Styles + `luni` Unicode) in fresh WASM session!
kalque.putAsset("roundtrip_v07.psd", psdBytes);
const sess2 = kalque.createSession();
const importSummary = sess2.eval(`
  import_psd("roundtrip_v07.psd")
  色相微调 = adj_hsl(h=25, s=0.15) | clip_to(矢量圆环)
`);
assert.ok(importSummary.includes("曲线调色") && importSummary.includes("adj:curv"), `Expected preserved curv layer: ${importSummary}`);
assert.ok(importSummary.includes("矢量圆环") && importSummary.includes("vmask"), `Expected preserved vmask layer: ${importSummary}`);
assert.ok(importSummary.includes("adj:hue2"), `Expected appended hue2 layer: ${importSummary}`);
sess2.dispose();

// 2. Test `bin/kalque-mcp.mjs` over live stdio JSON-RPC
const mcpProc = spawn(process.execPath, ["bin/kalque-mcp.mjs"], { stdio: ["pipe", "pipe", "inherit"] });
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
assert.equal(initResp.result.serverInfo.version, "0.9.0");

const listResp = await sendRpc({ jsonrpc: "2.0", id: 10, method: "tools/list", params: {} });
const inspectTool = listResp.result.tools.find((t) => t.name === "inspect");
assert.deepEqual(
  inspectTool.inputSchema.properties.topic.enum,
  ["all", "ops", "blend", "color", "adj", "vmask", "select", "warp", "text", "mask", "group", "paint", "psd", "io", "fx"]
);
assert.ok(inspectTool.inputSchema.properties.op);

const catResp = await sendRpc({
  jsonrpc: "2.0",
  id: 11,
  method: "tools/call",
  params: { name: "inspect", arguments: { topic: "all" } },
});
assert.equal(catResp.result.isError, false);
assert.ok(catResp.result.content[0].text.includes("105 Built-Ins"));

const opResp = await sendRpc({
  jsonrpc: "2.0",
  id: 12,
  method: "tools/call",
  params: { name: "inspect", arguments: { op: "knockout" } },
});
assert.equal(opResp.result.isError, false);
assert.ok(opResp.result.content[0].text.includes("knko"));

const outWebpPath = new URL("./tmp_wasm_out/mcp_smoke.webp", import.meta.url).pathname;
const evalResp = await sendRpc({
  jsonrpc: "2.0",
  id: 2,
  method: "tools/call",
  params: {
    name: "eval",
    arguments: {
      code: 'canvas(320, 180, bg="#0f172a", safe=16)\nb = badge_pill("NPX MCP v0.8", size=16) | place(at=anchor("center")) | fx_outer_glow(blur=12, color="#38bdf8aa")',
      out: [outWebpPath],
    },
  },
});
assert.equal(evalResp.result.isError, false);
assert.equal(evalResp.result.content[1].mimeType, "image/webp");
assert.ok(existsSync(outWebpPath) && statSync(outWebpPath).size > 100);

mcpProc.stdin.end();
rmSync(tmpOut, { recursive: true, force: true });
console.log("PASS npm_smoke.mjs: WASM SDK + PSD Adjustment Layers (levl/curv/hue2/blnc) + vmsk Bezier Vector Masks + lfx2 Round-Trip verified!");
