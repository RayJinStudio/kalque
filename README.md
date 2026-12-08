# Kalque

<p align="center">
  <strong>English</strong> | <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <strong>Pure-Rust Headless 2D Layer Compositing Engine for AI Agents &amp; Programmatic Graphics Workflows</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust-dea584?logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/Footprint-~2%20MB%20Headless-f59e0b" alt="~2 MB Headless" />
  <img src="https://img.shields.io/badge/Runtime-Native%20%7C%20WebAssembly-654ff0?logo=webassembly" alt="WASM" />
  <img src="https://img.shields.io/badge/Protocol-MCP%20%26%20Agent%20Skill-0ea5e9" alt="MCP" />
  <img src="https://img.shields.io/badge/Formats-PSD%20%7C%2064--bit%20PSB%20%7C%20PNG%20%7C%20WebP%20%7C%20JPG%20%7C%20SVG%20%7C%20GBR-10b981" alt="Formats" />
  <img src="https://img.shields.io/badge/License-GPL--3.0-blue" alt="GPL-3.0 License" />
</p>

---

## Etymology: Why "Kalque"?

The name **Kalque** derives from ***Calque*** — the official French term for **"Layer"** in French-localized editions of Adobe Photoshop and GIMP. Across visual arts and linguistics, *calque* carries a dual meaning:

1. **Translucent Tracing & Overlay**: Tracing paper used by artists to layer, refine, and paint over reference structures without destroying what lies beneath.
2. **1:1 Structural Replication**: A loan translation that reproduces the exact internal structure of a source system part-for-part.

Replacing the initial *C* with ***K*** stands for **Kernel** — signifying a pure-Rust graphics compositing and painting **kernel** engineered as a 1:1 structural counterpart to GNOME GIMP's core architecture, built natively for AI agents and programmatic workflows.

---

## Overview

End-to-end generative image models typically output flat, uneditable bitmaps ("dead pixels") where typos, layout collisions, or subtle styling tweaks require regenerating the entire image. Conversely, ad-hoc scripting with general-purpose image libraries lacks physically grounded blend spaces, wet brush dynamics, and non-destructive Adobe `.psd` / `.psb` authoring.

**Kalque** bridges autonomous AI agents and professional human-in-the-loop design workflows:

- **Ultra-Lightweight (~2 MB), Pure-Rust & Headless**: Written 100% in safe Rust with zero C/C++ system libraries, zero GUI/X11/GPU display dependencies, and zero headless-browser bloat. The entire engine compiles into an **~2 MB** standalone native binary or zero-dependency `npx` WebAssembly bundle — replacing hundreds of megabytes of desktop software or Chromium/Python stacks with millisecond cold starts in AI agent sandboxes, serverless workers, CI/CD, and browsers.
- **Live-Editable Source Delivery**: Through the declarative `Kalque-Pipe` (`.kq`) pipeline language, AI agents can directly build and export `.psd` / `.psb` source files with a complete editable layer tree (supporting canvases up to `300,000 × 300,000` px), ready for seamless manual fine-tuning in Photoshop, Photopea, or GIMP.
- **1:1 GIMP-Aligned Pure-Rust Implementation**: Reimplements GNOME GIMP's core architecture and image-processing capabilities (layer blending, brushwork, smudging, retouching, and filters) in pure Rust with a 1:1 source-tree alignment.
- **Agent-Native Guardrails**: Purpose-built for closed-loop AI agent workflows — featuring 6 automatic visual quality checks (canvas/safe-zone overflow `OVF`, text contrast `WCAG`, subject occlusion `OCC`, highlight clipping `CLIP`, warp tearing `TEAR`, and healing seam continuity `SEAM`), strict auto-rollback on violations, transactional scene snapshots (`checkpoint` / `rollback` / `undo`), visual diagnostic annotations, and GBNF grammar constraints so agents can safely iterate and self-correct.

---

## Showcase Demos

### Demo 1: 1:1 Oil-Painting Brushstroke Recreation

> **Prompt:** `使用Kalque用画笔等工具绘制这个图片。不使用其他语言等工具，模仿人类绘画流程进行绘制，尽可能一比一还原，可以自定义一些笔刷。`
> *(Use Kalque to paint this image with brushes and other tools. Do not use other languages or tools, mimic the human painting process, and reproduce it as faithfully as possible, with some custom brushes.)*

