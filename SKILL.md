---
name: strata
description: Create, import/edit multi-channel .psd/.psb layer stacks, composite, retouch, matte/chroma-key, perspective-warp, liquify, paint/smudge/stamp-texture, group, clip-mask, visually lint, and export 2D graphics (.png, .webp, .jpg/.jpeg, PackBits RLE layered .psd, .svg, GIMP .gbr) using Strata v0.5 (pure-Rust & zero-install npx WASM headless GIMP-parity engine).
---

# Strata v0.5 — Headless 2D Compositing, Multi-Channel PSD/PSB Import & Brush Skill

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow scripts with `Strata-Pipe` v0.5:
- **Multi-Channel PSD/PSB Import (`import_psd` & `open(..., layer=, channel=)`)**: Decodes PSD v1 & PSB v2 (`1`/`8`/`16`/`32`-bit; `Bitmap`, `Grayscale`, `Indexed`, `RGB`, `CMYK`, `Lab`, `Duotone`, `Multichannel`; `Raw`, `PackBits RLE`, `ZIP`, `ZIP-Predictor`), preserving nested `lsct` layer groups, `luni` Unicode names, `clip_to` clipping masks, `-2` user layer masks, and spot channels.
- **1:1 GIMP Core Math Parity**: Per-mode blend spaces (`RGB_LINEAR`, `RGB_PERCEPTUAL`, `CIE LAB`), `CLIP_TO_BACKDROP` vs. `UNION`, oversampled pseudo-Gaussian brushes, straight-linear `smudge` (`no_erasing`), perceptual `R'G'B'A` SOR Laplace `heal`, `dodge`/`burn`, `convolve`, `color_balance`, 4-knot Bézier `curves`, `chroma_key`, 4-point `perspective`, and `warp` liquify.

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
