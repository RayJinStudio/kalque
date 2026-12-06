---
name: strata
description: Create, import/edit multi-channel .psd/.psb layer stacks and non-destructive PSD Layer Styles (lrFX & lfx2), composite, retouch, matte/chroma-key, perspective-warp, liquify, paint/smudge/stamp-texture, group, clip-mask, visually lint, and export 2D graphics (.png, .webp, .jpg/.jpeg, PackBits RLE layered .psd with lfx2 styles, .svg, GIMP .gbr) using Strata v0.6 (pure-Rust & zero-install npx WASM headless GIMP-parity engine).
---

# Strata v0.6 — Headless 2D Compositing, PSD Layer Styles (`lrFX` + `lfx2`) & Multi-Channel PSD/PSB Skill

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow scripts with `Strata-Pipe` v0.6:
- **Multi-Channel PSD/PSB & Non-Destructive Layer Styles (`psd.rs` + `psd_fx.rs`)**: Decodes PSD v1 & PSB v2 (`1`/`8`/`16`/`32`-bit; all 8 color modes; `Raw`/`RLE`/`ZIP`/`ZIP-Predictor`), `SoCo`/`GdFl` fill layers, `iOpa` Fill Opacity, Image Resources `1037`/`1049`/`1042` Global Light, legacy PS5 `lrFX`, and modern PS6–CC `lfx2`/`lfxs` (`ActionDescriptor` + `*Multi` stacks: Drop Shadow, Inner Shadow, Outer/Inner Glow, Bevel & Emboss, Satin, Color/Gradient Overlay, Inside/Center/Outside Stroke), and exports `lfx2` losslessly back to `.psd`.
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