Connected via the Kalque MCP server, an AI agent inspects the reference illustration's composition, color blocks, and linework, then invokes brush operators to reproduce it stroke by stroke on the canvas — from base color laying, textured brushstrokes, and facial contouring to wet brush edge transitions — faithfully recreating the original expression with delicate oil painting aesthetics.

| Reference Image (`doc/chiikawa_orign.jpg`) | Kalque Brush Recreation (`doc/chiikawa_draw.png`) |
| :---: | :---: |
| <img src="doc/chiikawa_orign.jpg" alt="Original Chiikawa Reference" width="420" /> | <img src="doc/chiikawa_draw.png" alt="Kalque Oil Painting Output" width="420" /> |

<p align="center">
  <img src="doc/chiikawa_timelapse.gif" alt="Stroke-by-Stroke Painting Timelapse" width="720" />
  <br />
  🎬 <a href="doc/chiikawa_timelapse.mp4"><strong>Watch Stroke-by-Stroke Painting Timelapse (MP4)</strong></a>
</p>

---

### Demo 2: Structured Multi-Layer Promotional Poster Design

> **Prompt:** `使用Kalque设计一张Kalque软件的宣传海报，图层设计要合理方便手工微调`
> *(Design a promotional poster for Kalque using Kalque, with well-structured layers for easy manual fine-tuning.)*

Kalque authors a complete product poster organized into semantic layer groups (`lsct`) with color tags, live-editable Adobe `TySh` text layers, non-destructive `lfx2` layer styles (bevel & emboss, inner/outer glows, gradient strokes, drop shadows), `vmsk` Bézier vector masks, and tiled `PtFl` background patterns. Designers can open the exported `.psd` directly to edit copy, adjust typography, or tweak individual layer effects by hand.

<p align="center">
  <img src="doc/poster.png" alt="Kalque Structured Promotional Poster" width="760" />
</p>

<p align="center">
  <img src="doc/poster_timelapse.gif" alt="Layer-by-Layer Construction Timelapse" width="720" />
  <br />
  🎬 <a href="doc/poster_timelapse.mp4"><strong>Watch Layer-by-Layer Construction Timelapse (MP4)</strong></a>
</p>

---

## Features & Capabilities

### 1. Non-Destructive PSD & 64-Bit Large Document PSB Engine
- **Bidirectional `.psd` & `.psb` I/O**: Reads and writes multi-channel `.psd` and 64-bit `.psb` documents up to `300,000 × 300,000` px with streaming PackBits RLE encoding, automatic `.psb` promotion above `30,000` px, and 1/8/16/32-bit channel decoding across RGB, CMYK, Lab, Grayscale, Indexed, and Multichannel modes.
- **Live Editable Typography (`TySh` / `Txt2`)**: Shapes CJK and Latin TrueType/OpenType outlines while emitting full Adobe ATE `EngineData` descriptors so point text, paragraph boxes, and pill badges remain double-click editable in desktop editors.
- **Non-Destructive Layer Styles (`lfx2` / `lrFX`)**: Real-time 2D Euclidean distance-transform rendering and round-trip serialization for Drop Shadow, Inner Shadow, Outer/Inner Glow, Color/Gradient/Pattern Overlay, Inside/Center/Outside Stroke, Bevel & Emboss, Satin, and `iOpa` Fill Opacity (including stackable `*Multi` effects).
- **Adjustment Layers, Vector Masks & Patterns**: Full support for 9 PSD adjustment layers (`levl`, `curv`, `hue2`, `blnc`, `mixr`, `expA`, `phfl`, `blwh`, `nvrt`), 8× supersampled cubic Bézier `vmsk` vector masks with boolean Pathfinder ops (`combine`, `subtract`, `intersect`, `exclude`), `Patt`/`Pat2`/`Pat3` pattern libraries with `PtFl` Pattern Fill layers, and `SoLd`/`lnk2` Smart Objects.

