---
name: strata
description: Create, composite, retouch, matte/chroma-key, perspective-warp, liquify, paint/smudge/stamp-texture, group, clip-mask, visually lint, and export multi-layer 2D graphics (.png, .webp, .jpg/.jpeg, PackBits RLE layered .psd, .svg, GIMP .gbr) in milliseconds using Strata v0.4 (pure-Rust & zero-install npx WASM headless image compositor & brush engine for AI agents).
---

# Strata v0.4 — Headless 2D Compositing, Texture Brush, WebP/SVG & WASM Skill

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow coordinate math with `Strata-Pipe` v0.4: `def` macros, `[... for i in range(n)]` comprehensions, `group([...])` layer groups, `clip_to(...)` clipping masks, studio `chroma_key` / `magic_wand` selection & alpha morphology (`grow`/`shrink`/`border`), 8-DOF 4-point `perspective` homography mockups, fold-free `warp` liquify brushes, wet/dry `smudge`, Laplace `heal`, custom image/SVG/`.gbr` texture brushes (`brush_tex`), native PNG/JPEG/WebP/SVG/GBR/PackBits-RLE-PSD I/O, and 6 automatic 2D visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`).

## 1. Zero-Install `npx` or Native MCP Server Setup (4 Tools, < 900 Tokens)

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

(Or point `"command"` directly to the native `strata-mcp` binary.)

Tools:
- `eval` — Transactional `Strata-Pipe` v0.4 evaluation (`strict: true` rolls back overflow failures), returning compact layer diffs + inline `image/png`, `image/webp`, or `image/jpeg` preview when `out` includes `.png`/`.webp`/`.jpg`.
- `inspect` — Read-only visual lint report, per-layer audit, or on-demand topic spec (`blend | color | select | warp | text | mask | group | paint | psd | io`).
- `tx` — Instant CoW snapshot state control (`checkpoint`, `rollback`, `undo`, `reset`).
- `export` — Export `.png`, `.webp`, `.jpg`/`.jpeg`, PackBits RLE compressed layered Adobe Photoshop `.psd` (`8BPS`), `.svg`, or GIMP v2 `.gbr` brush files.

## 2. CLI Quickstart

```bash
strata spec
strata spec --topic paint
npx @strata-gfx/strata eval --strict --out showcase.webp --out showcase.psd examples/v04_svg_webp_texbrush.strata
```
