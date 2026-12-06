# Strata v0.8.0 — Pure-Rust & Zero-Install `npx` WASM Headless 2D Compositor, PSD Adjustment Layers, Bezier Vector Masks & Layer Styles Engine

Strata rewrites headless GIMP's 2D layer compositing, multi-channel Adobe `.psd`/`.psb` layer, Adjustment Layer (`levl`/`curv`/`hue2`/`blnc`), Bezier Vector Mask (`vmsk`/`vsms` + `vscg`/`vstk`), and Layer Styles (`lrFX` + `lfx2`) import/export, selection/matting, 3D perspective & liquify transforms, non-destructive color grading, layer groups, clipping masks, typography layout, custom image/SVG/`.gbr` texture brushes, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.8, `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), a ~2.8 MB native binary, and a **~1.8 MB zero-dependency `npx` WASM distribution**.

## What's New in v0.8.0 (1:1 Complete GIMP `plug-ins/file-psd` Reproduction)

- **Type Tool & `EngineData` (`TySh` / `tySh` + `Txt2` + `parse_tdta`)**: Recursive PostScript/PDF-style `EngineData` (`tdta`) parser & encoder supporting UTF-16BE escaped strings, `FontSet`, multi-run `StyleRun` (`Font`, `FontSize`, `FauxBold`, `FauxItalic`, `Underline`, `Strikethrough`, `FillColor`), `ParagraphRun` justification, and 2×3 affine matrix `[xx, xy, yx, yy, tx, ty]` glyph reconstruction.
- **Smart Objects & Linked Layers (`plLd` / `SoLd` / `SoLE` + `lnkD` / `lnk2` / `lnk3` / `lnkE`)**: Unpacks embedded (`liFD`: PNG, JPEG, WebP, SVG, GBR, and **recursively nested `.psd`/`.psb`**) and external (`liFE` URI / relative path) assets and warps them onto 8-DOF `"nonAffineTransform"` / `"Trnf"` 4-corner perspective quads.
- **Complete Adjustment Suite & Compositing Flags**: Added `mixr` (RGB & Monochrome Channel Mixer), `expA` (Exposure), `phfl` (Photo Filter), `blwh` (Black & White), `clbl` (`Blend Clipped Elements as Group` `true` vs `false`), `knko` (Shallow/Deep Knockout), `lyid`, `lclr`, `lspf`, `fxrp`, and IBM PC Little-Endian `MIB8` (`ibm_pc_format = true`) decoding.
- **Complete Section 3 & Section 5 Parity**: Resolution `1005`, Alpha/Spot `DisplayInfo` `1007`/`1077` & `1053`, Quick Mask `1022`, Layer State/Selection `1024`/`1069`, Working/Saved/Clipping Paths `1025`/`2000..2999`, Guides `1032`, BGR `1033` vs RGB `1036` JPEG Thumbnails, ICC `1039`/`1041`, Indexed `1046`/`1047` transparent index, IPTC/Exif/XMP `1008`/`1028`/`1058`/`1060`, Layer Comps `1065`, and Section 5 white-backdrop merged transparency unblending (`(c + a - 1.0) / a`).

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