### 2. Painting, Retouching, Matting & Spatial Warping
- **Procedural & Textured Brushes**: Sub-pixel Catmull-Rom, cubic Bézier, arc, and alpha-contour stroke resampling with Gaussian hardness LUTs, tangent-following `.gbr`/SVG/PNG/WebP custom stamp brushes, pressure taper, and mirror/Mandala symmetry.
- **Wet Paint & Seamless Retouching**: Stateful pickup-buffer wet `smudge` in straight linear RGBA, 500-iteration adaptive-SOR Poisson Laplace `heal` / `heal_line` for seamless blemish removal, `clone` stamp, perceptual `dodge`/`burn`, and local `convolve`.
- **Matting, 3D Perspective & Print Preflight**: YCbCr `chroma_key` with spill suppression, contiguous `magic_wand` / `wand_cut`, global `select_color`, morphological `grow`/`shrink`/`border`, 8-DOF homography `perspective` quad warping, fold-free Liquify `warp`, plus the companion `kalque-print` preflight auditor (CMYK Total Ink Coverage, out-of-gamut detection, 300-DPI sizing, and bleed verification).

### 3. Lightweight Headless Runtime & Agent-Native Guardrails
- **~2 MB Zero-Dependency Headless Footprint**: Pure Rust from pixel math to image/PSD codecs — runs completely headless without Cairo, GEGL, ImageMagick, or a display server, shipping as an ~2 MB native executable or single-file `.wasm` module across Linux, macOS, Windows, Node.js, Deno, Bun, and Web.
- **Automated Visual Auditing & Safe Rollback**: Every `eval` audits safe-zone/canvas overflow (`OVF`), text readability contrast (`WCAG`), subject occlusion (`OCC`), highlight clipping (`CLIP`), Liquify mesh tearing (`TEAR`), and healing boundary continuity (`SEAM`). With `strict=true`, violations automatically roll back the canvas and return actionable diagnostics alongside full `checkpoint` / `rollback` / `undo` session control.
- **Diagnostic Annotations, Constrained Decoding & Low-Token Introspection**: Optional `annotate=true` overlays safe margins, bounding boxes, and brush spines for visual debugging; ships a formal GBNF grammar ([`grammar/kalque_pipe.gbnf`](grammar/kalque_pipe.gbnf)) for `llama.cpp` / `vLLM` / `XGrammar` syntax-error-free generation and progressive on-demand operator discovery across 4 compact MCP tools.

<details>
<summary><strong>1:1 GNOME GIMP Source Tree Mapping (<code>crates/kalque-core/src/</code>)</strong></summary>

<br />

To make `kalque-core` immediately navigable for graphics engineers and GNOME GIMP contributors, every subsystem mirrors GIMP's exact directory and module layout:

