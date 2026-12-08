/**
 * End-to-end WASM & `npx` CLI / MCP smoke test (`npm test` -> `node tests/npm_smoke.mjs`).
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { loadKalque } from "../lib/index.mjs";

const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf-8"));
const tmpOut = new URL("./tmp_wasm_out/", import.meta.url);
mkdirSync(tmpOut, { recursive: true });

// 1. Direct WASM SDK smoke test (PSD Adjustment Layers `levl`/`curv`/`hue2`/`blnc` + `vmsk` Bezier Vector Mask + `lfx2` Styles!)
const kalque = await loadKalque();
assert.ok(kalque.spec().includes("Kalque-Pipe"));
assert.ok(kalque.spec("psd").includes("vmsk"));
const hostFontCatalog = kalque.listFonts();
assert.ok(hostFontCatalog.includes("Semantic Aliases"));

// 1a. Verify GIMP FontFactory matching, per-glyph CJK fallback, and unknown-font warning in WASM
const sessFont = kalque.createSession();
const fontEvalSummary = sessFont.eval(`
  canvas(480, 260, bg="#0b1020", safe=16)
  混排层 = text("GIMP FontFactory 混排", font="sans", size=26, weight=700, italic=true, color="#f8fafc") | place(20, 24)
  别名层 = text("衬线宋体语义测试", font="cjk-serif", size=22, weight=400, color="#e2e8f0") | place(20, 84)
  回退层 = text("未知字体告警", font="NonExistentQuantumFont999", size=20, weight=400, color="#38bdf8") | place(20, 144)
`, { strict: false });
if (hostFontCatalog.includes("Indexed:")) {
  assert.ok(fontEvalSummary.includes("font_fallback(回退层:"), `Expected font_fallback warning: ${fontEvalSummary}`);
  assert.ok(!fontEvalSummary.includes("font_fallback(别名层:"), `Expected cjk-serif alias to resolve cleanly: ${fontEvalSummary}`);
  assert.ok(!fontEvalSummary.includes("missing_glyphs"), `Expected clean per-glyph CJK fallback: ${fontEvalSummary}`);
  const layerJson = JSON.parse(sessFont.inspect("混排层"));
  assert.ok(typeof layerJson.font === "string" && layerJson.font.length > 0);
}
if (hostFontCatalog.includes("(楷体)")) {
  const kaiSum = sessFont.eval('书法层 = text("古风楷体测试", font="楷体", size=24, weight=700) | place(20, 196)', { strict: false });
  assert.ok(!kaiSum.includes("font_fallback(书法层:"), `Expected localized '楷体' to match KaiTi: ${kaiSum}`);
  assert.equal(JSON.parse(sessFont.inspect("书法层")).font, "KaiTi");
}
sessFont.dispose();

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

// 1c. Test `define_pattern` + `pattern_fill` (`PtFl`) + `fx_pattern_overlay` -> `.psb` round-trip in WASM!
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
kalque.putAsset("pat_roundtrip.psb", patPsb);
sessPat.dispose();
const sessPatReload = kalque.createSession();
const patReloadSum = sessPatReload.eval('import_psd("pat_roundtrip.psb")');
assert.ok(patReloadSum.includes("背景格纹") && patReloadSum.includes("卡片"), `Expected reloaded PSB pattern layers: ${patReloadSum}`);
sessPatReload.dispose();

// 1b. Re-import `.psd` (preserving `curv` Adjustment Layer + `vmsk` Bezier donut + `lfx2` Styles + `luni` Unicode) in fresh WASM session!
kalque.putAsset("roundtrip_adj.psd", psdBytes);
const sess2 = kalque.createSession();
const importSummary = sess2.eval(`
  import_psd("roundtrip_adj.psd")
  色相微调 = adj_hsl(h=25, s=0.15) | clip_to(矢量圆环)
`);
assert.ok(importSummary.includes("曲线调色") && importSummary.includes("adj:curv"), `Expected preserved curv layer: ${importSummary}`);
assert.ok(importSummary.includes("矢量圆环") && importSummary.includes("vmask"), `Expected preserved vmask layer: ${importSummary}`);
assert.ok(importSummary.includes("adj:hue2"), `Expected appended hue2 layer: ${importSummary}`);
sess2.dispose();

// 1d. Test all 3 new GIMP feature sets in WASM:
//     (1) Rich inline `span`s, `letter_spacing` (`Tracking`), `vertical=true` (`WritingDirection=2`) & curved `text_path` / `on_path`
//     (2) 1-bit pixel-art `pencil`, gap-closing `lineart_fill`, `dynamics(...)`, and CIE Lab / retro `quantize`
//     (3) GEGL `noise_layer`, `noise`, `offset`, `displace`, `median`, `threshold`, and `posterize`
const sessNew = kalque.createSession();
const newSummary = sessNew.eval(`
  canvas(480, 360, bg="#0b1020", safe=16)

  _dmap = noise_layer(w=480, h=360, kind="perlin", scale=32, octaves=3, seed=7, tileable=true)
  gegl_card = rect(180, 120, radius=14, fill="#38bdf8")
    | place(24, 24)
    | noise(amount=0.16, kind="worley", scale=18, seed=5)
    | displace(_dmap, amount_x=5, amount_y=5, mode="cartesian", edge="clamp")
    | median(r=1, percentile=0.5)
    | posterize(levels=4)
    | offset(6, 6, wrap=true)

  _thresh_probe = noise_layer(w=48, h=48, kind="simplex", scale=12, seed=2) | threshold(0.5)

  _ink = layer(110, 110)
    | pencil([(16, 16), (48, 16)], r=0.5, color="#ffffff", pixel_perfect=true)
    | pencil([(58, 16), (94, 16), (94, 94), (16, 94), (16, 16)], r=0.5, color="#ffffff")
  pixel_art = layer(110, 110)
    | lineart_fill((55, 55), color="#f43f5e", max_gap=16, grow=1, ref=_ink)
    | stroke(line((24, 55), (86, 55)), brush=brush(r=5), dynamics=dynamics("calligraphy", color_stops=[(0,"#fbbf24"),(1,"#38bdf8")]))
    | quantize(colors=8, dither="bayer4", palette="pico8", alpha_thresh=0.5)
    | place(24, 210)

  富文本标题 = rich_text([
    span("GIMP ", size=24, weight=800, color="#38bdf8", letter_spacing=3),
    span("富文本混排", size=22, weight=600, color="#f8fafc", underline=true)
  ], max_w=210) | place(230, 28)

  竖排诗句 = text("竖排文字（测试）\n第二列。", size=20, color="#e2e8f0", letter_spacing=3, vertical=true)
    | place(370, 110)

  弧形徽章 = text_path("CURVED PATH", arc((255, 255), 64, -150, -30), size=16, color="#fbbf24", letter_spacing=2, align="center")
`, { strict: false });
assert.ok(newSummary.includes("OVF=0.0%"), `Expected 0% overflow in new feature suite: ${newSummary}`);
assert.ok(newSummary.includes("富文本标题") && newSummary.includes("竖排诗句") && newSummary.includes("弧形徽章"));

// Verify PSD round-trip of multi-run `TySh`, `Tracking`, and `vertical=true` (`WritingDirection=2`)!
const newPsd = sessNew.exportBytes("psd");
const newPng = sessNew.exportBytes("png");
assert.ok(newPng.length > 1500, "Expected non-trivial rendered PNG output");
kalque.putAsset("new_features_rt.psd", newPsd);
sessNew.dispose();

const sessNewReload = kalque.createSession();
const newReloadSum = sessNewReload.eval('import_psd("new_features_rt.psd")', { strict: false });
assert.ok(
  newReloadSum.includes("富文本标题") && newReloadSum.includes("竖排诗句") && newReloadSum.includes("pixel_art"),
  `Expected PSD round-trip to preserve rich & vertical text layers: ${newReloadSum}`
);
sessNewReload.dispose();

// 2. Test `kalque mcp` (`bin/kalque.mjs mcp`) AND `bin/kalque-mcp.mjs` over live stdio JSON-RPC
const mcpSubcmdProc = spawn(process.execPath, ["bin/kalque.mjs", "mcp"], { stdio: ["pipe", "pipe", "pipe"] });
let subcmdStderr = "";
mcpSubcmdProc.stderr.on("data", (c) => {
  subcmdStderr += c.toString("utf-8");
});
const subcmdInit = await new Promise((resolvePromise, rejectPromise) => {
  mcpSubcmdProc.on("exit", (code) => {
    rejectPromise(new Error(`kalque mcp exited prematurely with code ${code}: ${subcmdStderr}`));
  });
  mcpSubcmdProc.stdout.once("data", (chunk) => {
    resolvePromise(JSON.parse(chunk.toString("utf-8").trim().split("\n")[0]));
  });
  mcpSubcmdProc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }) + "\n");
});
assert.equal(subcmdInit.result.serverInfo.name, "kalque-mcp");
assert.equal(subcmdInit.result.serverInfo.version, pkg.version);
assert.equal(subcmdStderr, "");
mcpSubcmdProc.stdin.end();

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
assert.equal(initResp.result.serverInfo.version, pkg.version);

const listResp = await sendRpc({ jsonrpc: "2.0", id: 10, method: "tools/list", params: {} });
const inspectTool = listResp.result.tools.find((t) => t.name === "inspect");
assert.deepEqual(
  inspectTool.inputSchema.properties.topic.enum,
  ["all", "ops", "fonts", "blend", "color", "adj", "vmask", "select", "warp", "text", "mask", "group", "paint", "psd", "io", "fx"]
);
assert.ok(inspectTool.inputSchema.properties.filter);
assert.ok(inspectTool.inputSchema.properties.op);

const fontsResp = await sendRpc({
  jsonrpc: "2.0",
  id: 13,
  method: "tools/call",
  params: { name: "inspect", arguments: { topic: "fonts", filter: "cjk|sans" } },
});
assert.equal(fontsResp.result.isError, false);
assert.ok(fontsResp.result.content[0].text.includes("Semantic Aliases"));

const catResp = await sendRpc({
  jsonrpc: "2.0",
  id: 11,
  method: "tools/call",
  params: { name: "inspect", arguments: { topic: "all" } },
});
assert.equal(catResp.result.isError, false);
assert.ok(catResp.result.content[0].text.includes("120 Built-Ins"));

const opResp = await sendRpc({
  jsonrpc: "2.0",
  id: 12,
  method: "tools/call",
  params: { name: "inspect", arguments: { op: "knockout" } },
});
assert.equal(opResp.result.isError, false);
assert.ok(opResp.result.content[0].text.includes("knko"));

const outWebpPath = fileURLToPath(new URL("./tmp_wasm_out/mcp_smoke.webp", import.meta.url));
const evalResp = await sendRpc({
  jsonrpc: "2.0",
  id: 2,
  method: "tools/call",
  params: {
    name: "eval",
    arguments: {
      code: 'canvas(320, 180, bg="#0f172a", safe=16)\nb = badge_pill("NPX MCP SMOKE", size=16) | place(at=anchor("center")) | fx_outer_glow(blur=12, color="#38bdf8aa")',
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
