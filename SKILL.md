---
name: strata
description: Create, composite, retouch, paint/smudge, group, clip-mask, visually lint, and export multi-layer 2D graphics (.png, .jpg/.jpeg, layered .psd, .svg) in milliseconds using Strata v0.2 (a pure-Rust headless image compositor & brush engine built for AI agents).
---

# Strata v0.2 — Headless 2D Compositing & Brush Skill

Strata replaces 600 MB+ desktop GIMP / fragile Python Pillow coordinate math with a deterministic declarative pipe language (`Strata-Pipe` v0.2), `def` parametric macros, `[... for i in range(n)]` list comprehensions, `group([...])` Pass-Through/Isolated layer groups, non-destructive `clip_to(...)` clipping masks, linear-premultiplied RGBA compositing, `64x64` Copy-on-Write (`Arc<Tile64>`) brush/smudge/heal layers, and 6 automatic 2D visual invariants (`OVF`, `WCAG`, `OCC`, `CLIP`, `TEAR`, `SEAM`).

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
- `eval` — Transactional `Strata-Pipe` v0.2 evaluation (`strict: true` rolls back overflow failures), returning compact layer diffs + inline `image/png` or `image/jpeg` preview when `out` includes `.png`/`.jpg`. Pass `annotate: true` to overlay safe-zone guides, layer bounding boxes, and brush spines; pass `quality: 90` to control JPEG compression.
- `inspect` — Read-only visual lint report, per-layer audit, or on-demand topic spec (`blend | color | text | mask | group | paint | psd`).
- `tx` — Instant CoW snapshot state control (`checkpoint`, `rollback`, `undo`, `reset`).
- `export` — Export `.png`, `.jpg`/`.jpeg`, layered Adobe Photoshop `.psd` (`8BPS` with clipping flags), or `.svg`.

## 2. CLI Quickstart

```bash
strata spec
strata spec --topic group
strata spec --gbnf
strata eval --strict --quality 92 --out cards.png --out cards.jpg --out cards.psd examples/v02_grid_clipping.strata
strata eval --strict --out poster.png examples/hero_poster.strata
```