| GIMP C Path (`gimp/`) | `kalque-core/src/` Module | Responsibility |
| :--- | :--- | :--- |
| `app/core/gimpbuffer.c` | `app/core/gimpbuffer.rs` | `64×64` Copy-on-Write (`Arc<Tile64>`) `TileSurface` buffer |
| `app/core/gimpimage*.c` | `app/core/gimpimage.rs`, `gimpimage_audit.rs` | `CanvasScene`, PPI resolution, guides, pattern registry, CoW undo & 6 visual invariants |
| `app/core/gimplayer.c` | `app/core/gimplayer.rs` | `Layer`, `LayerKind` (Raster, Shape, Text, Group, Adjustment), `bake_styles` |
| `app/core/gimpprojection.c`, `gimpgrouplayer.c` | `app/core/gimpprojection.rs` | Pass-Through (`pass`) & Isolated (`norm`) groups, `clbl` clipping chains, `knko` knockout |
| `app/core/gimpbezierdesc.c`, `gimpscanconvert.c` | `app/core/gimpbezierdesc.rs` | Cubic Bézier subpaths, boolean Pathfinder ops & 8× sub-pixel AA scanline rasterizer |
| `app/core/gimpbrush*.c` | `app/core/gimpbrush.rs` | GIMP `.gbr` grayscale & RGBA brush codec |
| `app/core/gimppattern.c` | `app/core/gimppattern.rs` | `PatternBitmap`, `PsdPattern`, `PsdPatternFillSpec` & periodic bilinear/MIP sampler |
| `app/core/gimpchannel-select.c`, `gimplineart.c` | `app/core/gimpchannel_select.rs`, `gimplineart.rs` | Magic Wand, Select by Color, YCbCr Chroma Key, Smart Line-Art Gap-Closing Fill & Grow/Shrink |
| `app/core/gimpdynamics*.c`, `gimpimage-convert-indexed.c` | `app/core/gimpdynamics.rs`, `gimpimage_convert_indexed.rs` | Paint Dynamics mapping matrix, CIE Lab Median-Cut palette quantization & Floyd-Steinberg/Bayer dithering |
| `app/core/gimpdrawable-*.c` | `app/core/gimpdrawable_fill.rs`, `_transform.rs`, `_filters.rs` | Analytic SDF shapes, gradients, 8-DOF perspective, Liquify warp, Lanczos-3 & spatial filters |
| `app/core/gimpimagefile.c` | `app/core/gimpimagefile.rs` | In-memory WASM VFS + auto-detecting PNG / JPEG / WebP / SVG / GBR / PSD / PSB loader |
| `app/operations/layer-modes/*.c` | `app/operations/layer_modes/*.rs` | `RGB_LINEAR`, `RGB_PERCEPTUAL` & `CIE LAB` blend spaces, Porter-Duff & Soft Light kernels |
| `app/operations/gimpoperation*.c` | `app/operations/gimpoperation*.rs` | Levels, Curves, HSL, Color Balance, Channel Mixer, Exposure, Threshold, Posterize, Offset, Displace, Procedural Noise, Median & 2D EDT |
| `app/paint/*.c` | `app/paint/*.rs` | Stroke resampling, tiling/Mandala symmetry, 1-bit pixel-art Pencil, texture brushes, wet smudge, SOR Poisson heal, clone & dodge/burn |
| `app/text/*.c` | `app/text/gimptextlayout.rs`, `gimptextlayer.rs`, `gimptext_path.rs` | TrueType/OpenType CJK/Latin shaping, inline multi-style `span`s, `letter_spacing`, vertical CJK, text-on-path & `TySh` rich text |
| `plug-ins/common/file-*.c` | `plug_ins/common/file_png_jpg_webp_svg.rs` | Lossless PNG / WebP, JPEG, SVG layout blueprint & extension export router |
| `plug-ins/file-psd/*.c` | `plug_ins/file_psd/*.rs` | Full Section 1–5 PSD & 64-bit PSB parser, `lfx2`/`TySh`/`vmsk`/`Patt`/`SoLd` codecs & RLE exporter |

</details>

---

## `Kalque-Pipe` (`.kq`) Operator Overview

`Kalque-Pipe` is a deterministic, expression-oriented 2D graphics DSL supporting persistent layer variables, reusable `def` macros, `[expr for i in range(n)]` list comprehensions, relational layout anchors (`below`, `above`, `beside`, `inside`), and left-to-right `|` operator pipelines.

```python
canvas(1200, 630, bg="#0b1020", safe=48, ppi=300)
global_light(angle=125, alt=35)

card = rect(480, 320, radius=24, fill="#ffffff")
  | place(at=anchor("right_safe"))
  | fill_opacity(0.08)
  | fx_grad_overlay([(0, "#38bdf844"), (1, "#a855f733")], angle=120)
  | fx_stroke(size=2, pos="inside", stops=[(0, "#38bdf8"), (1, "#f472b6")])
  | fx_shadow(blur=24, dist=14, color="#020617cc")
  | named("glass_card")

tag = badge_pill("EDITABLE PSD", bg="#0ea5e933", fg="#7dd3fc", stroke="#38bdf8", size=16)
  | place(at=anchor("top_left_safe"), dy=32)

headline = text("Layer-Native Graphics\nfor AI Agents", size=52, weight=700, color="#f8fafc", max_w=540)
  | below(tag, gap=24)
  | fx_outer_glow(blur=16, color="#38bdf866")
  | named("hero_title")
```

### Built-In Operator Summary (120 Operators = 46 Functions + 74 Pipe `|` Ops)

