---
name: strata
description: Create, import/edit multi-channel .psd/.psb layer stacks, 64-bit Large Document .psb (up to 300,000x300,000 px), Patt/PtFl Pattern Fill layers, non-destructive PSD Adjustment Layers (levl/curv/hue2/blnc/mixr/expA/phfl/blwh), Bezier Vector Masks (vmsk/vsms + vscg/vstk), Type Tool (TySh), Smart Objects (SoLd/lnk2), and Layer Styles (lrFX & lfx2), composite, retouch, matte/chroma-key, perspective-warp, liquify, paint/smudge/stamp-texture, visually lint, and export 2D graphics (.png, .webp, .jpg/.jpeg, .psd, 64-bit .psb, .svg, GIMP .gbr) using Strata v0.9 (pure-Rust 1:1 GIMP-structured & zero-install npx WASM engine).
---

# Strata v0.9 — 1:1 GIMP-Structured Headless 2D Compositor, 64-Bit PSB Exporter & Pattern/Style Engine

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow scripts with `Strata-Pipe` v0.9:
- **64-Bit Large Document `.psb` (`version = 2`) & Layered `.psd` (`version = 1`) Pipeline (`plug_ins/file_psd/`)**: Exports & imports up to `300,000 × 300,000` px `.psb` files, `Patt`/`Pat2`/`Pat3` `VirtualMemoryArrayList` patterns, `PtFl` Pattern Fill layers (`define_pattern`, `pattern_fill`, `fx_pattern_overlay`, `fx_stroke(..., pattern=)`), Adjustment Layers (`levl`, `curv`, `hue2`, `blnc`, `mixr`, `expA`, `phfl`, `blwh`), Bezier Vector Masks (`vmsk`/`vsms` + `vscg`/`vstk`), `TySh`/`Txt2` Type Tool, `SoLd`/`lnk2` Smart Objects, `SoCo`/`GdFl` Fill Layers, `iOpa` Fill Opacity, and `lrFX` + `lfx2`/`*Multi` Layer Styles.
- **1:1 GIMP Source Tree & Math Parity (`app/core/`, `app/operations/`, `app/paint/`, `app/text/`, `plug_ins/file_psd/`)**: Mirrors GNOME GIMP's C codebase module-for-module with exact blend spaces (`RGB_LINEAR`, `RGB_PERCEPTUAL`, `CIE LAB`), `64×64` CoW `TileSurface`, oversampled pseudo-Gaussian brushes, straight-linear `smudge`, perceptual `R'G'B'A` SOR Laplace `heal`, `dodge`/`burn`, `convolve`, `chroma_key`, 8-DOF `perspective`, and `warp` liquify.

## MCP Server Setup (4 Tools, < 900 Tokens)

```json
{
  "mcpServers": {
    "strata": {
      "command": "npx",
      "args": ["-y", "@strata-gfx/strata", "mcp"]
    }
  }
}
```
