# Strata v0.3 — Pure-Rust Headless 2D Layer Compositor, Matting & Brush Engine for AI Agents

Strata rewrites headless GIMP's 2D layer compositing, selection/matting, perspective & liquify transforms, non-destructive color grading, layer groups, clipping masks, typography layout, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.3, `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), native PNG/JPEG/PSD/SVG I/O, and a zero-`tokio` 4-tool MCP server (~1.4 MB static binary).

## Key Capabilities Through v0.3.0

- **Selection, Chroma-Key Matting & Morphology (`select.rs`)**: Green/blue-screen `chroma_key` with CbCr soft ramp & color-spill suppression (`despill`), contiguous `magic_wand` / `wand_cut`, global `select_color` / `color_cut`, and morphological `grow`, `shrink`, and `border`.
- **3D Perspective Homography, Liquify Warp & Lanczos-3 (`warp.rs`)**: Exact 8-DOF 4-point `perspective([tl, tr, br, bl])` mockup projection, fold-free inverse-displacement `warp` liquify brush (`push`, `bloat`, `pinch`, `swirl`), and separable 2-pass `resize(..., filter="lanczos")`.
- **Studio Tonal & Lens Grading (`filters.rs`)**: Luminance-preserving 3-zone `color_balance`, `levels`, `curves`, `hsl`, `temp`, radial `vignette`, and deterministic film `grain`.
- **Macros, Comprehensions, Layer Groups & Clipping Masks (`strata-lang` & `scene.rs`)**: `def` parametric macros, `[... for i in range(n)]`, Pass-Through & Isolated `group([...])`, and Porter-Duff Src-Atop `clip_to` stacks exported with native Photoshop `8BPS` clipping flags.
- **Headless Paint & Retouch (`paint.rs`)**: Wet/dry `smudge` accumulator, Red-Black Gauss-Seidel SOR Laplace `heal`, `along_alpha` contour strokes, `dodge`/`burn`, `convolve`, and mandala symmetry.

## Build & Run

```bash
cargo test --workspace
cargo build --profile static-release

./target/static-release/strata eval --strict --quality 92 \
  --out v03_mockup.png \
  --out v03_mockup.jpg \
  --out v03_mockup.psd \
  examples/v03_mockup_matting.strata
```