| Domain | Representative Operators | Purpose |
| :--- | :--- | :--- |
| **1. Canvas, Document & Math** | `canvas`, `global_light`, `guide`, `define_pattern`, `import_psd`, `del`, `range`, `sin`, `cos`, `sqrt`, `abs`, `str` | Initialize document dimensions/PPI/safe margins, register patterns, import `.psd`/`.psb`, and compute procedural coordinates |
| **2. Sources, Shapes, Rich Text & Paths** | `open`, `layer`, `noise_layer`, `pattern_fill`, `group`, `rect`, `ellipse`, `gradient`, `text`, `span`, `rich_text`, `text_path`, `badge_pill`, `anchor`, `brush`, `brush_tex`, `dynamics`, `line`, `spline`, `bezier`, `arc`, `along_alpha` | Load assets, generate procedural noise, shape multi-span/vertical/curved CJK & Latin text, configure brush dynamics, and build paths |
| **3. Non-Destructive PSD Adjustments & Vector Masks** | `adj_levels`, `adj_curves`, `adj_hsl`, `adj_color_balance`, `adj_channel_mixer`, `adj_exposure`, `adj_photo_filter`, `adj_black_white`, `adj_invert`, `vmask_ellipse`, `vmask_rect`, `vmask_bezier` | Create live Photoshop adjustment layers and boolean cubic Bézier vector mask subpaths |
| **4. Layout, Transform & Compositing (`\|`)** | `move`/`translate`, `place`, `below`, `above`, `beside`, `inside`, `fit`, `resize`, `crop`, `flip`, `rot`/`rotate`, `perspective`, `on_path`, `warp`, `named`, `opacity`, `fill_opacity`, `blend`, `clip_to`, `clip_group`, `knockout`, `color_tag` | Relational layout without manual coordinate math, 8-DOF perspective, curved path placement, Liquify warp, blend modes, and knockout |
| **5. Selection, Line-Art Fill, Matting & Masks (`\|`)** | `lineart_fill`, `chroma_key`, `magic_wand`, `wand_cut`, `select_color`, `color_cut`, `grow`, `shrink`, `border`, `mask`, `vmask` | Smart gap-closing line-art bucket fill, green-screen extraction, flood/color cutouts, morphological cleanup, and vector masks |
| **6. PSD Layer Styles `lfx2` (`\|`)** | `fx_shadow`, `fx_inner_shadow`, `fx_outer_glow`, `fx_inner_glow`, `fx_stroke`, `fx_color_overlay`, `fx_grad_overlay`, `fx_pattern_overlay`, `fx_bevel`, `fx_satin`, `bake_styles` | Attach non-destructive, editable Photoshop layer effects (or rasterize on demand with `bake_styles()`) |
| **7. Grading, GEGL Filters & Paint Engine (`\|`)** | `levels`, `curves`, `color_balance`, `hsl`, `temp`, `threshold`, `posterize`, `quantize`, `vignette`, `grain`, `noise`, `blur`, `sharpen`, `median`, `offset`, `displace`, `shadow`, `stroke_out`, `stroke`, `pencil`, `smudge`, `heal`, `heal_line`, `clone`, `dodge`, `burn`, `convolve`, `erase` | Color grading, indexed palette dithering, GEGL spatial filters, pixel-art pencil, dynamic brushwork, wet smudging, and Poisson healing |

> Query the complete operator catalog or any single operator signature at any time via `npx kalque spec --topic all` or `inspect(op="<name>")`.

---

## Installation & Usage

### 1. Zero-Install CLI via `npx` / npm (WebAssembly)

Run Kalque directly on any machine with Node.js — zero native compilation or system libraries required:

```bash
# Evaluate a .kq script with strict visual linting and export both PNG and layered PSD
npx kalque eval examples/hero_poster.kq --strict --out poster.png --out poster.psd

# Audit visual invariants (OVF, WCAG, OCC, CLIP, TEAR, SEAM) as JSON
npx kalque lint --json examples/hero_poster.kq

# Browse the operator catalog, domain topics, or GBNF grammar
npx kalque spec --topic all
npx kalque spec --topic paint
npx kalque spec --gbnf
```

Or install globally:

```bash
npm install -g kalque
kalque eval script.kq --strict --out output.png --out output.psb
```

### 2. MCP Server Setup (Claude Desktop, Cursor, Windsurf, Cline, etc.)

Add Kalque to your MCP client configuration to grant AI agents interactive layer authoring, painting, inspection, and PSD/PSB export capabilities:

