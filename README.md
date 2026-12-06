# Strata v0.7.0 — Pure-Rust & Zero-Install `npx` WASM Headless 2D Compositor, PSD Adjustment Layers, Bezier Vector Masks & Layer Styles Engine

Strata rewrites headless GIMP's 2D layer compositing, multi-channel Adobe `.psd`/`.psb` layer, Adjustment Layer (`levl`/`curv`/`hue2`/`blnc`), Bezier Vector Mask (`vmsk`/`vsms` + `vscg`/`vstk`), and Layer Styles (`lrFX` + `lfx2`) import/export, selection/matting, 3D perspective & liquify transforms, non-destructive color grading, layer groups, clipping masks, typography layout, custom image/SVG/`.gbr` texture brushes, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.7, `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), a ~2.8 MB native binary, and a **~1.8 MB zero-dependency `npx` WASM distribution**.

## What's New in v0.7.0 (PSD Adjustment Layers & `vmsk`/`vsms` Bezier Vector Masks)

- **GIMP-Parity PSD Adjustment Layers (`psd_adj_vec.rs` + `scene.rs`)**:
  - Parses, non-destructively composites, and losslessly exports `levl` (292-byte Master + R/G/B Levels), `curv` (monotone Fritsch-Carlson cubic Hermite Curves in both knot `(output_u16, input_u16)` and 256-byte LUT modes), `hue2`/`hue ` (Master + 6-sector angular-feathered Reds/Yellows/Greens/Cyans/Blues/Magentas Hue-Saturation & Rec.709 `Colorize`), and `blnc` (Shadows/Midtones/Highlights Color Balance with HSL luminosity preservation), plus `brit`, `nvrt`, `post`, and `thrs`.
  - Honors full Photoshop compositing scoping: canvas-wide Pass-Through (`"pass"`), Isolated Group (`"norm"`), `-2` user masks, `vmsk` vector masks, and `clip_to` (`clipping = 1`) base-clipped adjustments!
- **26-Byte `8.24` Fixed-Point Bezier Vector Masks & Vector Shape Layers (`vmsk`/`vsms` + `vscg`/`vstk`)**:
  - Decodes & encodes Photoshop `vmsk` / `vsms` (`version = 3`, `invert`/`not_linked`/`disabled` flags, `PSD_PATH_FILL_RULE`, `PSD_PATH_FILL_INIT`, closed/open cubic Bézier knots in `(Y, X)` `8.24` fixed-point), plus `vscg` (`SoCo`/`GdFl` vector fills) and `vstk` (vector stroke width, alignment, blend mode, solid/gradient content).
  - Adaptive De Casteljau subdivision + 8x vertical supersampled analytic horizontal-span rasterizer supporting all 4 Pathfinder boolean operations (`Combine`, `Subtract`, `Intersect`, `Exclude`), seamlessly driving both `LayerStyles` (`Bevel`, `Stroke`, `Glow`, `Drop Shadow`) and Adjustment Layer masks!

## Quickstart (`adj_*`, `vmask`, `fx_*`, Native & `npx` WASM)

```bash
# 1. Run all workspace unit tests (0 warnings) & build static release
cargo test --workspace --all-targets
cargo build --profile static-release --workspace

# 2. Build WASM & run live Node/MCP + PSD Adjustment/VectorMask/LayerStyles round-trip suite
npm run build:wasm
npm test

# 3. Render v0.7 Adjustment Layers + Bezier Vector Mask showcase -> .psd -> re-import & edit
./target/static-release/strata eval --strict \
  --out assets/v07_psd_adj_vmask_authored.png \
  --out ../demo_out/v07_psd_adj_vmask.psd \
  examples/v07_psd_adj_and_vmask.strata

./target/static-release/strata eval --strict \
  --out assets/v07_psd_adj_vmask_reimported.png \
  examples/v07_psd_adj_and_vmask_reimport.strata
```
