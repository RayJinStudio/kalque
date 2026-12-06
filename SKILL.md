---
name: strata
description: Create, composite, retouch, matte/chroma-key, perspective-warp, liquify, paint/smudge, group, clip-mask, visually lint, and export multi-layer 2D graphics (.png, .jpg/.jpeg, layered .psd, .svg) in milliseconds using Strata v0.3 (a pure-Rust headless image compositor & brush engine built for AI agents).
---

# Strata v0.3 — Headless 2D Compositing, Matting & Perspective Skill

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow coordinate math with `Strata-Pipe` v0.3: `def` macros, `[... for i in range(n)]` comprehensions, `group([...])` layer groups, `clip_to(...)` clipping masks, studio `chroma_key` / `magic_wand` selection & alpha morphology (`grow`/`shrink`/`border`), 8-DOF 4-point `perspective` homography mockups, fold-free `warp` liquify brushes, wet/dry `smudge` & Laplace `heal`, and 6 automatic 2D visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`).

## 1. MCP Server Setup (4 Tools, < 850 Tokens)

```json
{
  "mcpServers": {
    "strata": {
      "command": "strata-mcp"
    }
  }
}
```

Tools:
- `eval` — Transactional `Strata-Pipe` v0.3 evaluation (`strict: true` rolls back overflow failures), returning compact layer diffs + inline `image/png` or `image/jpeg` preview when `out` includes `.png`/`.jpg`.
- `inspect` — Read-only visual lint report, per-layer audit, or on-demand topic spec (`blend | color | select | warp | text | mask | group | paint | psd`).
- `tx` — Instant CoW snapshot state control (`checkpoint`, `rollback`, `undo`, `reset`).
- `export` — Export `.png`, `.jpg`/`.jpeg`, layered Adobe Photoshop `.psd` (`8BPS` with clipping flags), or `.svg`.

## 2. CLI Quickstart

```bash
strata spec
strata spec --topic select
strata spec --topic warp
strata eval --strict --quality 92 --out mockup.png --out mockup.psd examples/v03_mockup_matting.strata
```