```json
{
  "mcpServers": {
    "kalque": {
      "command": "npx",
      "args": ["-y", "kalque", "mcp"]
    }
  }
}
```

*(If you built from Rust source, you can also point `"command"` directly to the native `kalque-mcp` binary for maximum throughput.)*

The MCP server exposes 4 focused tools:
- **`eval`**: Execute `Kalque-Pipe` code in the persistent session (`strict=true` auto-rolls back on visual lint errors; `out` writes `.png`/`.jpg`/`.webp`/`.psd`/`.psb`/`.svg` and returns inline image previews).
- **`inspect`**: Query the full operator catalog (`topic="all"`), domain docs (`paint`, `psd`, `fx`, `adj`, `vmask`, etc.), exact single-operator signatures (`op="smudge"`), or JSON scene/layer audit telemetry.
- **`tx`**: Manage transactional canvas snapshots (`checkpoint`, `rollback`, `undo`, `reset`) for safe multi-step agent iteration.
- **`export`**: Export the current canvas session to one or more file formats with optional safe-zone/bounding-box diagnostic annotations (`annotate=true`).

For agent prompt integration, see [`SKILL.md`](SKILL.md) and [`llms.txt`](llms.txt).

### 3. JavaScript / TypeScript WebAssembly SDK

Embed Kalque directly inside Node.js, Deno, Bun, or browser applications with zero npm dependencies:

```javascript
import { writeFileSync } from "node:fs";
import { loadKalque } from "kalque";

const kalque = await loadKalque();
const session = kalque.createSession();

const report = session.eval(`
  canvas(800, 450, bg="#0f172a", safe=32)
  title = text("Hello Kalque", size=48, weight=700, color="#f8fafc")
    | place(at=anchor("center"))
    | fx_outer_glow(blur=14, color="#38bdf8aa")
`);
console.log(report);

writeFileSync("hello.png", session.exportBytes("png"));
writeFileSync("hello.psd", session.exportBytes("psd"));
session.dispose();
```

### 4. Building Native Binaries from Source (Rust)

Building from source produces standalone native executables (`kalque`, `kalque-mcp`, and the print preflight auditor `kalque-print`):

```bash
# 1. Run the workspace unit & round-trip integration test suite
cargo test --workspace --all-targets

# 2. Build optimized static-release native binaries (output in target/static-release/)
cargo build --profile static-release --workspace

# 3. Run the print preflight auditor (CMYK ink limit, gamut, 300-DPI sizing & bleed check)
./target/static-release/kalque-print examples/hero_poster.kq

# 4. (Optional) Rebuild the WebAssembly module and run the Node/MCP smoke suite
npm run build:wasm
npm test
```

---

## Supported Formats

| Format | Import (`open` / `import_psd`) | Export (`--out` / `export`) | Notes |
| :--- | :---: | :---: | :--- |
| **Adobe PSD (`.psd`)** | ✅ | ✅ | Multi-channel, nested groups, live `TySh` text, `lfx2` styles, adjustments, `vmsk`, `Patt`/`PtFl`, `SoLd` |
| **Adobe PSB (`.psb`)** | ✅ | ✅ | 64-bit Large Document Format up to `300,000 × 300,000` px with streaming RLE |
| **PNG (`.png`)** | ✅ | ✅ | Lossless RGBA8 with ordered dithering from linear float |
| **WebP (`.webp`)** | ✅ | ✅ | Lossless & alpha-preserving WebP |
| **JPEG (`.jpg`, `.jpeg`)** | ✅ | ✅ | Configurable quality (`1..100`) & embedded PSD JFIF thumbnails |
| **SVG (`.svg`)** | ✅ | ✅ | W3C vector rasterization via `resvg` on import; layout blueprint export |
| **GIMP Brush (`.gbr`)** | ✅ | ✅ | Grayscale mask & RGBA custom stamp brush tips |

---

## License

Released under the [GNU General Public License v3.0 (or later)](LICENSE) (`GPL-3.0-or-later`).

Core compositing, painting, and PSD/PSB subsystems in `kalque-core` are ported in pure Rust from [GNOME GIMP](https://www.gimp.org/) (`GPL-3.0-or-later`).
