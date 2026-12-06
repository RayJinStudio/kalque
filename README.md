# Strata v0.6.0 — Pure-Rust & Zero-Install `npx` WASM Headless 2D Compositor, PSD Layer Styles (`lrFX` + `lfx2`) & Multi-Channel PSD/PSB Engine

Strata rewrites headless GIMP's 2D layer compositing, multi-channel Adobe `.psd`/`.psb` layer & Layer Styles (`lrFX` + `lfx2`) import/export, selection/matting, 3D perspective & liquify transforms, non-destructive color grading, layer groups, clipping masks, typography layout, custom image/SVG/`.gbr` texture brushes, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.6, `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), a ~2.6 MB native binary, and a **~1.7 MB zero-dependency `npx` WASM distribution**.

## What's New in v0.6.0 (Complete PSD Layer Styles & ActionDescriptor Engine)

- **Binary Photoshop `ActionDescriptor` Parser & Serializer (`psd_fx.rs`)**:
  - Clean-room support for all PSD/PSB descriptor types (`Objc`, `GlbO`, `ObAr`, `VlLs`, `doub`, `UntF`, `UnFl`, `TEXT`, `enum`, `long`, `comp`, `bool`, `type`, `GlbC`, `alis`, `tdta`, `Pth `, `obj ` Action References) and all 5 descriptor color spaces (`RGBC`, `HSBC`, `CMYC`, `LbCl` CIE Lab, `Grsc`).
- **Dual-Generation PSD Layer Styles (`lrFX` Legacy + `lfx2`/`lfxs` Modern + CC `*Multi`)**:
  - Parses both Photoshop 5.0 legacy `lrFX` (`cmnS`, `dsdw`, `isdw`, `oglw`, `iglw`, `bevl`, `sofi` with Fixed 16.16 & `natcolor`) and Photoshop 6.0–CC `lfx2`/`lfxs` (including CC multi-instance lists: `dropShadowMulti`, `innerShadowMulti`, `frameFXMulti`, `solidFillMulti`, `gradientFillMulti`, plus `OrGl`, `IrGl`, `ebbl` Bevel & Emboss, and `ChFX` Satin), honoring `lfx2` precedence over `lrFX` (`psd-load.c`) and Image Resources `1037` (Global Lighting Angle), `1049` (Global Altitude), and `1042` (Effects Visible).
  - Supports `iOpa` non-destructive **Fill Opacity** (`fill_opacity(0..1)` scales interior pixels while keeping Layer Styles crisp), `SoCo` Solid Color Fill Layers, and `GdFl` Gradient Fill Layers (`0..4096` `Clrs` + `Trns` stops with midpoint skew).
- **Exact $O(W \cdot H)$ Euclidean Distance Transform Non-Destructive Renderer & Lossless `lfx2` Export**:
  - Felzenszwalb-Huttenlocher separable 2D EDT powers sub-pixel anti-aliased `Outside` / `Inside` / `Center` Strokes (solid or gradient), Drop/Inner Shadow spread & choke, Outer/Inner Glow (`SrcE` edge & `SrcC` center), Satin interference, and 3D Bevel & Emboss (`InnerBevel`, `OuterBevel`, `Emboss`, `PillowEmboss`).
  - `export.rs` writes `lfx2`, `iOpa`, `luni`, `lsct`, and `1037`/`1049`/`1042` back into `.psd` files so non-destructive Layer Styles round-trip across Photoshop, Photopea, GIMP, and Strata (`fx_shadow`, `fx_inner_shadow`, `fx_outer_glow`, `fx_inner_glow`, `fx_stroke`, `fx_color_overlay`, `fx_grad_overlay`, `fx_bevel`, `fx_satin`).

## Quickstart (`fx_*`, `import_psd`, Native & `npx` WASM)

```bash
# 1. Run workspace unit tests (GIMP math parity + CMYK/PSB + lrFX & lfx2 Multi round-trip tests)
cargo test --workspace --all-targets
cargo build --profile static-release --workspace

# 2. Build WASM & run live Node/MCP + PSD Layer Styles round-trip smoke suite
npm run build:wasm
npm test

# 3. Author non-destructive PSD Layer Styles -> export .psd -> re-import & edit in Strata
./target/static-release/strata eval --strict \
  --out assets/v06_psd_fx_authored.png \
  --out ../demo_out/v06_psd_fx_authored.psd \
  examples/v06_psd_layer_styles.strata

./target/static-release/strata eval --strict \
  --out assets/v06_psd_fx_reimported.png \
  examples/v06_psd_layer_styles_reimport.strata
```
