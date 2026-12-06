# Strata v0.4.0 — Pure-Rust & Zero-Install `npx` WASM Headless 2D Compositor, Brush & Matting Engine

Strata rewrites headless GIMP's 2D layer compositing, selection/matting, 3D perspective & liquify transforms, non-destructive color grading, layer groups, clipping masks, typography layout, custom image/SVG/`.gbr` texture brushes, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.4, `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), native PNG/JPEG/WebP/SVG/GBR/PackBits-RLE-PSD I/O, a ~2.4 MB native binary, and a **1.7 MB zero-dependency `npx` WASM distribution**.

## What's New in v0.4.0

- **Pure-Rust WebP Read & Lossless RGBA8 Write (`image-webp`)**: `open("photo.webp")` decodes VP8 lossy, VP8L lossless, and ALPH transparency chunks; `export` / `--out` encodes lossless RGBA8 `.webp` directly in Rust & WASM.
- **W3C SVG Vector Rasterization Import (`resvg`)**: `open("icon.svg", w=256, h=)` rasterizes paths, gradients, strokes, transforms, and `viewBox` geometry cleanly at arbitrary target pixel dimensions.
- **Custom Image / SVG / GIMP `.gbr` Texture & Stamp Brushes (`brush_tex`)**: `brush_tex("tip.png|webp|svg|gbr", r=22, spacing=0.45, angle=0, follow=true, alpha_mask=false, jitter=0.04, seed=7)` stamps full-color image hoses or alpha-tinted GIMP v2 `.gbr` brushes with automatic spline tangent rotation (`follow=true`), stroke taper, and mandala symmetry—plus native `.gbr` v2 export.
- **Adobe Photoshop `.psd` (`8BPS`) PackBits RLE Compression (`compression = 1`)**: Compresses both per-layer RGBA channels and merged composite image data via scanline PackBits RLE, shrinking multi-layer `.psd` deliverables by **11.5x–52.6x** while preserving layer names, blend modes, and clipping masks (`clipping = 1`).
- **Zero-Install `npx` WASM SDK, CLI & MCP Server (`wasm/strata.wasm`)**: Compiles `strata-wasm` to `wasm32-unknown-unknown` with an in-memory virtual asset & font store (`vfs.rs`) and zero npm dependencies (`bin/strata.mjs`, `bin/strata-mcp.mjs`, `lib/index.mjs`).
- **Automated Benchmark Suite (`bench/run_benchmark.py`)**: Evaluates Strata v0.4.0 head-to-head against idiomatic Python `Pillow` + `NumPy` across 6 canonical compositing, retouching, matting, perspective, and vector/texture tasks.

## Head-to-Head Benchmark Summary (`bench/results/benchmark_summary.json`)

| Task | Pillow Tokens | Strata Tokens | Token Reduction | Visual Lint (`OVF` / Warns) | PackBits RLE `.psd` Size (Compression) |
| :--- | ---: | ---: | ---: | :---: | ---: |
| `01_hero_banner` (Heal + Smudge + CJK) | 563 | 314 | **1.79x** | `0.0%` / `0` | 1,049.5 KB (**16.9x**) |
| `02_card_grid_clipping` (Macros + `clip_to`) | 436 | 190 | **2.29x** | `0.0%` / `0` | 847.7 KB (**11.5x**) |
| `03_perspective_mockup` (4-Pt Homography) | 525 | 141 | **3.72x** | `0.0%` / `0` | 236.0 KB (**29.8x**) |
| `04_chroma_key_composite` (Key + Despill) | 329 | 89 | **3.70x** | `0.0%` / `0` | 316.2 KB (**14.8x**) |
| `05_mandala_badge` (8-Fold Symmetry) | 302 | 95 | **3.18x** | `0.0%` / `0` | 196.3 KB (**41.3x**) |
| `06_svg_texture_brush_psd` (SVG + `brush_tex`) | 339 | 142 | **2.39x** | `0.0%` / `0` | 154.0 KB (**52.6x**) |
| **Total / Mean (6/6 Strict Pass)** | **2,494** | **971** | **2.57x fewer tokens** | **6/6 PASS** | **27.8x mean RLE ratio** |

## Build, Test & Run (Native + `npx` WASM)

```bash
# 1. Native Rust workspace test & release build
cargo test --workspace --all-targets
cargo build --profile static-release --workspace

# 2. WASM build & zero-dependency Node/MCP smoke test
npm run build:wasm
npm test

# 3. Render flagship v0.4.0 showcase to PNG, WebP, and PackBits RLE PSD
./target/static-release/strata eval --strict \
  --out assets/v04_showcase.png \
  --out assets/v04_showcase.webp \
  --out showcase.psd \
  examples/v04_svg_webp_texbrush.strata

# 4. Reproduce full 6-task Pillow vs. Strata benchmark suite
python3 bench/run_benchmark.py
```
