---
name: strata
description: Create, import/edit multi-channel .psd/.psb layer stacks, non-destructive PSD Adjustment Layers (levl/curv/hue2/blnc), Bezier Vector Masks (vmsk/vsms + vscg/vstk), and Layer Styles (lrFX & lfx2), composite, retouch, matte/chroma-key, perspective-warp, liquify, paint/smudge/stamp-texture, group, clip-mask, visually lint, and export 2D graphics (.png, .webp, .jpg/.jpeg, PackBits RLE layered .psd, .svg, GIMP .gbr) using Strata v0.8 (pure-Rust & zero-install npx WASM headless GIMP-parity engine).
---

# Strata v0.8 — Headless 2D Compositing, PSD Adjustment Layers, Bezier Vector Masks & Layer Styles Skill

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow scripts with `Strata-Pipe` v0.8:
- **Complete PSD/PSB Non-Destructive Pipeline (`psd.rs` + `psd_fx.rs` + `psd_adj_vec.rs`)**: Decodes & losslessly exports multi-channel PSD/PSB layer trees (`lsct` groups, `luni` Unicode, `clip_to`), Adjustment Layers (`levl`, `curv`, `hue2`/`hue `, `blnc`, `brit`, `nvrt`, `post`, `thrs`), Bezier Vector Masks & Vector Shapes (`vmsk`/`vsms` 26-byte `8.24` fixed-point paths with `Combine`/`Subtract`/`Intersect`/`Exclude` + `vscg`/`vstk`), Fill Layers (`SoCo`/`GdFl`), `iOpa` Fill Opacity, Global Light (`1037`/`1049`/`1042`), and `lrFX` + `lfx2`/`*Multi` Layer Styles.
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
