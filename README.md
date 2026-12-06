# Strata v0.2 — Pure-Rust Headless 2D Layer Compositor & Brush/Smudge Engine for AI Agents

Strata rewrites headless GIMP's 2D layer compositing, non-destructive color grading, layer groups, clipping masks, typography layout, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.2 (`def` macros + `[... for i in range(n)]` comprehensions), `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), native PNG/JPEG/PSD/SVG I/O, and a zero-`tokio` 4-tool MCP server (~1.4 MB static binary).

## What's New in v0.2.0

- **Parametric Macros & List Comprehensions (`strata-lang`)**: Define reusable components with `def card(i, title="Pro") = ...`, iterate with `[card(i, labels[i]) for i in range(3)]`, index lists (`labels[i]`), and concatenate strings (`"0" + str(i + 1)`).
- **Layer Groups (`group([...], isolated=false|true)`)**: Supports both GIMP/Photoshop **Pass-Through** groups (`isolated=false`) and **Isolated** groups (`isolated=true`), plus whole-group transforms (`place`, `move`, `below`) and group-level raster filters (`shadow`, `blur`).
- **Non-Destructive Clipping Masks (`layer | clip_to(base)`)**: True Porter-Duff Src-Atop alpha-locked clipping stacks (also exported with Photoshop `8BPS` clipping byte `1` in `.psd` files).
- **Pure-Rust JPEG Read & Write**: Magic-byte auto-detecting `open("photo.jpg|.jpeg|.png")` (supporting RGB24, Grayscale L8, and CMYK32 JPEGs) and configurable `--quality 1..100` `.jpg` export across CLI and MCP.

## Build & Run

```bash
cargo test --workspace
cargo build --profile static-release

./target/static-release/strata eval --strict --quality 92 \
  --out v02_showcase.png \
  --out v02_showcase.jpg \
  --out v02_showcase.psd \
  examples/v02_grid_clipping.strata
```
