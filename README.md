# Strata v0.9.0 — Pure-Rust 1:1 GIMP-Structured 2D Compositor, 64-Bit PSB Exporter, Pattern Engine & Non-Destructive PSD Layer Suite

Strata rewrites headless GIMP's 2D layer compositing, multi-channel Adobe `.psd` (`version = 1`) & **64-bit Large Document `.psb` (`version = 2`, up to `300,000 × 300,000` px)** import/export, **`Patt` / `Pat2` / `Pat3` VirtualMemoryArrayList patterns & `PtFl` Pattern Fill layers**, Adjustment Layers (`levl`/`curv`/`hue2`/`blnc`/`mixr`/`expA`/`phfl`/`blwh`), Bezier Vector Masks (`vmsk`/`vsms` + `vscg`/`vstk`), Type Tool (`TySh`/`Txt2`), Smart Objects (`SoLd`/`lnk2`), and Layer Styles (`lrFX` + `lfx2`) in pure Rust—organized **1:1 following GNOME GIMP's C source tree** (`app/core/`, `app/operations/layer_modes/`, `app/operations/`, `app/paint/`, `app/text/`, `plug_ins/common/`, `plug_ins/file_psd/`), paired with `Strata-Pipe` v0.9, `64×64` CoW tiles, 6 automatic visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`), a ~2.8 MB native binary, and a **~1.8 MB zero-dependency `npx` WASM distribution**.

## 1:1 GNOME GIMP Source Tree Mapping (`crates/strata-core/src/`)

To make `strata-core` immediately familiar to GNOME GIMP contributors, every subsystem is decomposed into small, single-responsibility modules (~60–920 lines) mirroring GIMP's exact directory and filename layout:

| GIMP C Path (`repos/gimp/`) | `strata-core/src/` Module | Responsibility |
| :--- | :--- | :--- |
| `app/core/gimpbuffer.c` | `app/core/gimpbuffer.rs` | `64×64` Copy-on-Write (`Arc<Tile64>`) `TileSurface` buffer |
| `app/core/gimpimage.c`, `gimpimage-guides.c`, `gimpimage-undo.c` | `app/core/gimpimage.rs` | `CanvasScene`, `SceneState`, resolution PPI, guides, `Patt` registry & CoW undo snapshots |
| `app/core/gimplayer.c` | `app/core/gimplayer.rs` | `Layer`, `LayerKind` (Raster, Shape, Text, Group, Adjustment), `bake_styles` |
| `app/core/gimpprojection.c`, `gimpgrouplayer.c` | `app/core/gimpprojection.rs` | Pass-Through (`pass`) & Isolated (`norm`) groups, `clbl` clipping chains, `knko` knockout |
| `app/core/gimpbezierdesc.c`, `gimpscanconvert.c` | `app/core/gimpbezierdesc.rs` | Cubic Bézier subpaths, boolean Pathfinder ops & 8× sub-pixel AA scanline rasterizer |
| `app/core/gimpbrush-load.c`, `gimpbrush-save.c` | `app/core/gimpbrush.rs` | GIMP `.gbr` v2 grayscale & RGBA brush codec |
| `app/core/gimppattern.c`, `gimpdrawable-bucket-fill.c` | `app/core/gimppattern.rs` | `PatternBitmap`, `PsdPattern`, `PsdPatternFillSpec` & periodic bilinear/MIP sampler |
| `app/core/gimpchannel-select.c` | `app/core/gimpchannel_select.rs` | Contiguous Magic Wand, Select by Color, YCbCr Chroma Key & morphological Grow/Shrink |
| `app/core/gimpdrawable-fill.c`, `gimpdrawable-gradient.c` | `app/core/gimpdrawable_fill.rs` | Analytic SDF rounded rectangles, ellipses & multi-stop gradients |
| `app/core/gimpdrawable-transform.c`, `gimp-transform-utils.c` | `app/core/gimpdrawable_transform.rs` | 8-DOF homography `perspective_warp`, Liquify `paint_warp`, Lanczos-3 & crop/flip/rotate |
| `app/core/gimpdrawable-filters.c` | `app/core/gimpdrawable_filters.rs` | Separable $O(N)$ Gaussian blur, Unsharp Mask, Vignette, Film Grain, Drop Shadow & Mask |
| `app/core/gimpimagefile.c` | `app/core/gimpimagefile.rs` | In-memory WASM VFS + auto-detecting PNG / JPEG / WebP / SVG (`resvg`) / GBR / PSD / PSB loader |
| `app/operations/layer-modes/gimp-layer-modes.c`, `gimpoperationnormal.c` | `app/operations/layer_modes/gimp_layer_modes.rs` | `BlendMode` routing (`RGB_LINEAR`, `RGB_PERCEPTUAL`, `CIE LAB`) & Porter-Duff compositing |
| `app/operations/layer-modes/gimpoperationlayermode-blend.c` | `app/operations/layer_modes/gimpoperationlayermode_blend.rs` | Exact GIMP 2.10/3.0 per-channel, HSV, HSL & Pegtop Soft Light blend math kernels |
| `app/operations/gimpoperationlevels.c` | `app/operations/gimpoperationlevels.rs` | `LevelsChannel`, `PsdLevelsSpec`, `apply_levels_full` |
| `app/operations/gimpoperationcurves.c`, `app/core/gimpcurve.c` | `app/operations/gimpoperationcurves.rs` | `PsdCurvesSpec`, monotone Fritsch-Carlson & GIMP 4-neighbor spline 1024-entry LUTs |
| `app/operations/gimpoperationhuesaturation.c` | `app/operations/gimpoperationhuesaturation.rs` | `PsdHueSatSpec`, 6-hextant angular feathering & Rec.709 `Colorize` |
| `app/operations/gimpoperationcolorbalance.c` | `app/operations/gimpoperationcolorbalance.rs` | `PsdColorBalanceSpec`, Shadows/Midtones/Highlights with HSL lightness preservation |
| `app/operations/gimpoperationpointfilter.c` | `app/operations/gimpoperationpointfilter.rs` | Channel Mixer, Exposure, Photo Filter, Black & White, Brightness/Contrast, Posterize, Threshold |
| `app/paint/gimppaintcore-stroke.c`, `gimpsymmetry.c` | `app/paint/gimppaintcore_stroke.rs` | Arc-length resampling, Catmull-Rom / Bézier / arc splines, contour tracing & Mandala symmetry |
| `app/paint/gimpbrushcore.c`, `gimppaintbrush.c` | `app/paint/gimpbrushcore.rs` | Parametric Gaussian hardness LUT & custom RGBA/SVG/`.gbr` texture brushes |
| `app/paint/gimpsmudge.c` | `app/paint/gimpsmudge.rs` | Stateful pickup-buffer wet smudge in straight linear RGBA |
| `app/paint/gimpheal.c`, `gimpclone.c` | `app/paint/gimpheal.rs` | 500-iteration adaptive-SOR Poisson Laplace seamless healing & Clone Stamp |
| `app/paint/gimpdodgeburn.c`, `gimpconvolve.c`, `gimperaser.c` | `app/paint/gimpdodgeburn.rs` | Perceptual Dodge/Burn, local Blur/Sharpen convolve & Eraser |
| `app/text/gimptextlayout.c`, `gimptextlayout-render.c` | `app/text/gimptextlayout.rs` | TrueType/OpenType CJK/Latin shaping (`ab_glyph`) & `badge_pill` |
| `app/text/gimptextlayer.c` | `app/text/gimptextlayer.rs` | `PsdTextLayerInfo` & 2×3 affine multi-run rich text rasterizer |
| `plug-ins/common/file-png.c`, `file-webp`, `file-svg.c` | `plug_ins/common/file_png_jpg_webp_svg.rs` | Lossless PNG / WebP, JPEG, SVG layout blueprint & extension export router |
| `plug-ins/file-psd/psd.h`, `psd.c` | `plug_ins/file_psd/psd.rs` | `PsdDocument`, `PsdColorMode`, `PsdLayerMeta` & public import entry points |
| `plug-ins/file-psd/psd-util.h`, `psd-util.c` | `plug_ins/file_psd/psd_util.rs`, `psd_descriptor.rs` | Big/Little-Endian `PsdCursor`, PSB 64-bit key table, PackBits RLE, `ActionDescriptor` & `tdta` |
| `plug-ins/file-psd/psd-image-res-load.c` | `plug_ins/file_psd/psd_image_res_load.rs` | Complete Section 3 Image Resources (`1005`..`2999`: Resolution, Guides, Paths, ICC, Comps) |
| `plug-ins/file-psd/psd-thumb-load.c` | `plug_ins/file_psd/psd_thumb_load.rs` | `1033` BGR-swapped & `1036` RGB JFIF thumbnail decoder |
| `plug-ins/file-psd/psd-layer-res-load.c` | `plug_ins/file_psd/psd_layer_res_*.rs`, `psd_lfx2_*.rs` | Adjustments, `vmsk`/`vscg`/`vstk`, `SoCo`/`GdFl`/`PtFl`, `Patt`/`Pat2`/`Pat3`, `TySh`, `SoLd`/`lnk2`, `lrFX` & `lfx2` |
| `plug-ins/file-psd/psd-load.c` | `plug_ins/file_psd/psd_load.rs`, `psd_layer_info_load.rs`, `psd_channel_load.rs` | Section 1–5 PSD/PSB hierarchical layer tree & 1/8/16/32-bit multi-channel pixel assembler |
| `plug-ins/file-psd/psd-export.c` | `plug_ins/file_psd/psd_export.rs` | Streaming PackBits RLE PSD (`version=1`) & **64-bit PSB (`version=2`)** exporter |

## What's New in v0.9.0 (64-Bit PSB Large Document Export + `Patt` & `PtFl` Pattern Engine + 1:1 GIMP Refactor)

- **64-Bit Large Document PSB (`version = 2`) Exporter (`plug_ins/file_psd/psd_export.rs`)**:
  - Exports `.psb` up to `300,000 × 300,000` px with `version = 2` header, 8-byte `u64` Layer & Mask Info / Layer Info / per-channel byte lengths, 4-byte `u32` PackBits RLE scanline byte-count tables, 8-byte `u64` lengths on PSB `_BIG_KEYS` tagged blocks, streaming scanline RLE merged composite encoding (avoiding $O(W \cdot H)$ planar allocation on >30,000 px canvases), and automatic PSD v1 $\rightarrow$ PSB v2 promotion above `30,000` px matching GIMP `psd-export.c`.
- **`Patt` / `Pat2` / `Pat3` VirtualMemoryArrayList & `PtFl` Pattern Fill Pipeline**:
  - Decodes & encodes Photoshop `Patt` / `Pat2` / `Pat3` pattern libraries (`VirtualMemoryArrayList` across Bitmap, Grayscale, Indexed, RGB, CMYK, Lab & Multichannel, 1/8/16/32-bit depths, Raw / PackBits RLE / zlib ZIP / ZIP-Prediction, plus slot `max_channels + 1` sheet transparency alpha).
  - Decodes, non-destructively renders (periodic bilinear above `50%` scale + multi-tap box area-averaging at $\le 50\%$ scale + integer anchor snapping at `100%` / `0°`), and exports `PtFl` Pattern Fill layers (`0×0` pixel rect + `fxrp` reference origin + optional `-2` user mask & `vmsk` vector mask), `lfx2` `patternFill` / `patternFillMulti` (`PatternOverlayStyle`), `FrFX` `Ptrn` pattern strokes, and `vscg` `PtFl` vector shape pattern fills.
  - Added `Strata-Pipe` v0.9 primitives: `define_pattern("name", tile, w=, h=, id=)`, `pattern_fill("name", scale=100, angle=0, phase=(0,0), align=true)`, `fx_pattern_overlay(...)`, and `fx_stroke(..., pattern=)`.

## Quickstart (`define_pattern`, `pattern_fill`, `.psb` Export, Native & `npx` WASM)

```bash
# 1. Run all workspace unit & integration tests (0 warnings) & build static release
cargo test --workspace --all-targets
cargo build --profile static-release --workspace

# 2. Build WASM & run live Node/MCP + PSB v2 + Patt/PtFl round-trip suite
npm run build:wasm
npm test
```
