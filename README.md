# Strata v0.5.0 — Pure-Rust & Zero-Install `npx` WASM Headless 2D Compositor, Multi-Channel PSD/PSB Engine & Brush Kernel

Strata rewrites headless GIMP's 2D layer compositing, multi-channel Adobe `.psd`/`.psb` layer import & export, selection/matting, 3D perspective & liquify transforms, non-destructive color grading, layer groups, clipping masks, typography layout, custom image/SVG/`.gbr` texture brushes, wet/dry smudge accumulator, and Laplace seamless spot-healing workflow in pure Rust—replacing the 600 MB+ desktop GUI stack and 807 stateful PDB procedures with `Strata-Pipe` v0.5, `64x64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), a ~2.5 MB native binary, and a **1.7 MB zero-dependency `npx` WASM distribution**.

## What's New in v0.5.0 (GIMP `plug-ins/file-psd` Parity)

- **Multi-Channel PSD (`version = 1`) & PSB (`version = 2`) Layer Parser & Importer (`psd.rs`)**:
  - **All 8 `PSDColorMode`s**: `Bitmap (0)`, `Grayscale (1)`, `Indexed (2)` (planar 768-byte LUT), `RGB (3)`, `CMYK (4)` (Photoshop white-zero ink), `Multichannel (7)`, `Duotone (8)`, and `CIE L*a*b* (9)` (D50 PCS).
  - **All 4 Bit Depths & Tagged Layer Blocks**: `1`-bit, `8`-bit, `16`-bit (`Lr16` & inline), and `32`-bit IEEE-754 HDR float (`Lr32` & inline).
  - **All 4 Channel Compression Modes**: `Raw (0)`, `PackBits RLE (1)` (2-byte PSD & 4-byte PSB scanline tables), `ZIP (2)`, and `ZIP with Horizontal Predictor (3)` (8-bit delta, 16-bit big-endian delta, and GIMP's 4-way byte-shuffled `decode_32_bit_predictor`).
  - **Full Non-Destructive Layer Tree Reconstruction**: `luni` UTF-16BE Unicode layer names, nested `lsct`/`lsdk` section divider layer groups (`"pass"` Pass-Through vs. Isolated), `clipping = 1` (`clip_to`) clipping chains, `-2`/`-3` user layer masks (`mask_rect`, `relative_pos`, `def_color`, `disabled`, `invert`), and extra spot/alpha channels (`0x03EE` & `0x0415`).
  - **Upgraded Lossless PSD Exporter (`export.rs`)**: Writes `luni` UTF-16BE Unicode layer names and `lsct` section divider markers so nested groups and CJK/Unicode names round-trip across Photoshop, GIMP, and Strata.
- **1:1 Mathematical Parity with GNOME GIMP Core (`v0.4.1+`)**:
  - Per-mode `blend_space` (`RGB_LINEAR`, `RGB_PERCEPTUAL` sRGB, `CIE LAB`), Pegtop `SoftLight`, `CLIP_TO_BACKDROP` vs. `UNION` compositing, `gimpbrushgenerated.c` oversampled pseudo-Gaussian LUT, straight-linear alpha-weighted `smudge` with `no_erasing`, perceptual `R'G'B'A` Laplace `heal` with adaptive SOR, exact `dodge`/`burn` & `convolve` kernels, perceptual `color_balance` (`a=0.25, b=0.333, scale=0.7`), 4-point Bézier `curves`, and Chebyshev `L_inf` `magic_wand`.

## Quickstart (`import_psd`, Native & `npx` WASM)

```bash
# 1. Run workspace unit tests (including GIMP math parity & CMYK/PSB/ZIP-Pred/luni/lsct PSD tests)
cargo test --workspace --all-targets
cargo build --profile static-release --workspace

# 2. Build WASM & run live Node/MCP + PSD round-trip smoke suite
npm run build:wasm
npm test

# 3. Import an existing multi-layer .psd, edit layers non-destructively, and export WebP + RLE PSD
./target/static-release/strata eval --strict \
  --out assets/v04_showcase.png \
  --out ../demo_out/v04_showcase.psd \
  examples/v04_svg_webp_texbrush.strata

./target/static-release/strata eval --strict \
  --out assets/v05_psd_edited.png \
  examples/v05_psd_roundtrip.strata
```
