---
name: kalque
description: Create, composite, paint/smudge/heal, matte/chroma-key, perspective-warp, visually lint, and import/export live-editable layered Adobe .psd & 64-bit Large Document .psb (up to 300,000x300,000 px), .png, .webp, .jpg, .svg, and GIMP .gbr graphics in milliseconds using Kalque (a ~2 MB pure-Rust 1:1 GIMP-structured headless 2D compositor & brush engine). Use whenever a task involves posters, banners, UI cards, editable PSD/PSB source delivery, CJK/Latin typography (TySh), non-destructive layer styles (lfx2), adjustment layers, Bezier vector masks (vmsk), pattern fills (PtFl), photo retouching, green-screen cutouts, 3D mockup perspective placement, or procedural oil/digital brushwork.
---

# Kalque — Headless 2D Compositing, Brushwork & Editable PSD/PSB Skill

Kalque is a lightweight pure-Rust headless 2D layer compositor, procedural/wet brush kernel, and full-fidelity Adobe `.psd` / 64-bit `.psb` engine (~2 MB native / WebAssembly) built for AI agents. It evaluates a deterministic declarative pipe language (`Kalque-Pipe`, `.kq`) in linear-light premultiplied RGBA with 1:1 GNOME GIMP math parity, $O(1)$ Copy-on-Write `64×64` tile snapshots, and zero GPU or display server required.

## 1. Choose Your Interface

### Option A — MCP Server (preferred for iterative design & painting)
Connect `kalque-mcp` (native binary) or `npx -y kalque mcp` (zero-install WASM via npm):
```json
{
  "mcpServers": {
    "kalque": {
      "command": "npx",
      "args": ["-y", "kalque", "mcp"]
    }
  }
}
```
Exposed tools (4 tools, Native = WASM parity):
- `eval` — Run transactional `Kalque-Pipe` code (`strict: true` by default auto-rolls back any syntax/runtime error or `OVF > 2.0%` canvas overflow) and return a compact ~95-token visual telemetry diff (`OVF`, `CLIP`, `TEAR`, `SEAM`, per-layer `[x,y w×h]`, `WCAG`, `OCC`, `FILL`, `FX`, and warnings). Pass `out: ["preview.png", "design.psd"]` (plus `annotate`, `quality`) to compose, receive inline base64 image previews (`.png`/`.jpg`/`.webp`), and export editable `.psd`/`.psb` in **1 turn**.
- `inspect` — Read scene or single-layer JSON audit telemetry without mutating state (`layer: "hero_title"`), query indexed host fonts (`topic: "fonts", filter: "cjk|serif"`), look up any single operator's exact signature (`op: "fx_stroke"`), or load progressive domain specs (`topic: "all"|"ops"|"fonts"|"blend"|"color"|"adj"|"vmask"|"select"|"warp"|"text"|"mask"|"group"|"paint"|"psd"|"io"|"fx"`).
- `tx` — Instant $O(1)$ Copy-on-Write (`Arc<Tile64>`) state control across layers and macros: `checkpoint`, `rollback`, `undo`, `reset`.
- `export` — Batch-export the current canvas session (`paths: ["poster.png", "poster.psd"]`, `quality`, `annotate: true` for diagnostic safe-zone & bounding-box overlays) to `.png`, `.webp`, `.jpg`/`.jpeg`, layered `.psd`, 64-bit `.psb`, `.svg` layout blueprint, or GIMP `.gbr` brush.

### Option B — CLI (single-shot Unix pipes & print preflight)
Use either the compiled native binary (`kalque`) or the cross-platform npm CLI (`npx -y kalque`):
```bash
kalque spec                                       # Print ~540-token core language reference
kalque spec --topic all                           # Print full 120-operator catalog
kalque spec --topic psd                           # Load domain spec: fonts|blend|color|adj|vmask|select|warp|text|mask|group|paint|psd|io|fx
kalque spec --gbnf                                # Print GBNF grammar for constrained decoding
kalque fonts cjk                                  # List indexed system & semantic CJK/Latin fonts
kalque lint --json script.kq                      # Deterministic JSON audit of all 6 visual invariants

kalque eval --strict \
  --out poster.png \
  --out poster.psd <<'EOF'
...Kalque-Pipe script...
EOF

# Native print preflight auditor (300-DPI mm sizing, bleed edge opacity, CMYK TIC <= 320%, gamut)
kalque-print script.kq
```

---

## 2. Token-Efficient Design & Painting Workflow

Minimize round-trips and token overhead by authoring structured, parametric `Kalque-Pipe` scripts rather than mutating one pixel op per turn:

1. **Batch layout & layer hierarchy into 1–2 `eval` calls.** Declare `canvas(w, h, bg=..., safe=48, ppi=300)` and `global_light(angle=125, alt=35)` upfront. Reuse repeated UI cards, badges, or grid cells via `def name(p1, p2=default) = expr` macros and `[expr for i in range(n)]` comprehensions. Prefix scratch brushes, masks, and pattern tiles with `_` (`_mixer = brush(...)`, `_mask = rect(...)`) so they stay local and never pollute the visible layer tree or exported `.psd`.
2. **Use relational layout anchors instead of manual pixel arithmetic.** Position root components with `place(at=anchor("top_left_safe"|"right_safe"|"center"), dx=, dy=)` and stack typography or cards with `below(ref, gap=20, align="left")`, `above(...)`, `beside(...)`, and `inside(card, pad=24)`. Relational placement adapts automatically when text wraps or font sizes change.
3. **Keep deliverables non-destructive for human handoff.** When producing `.psd` or 64-bit `.psb` files, organize sections into `group([...], isolated=false)` folders (`lsct`) with `color_tag(...)`, keep copy in live `text(...)` / `badge_pill(...)` layers (`TySh`), attach `fx_*` styles (`lfx2`) + `fill_opacity(...)` (`iOpa`) rather than baking pixels, and use `adj_*` adjustment layers (`| clip_to(target)`), `vmask([...])` Bézier vector masks, and `pattern_fill(...)` (`PtFl`).
4. **Skip routine checkpoints.** `eval` with `strict: true` (default) automatically snapshots before running, rolls back on errors or `OVF > 2.0%` overflow, and records an $O(1)$ undo step. Reserve `tx(action="checkpoint", tag="...")` for multi-turn exploratory brushwork or destructive filter experiments.
5. **Verify from the 6 visual invariants, then preview once.** Check `OVF=0.0%`, `WCAG=...(AAA|AA)`, `OCC`, `CLIP`, `TEAR`, and `SEAM` in the compact `eval` output. Pass `out: ["preview.png", "final.psd"]` to inspect the rendered result inline while writing the final layered source file in a single turn. Reassigning an existing variable (`title = ...`) updates that layer in place; remove retired layers with `del("name")`.

---

## 3. Kalque-Pipe Language Reference

- **Coordinates & Color:** Top-left origin `(0, 0)` in pixels (`+X` right, `+Y` down); compositing runs in linear-light premultiplied RGBA (plus perceptual sRGB and CIE 1976 D50 LAB blend spaces). Colors accept `"#rgb"`, `"#rgba"`, `"#rrggbb"`, `"#rrggbbaa"`, or `0..255` tuples `(r, g, b[, a])`.
- **Syntax & Persistence:** `name = expr | op | op` (multi-line `|` supported; `;` or newline separates statements; `#` starts a comment). Named layers, non-layer variables (numbers, strings, brushes, paths, vector subpaths), `def` macros, and `define_pattern` entries persist across MCP `eval` calls.
- **Parametric Helpers & Math:**
  - Local non-rendered helpers: `_tmp = ...` (excluded from canvas projection, lints, and `.psd`/`.psb` exports).
  - Macros & comprehensions: `def f(a, b=1) = expr` | `[expr for i in range(n)]` (`range(stop)`, `range(start, stop, step)`).
  - Math & strings: `+ - * / sin cos sqrt abs str` (string concatenation via `"item_" + str(i)`).
  - Layer removal: `del("layer_name")`.

### Top-Level Functions (46 Functions)
| Function | Notes |
|---|---|
| `canvas(w, h, bg="#0b1020", safe=48, ppi=300)` | Initialize canvas (up to `300,000×300,000` px; auto-promotes `.psb` above `30,000` px) |
| `global_light(angle=120, alt=30, visible=true)` | Shared lighting angle/altitude for `fx_shadow`, `fx_inner_shadow`, `fx_bevel` |
| `guide(pos, vertical=true)` | Add PSD ruler guide (`1032`) at pixel offset `pos` |
| `define_pattern("name", tile, w=, h=, id=)` | Register a `Patt` pattern from a layer, `group`, or image path |
| `import_psd("file.psd\|psb", resize_canvas=true, include_hidden=true, extra_channels=false)` | Import full `.psd`/`.psb` layer tree, `TySh` text, `lfx2` styles, adjustments, `vmsk`, `PtFl`, `SoLd` |
| `open("path.png\|jpg\|webp\|svg\|psd\|psb\|gbr", w=, h=, layer=, channel=)` | Load raster/SVG/brush/PSD asset (optional `layer=` or spot/alpha `channel=` extraction) |
| `layer(w, h, fill="#00000000")` | Blank or solid-filled `TileSurface` raster layer |
| `noise_layer(w=, h=, kind="perlin"\|"simplex"\|"worley"\|"turbulence"\|"rgb", scale=32, octaves=4, seed=1, tileable=false)` | Standalone multi-octave procedural noise / displacement map layer |
| `pattern_fill("pat", w=, h=, scale=100, angle=0, phase=(0,0), align=true, linked=true)` | Non-destructive PSD `PtFl` Pattern Fill layer |
| `group([l1, l2, ...], isolated=false)` | PSD layer folder (`lsct`); `isolated=false` = Pass-Through (`pass`), `true` = Isolated (`norm`) |
| `rect(w, h, radius=0, fill="#ffffff", stroke=, sw=0)` | 8× analytic SDF rounded rectangle with optional stroke |
| `ellipse(rx, ry=rx, fill="#ffffff")` | 8× analytic SDF ellipse / circle (`rx`, `ry` are radii) |
| `gradient("linear"\|"radial", w=, h=, from=(0,0), to=(w,h), stops=[(0,"#000"),(1,"#fff")])` | Smooth multi-stop linear or radial gradient layer |
| `text("str"\|[spans], font="cjk", size=32, weight=700, color="#ffffff", max_w=, line_h=1.2, align="left"\|"center"\|"right", italic=false, letter_spacing=0, vertical=false, path=)` | CJK/Latin shaping with `letter_spacing` (`Tracking`), East Asian vertical layout (`WritingDirection=2`), inline spans & curved path placement; exports live Adobe `TySh` |
| `span("str", font=, size=, weight=, color=, italic=, underline=, strike=, letter_spacing=)` \| `rich_text([span(...)], max_w=, line_h=, align=, vertical=)` | Multi-style inline spans inside a single live-editable `TySh` text layer |
| `text_path("str"\|[spans], path, font="cjk", size=32, color="#fff", letter_spacing=0, align="center", offset=0)` | 2× supersampled curved baseline typography along `arc`/`bezier`/`spline`/`line` |
| `badge_pill("str", bg="#1e293b", fg="#f8fafc", stroke=, size=16, pad=(14,6))` | Auto-measured rounded pill badge with centered label |
| `anchor("center"\|"top_left_safe"\|"top_right_safe"\|"bottom_left_safe"\|"bottom_right_safe"\|"left_safe"\|"right_safe"\|"top_safe"\|"bottom_safe")` | Safe-zone or canvas center anchor for `place(at=...)` |
| `brush(r=16, hard=0.5, spacing=0.10, aspect=1.0, angle=0, opacity=1.0, flow=1.0, jitter=0.0, seed=1)` | Procedural Gaussian-hardness brush tip |
| `brush_tex("tip.png\|svg\|webp\|gbr", r=24, spacing=0.22, angle=0, follow=true, alpha_mask=false, opacity=1.0, jitter=0.0, seed=1)` | Custom stamp/texture brush (`.gbr`/SVG/PNG/WebP) with tangent rotation (`follow=true`) |
| `dynamics("pressure"\|"calligraphy"\|"watercolor"\|"fade"\|"scatter", pressure_size=, velocity_size=, direction_angle=, color_stops=)` | GIMP Paint Dynamics matrix mapping pressure/velocity/direction/fade/random to size, opacity, angle, scatter & color gradient |
| `line(p0, p1)` \| `spline([p0, p1, ...], segs=16)` \| `bezier(p0, c1, c2, p3, segs=24)` \| `arc((cx,cy), r, a0, a1, segs=32)` \| `along_alpha(side="all"\|"top_left"\|"top"\|"bottom"\|"left"\|"right", offset=0)` | Parametric & alpha-contour stroke/smudge/warp paths |
| `adj_levels(...)` \| `adj_curves(...)` \| `adj_hsl(...)` \| `adj_color_balance(...)` \| `adj_channel_mixer(...)` \| `adj_exposure(...)` \| `adj_photo_filter(...)` \| `adj_black_white(...)` \| `adj_invert()` | 9 non-destructive Photoshop Adjustment Layers (`levl`, `curv`, `hue2`, `blnc`, `mixr`, `expA`, `phfl`, `blwh`, `nvrt`) |
| `vmask_ellipse(cx, cy, rx, ry=rx, op=)` \| `vmask_rect(x, y, w, h, radius=0, op=)` \| `vmask_bezier(knots, closed=true, op=)` | Cubic Bézier vector mask subpaths with Pathfinder `op="combine"\|"subtract"\|"intersect"\|"exclude"` |

### Pipe Operations (`layer | op(...)`, 74 Pipe Ops)
- **Relational Layout, Transforms & Warping:**
  - `place(x, y)` | `place(at=anchor("..."), dx=0, dy=0)` | `move(dx, dy)` (alias `translate`)
  - `below(ref, gap=16, align="left"|"center"|"right")` | `above(ref, gap=16, align=)` | `beside(ref, gap=16, align="top"|"center"|"bottom")` | `inside(ref, pad=20, align="center"|"top_left")`
  - `fit(w, h, mode="cover"|"contain")` | `resize(w=, h=, filter="lanczos"|"bilinear")` | `crop(x, y, w, h)` | `flip("x"|"y")` | `rot(deg)` (alias `rotate`)
  - `perspective([(x0,y0), (x1,y1), (x2,y2), (x3,y3)])` — exact 8-DOF homography mapping `[TL, TR, BR, BL]` onto 3D mockups.
  - `on_path(path, align="center", offset=0, baseline_shift=0)` — place live text glyphs or warp a layer along any parametric curve.
  - `warp(path, r=36, strength=0.5, mode="push"|"bloat"|"pinch"|"swirl")` — fold-free inverse-displacement Liquify sculpting.
- **Compositing & PSD Layer Metadata:**
  - `named("layer_id")` | `opacity(0..1)` | `fill_opacity(0..1)` (PSD `iOpa`: lowers interior fill while keeping `fx_*` styles at 100%).
  - `blend("normal"|"multiply"|"screen"|"overlay"|"soft_light"|"hard_light"|"dodge"|"burn"|"add"|"subtract"|"diff"|"exclusion"|"lch_hue"|"lch_chroma"|"lch_color"|"lch_lightness"|...)`
  - `clip_to(base_layer)` (non-destructive clipping mask, PSD `clipping=1`) | `clip_group(true|false)` (`clbl`) | `knockout("none"|"shallow"|"deep")` (`knko`) | `color_tag("none"|"red"|"orange"|"yellow"|"green"|"blue"|"violet"|"gray")` (`lclr`).
- **Selection, Line-Art Fill, Matting, Morphology & Masks:**
  - `lineart_fill((x,y), color="#38bdf8", max_gap=16, thresh=0.30, grow=2, ref=)` — GIMP smart gap-closing line-art bucket fill with under-stroke expansion.
  - `chroma_key(color="#00ff00", tol=0.20, soft=0.08, despill=0.80)` — YCbCr green/blue-screen extraction with color-spill suppression.
  - `wand_cut((x,y), tol=0.12, feather=0.0)` | `color_cut("#hex", tol=0.15, feather=0.0)` — contiguous or global background knockout.
  - `magic_wand((x,y), tol=0.12, aa=true)` | `select_color("#hex", tol=0.15, aa=true)` — generate reusable alpha mask layers.
  - `grow(px)` | `shrink(px)` | `border(px, color=)` — morphological fringe cleanup & outlines.
  - `mask(mask_layer, invert=false, feather=0.0)` (pixel alpha mask) | `vmask(subpath_or_list, invert=false, even_odd=false)` (8× supersampled PSD `vmsk` vector mask).
- **Non-Destructive PSD Layer Styles (`lfx2`):**
  - Stackable (`*Multi`): `fx_shadow(blur=16, dist=10, angle=120, spread=0, color="#000000aa", blend="multiply", global=true)` | `fx_inner_shadow(...)` | `fx_stroke(size=3, color=, pos="outside"|"inside"|"center", stops=, pattern=, pat_scale=100)` | `fx_color_overlay(color=, opacity=0.6, blend="normal")` | `fx_grad_overlay(stops=[(0,"#hex"),...], angle=90, kind="linear"|"radial"|"angle"|"reflected"|"diamond", opacity=1.0)` | `fx_pattern_overlay("pat", opacity=1.0, blend="normal", scale=100, angle=0, phase=(0,0))`
  - Single-slot: `fx_outer_glow(blur=16, spread=0.15, color=, blend="screen")` | `fx_inner_glow(blur=12, choke=0, color=, center=false, blend="screen")` | `fx_bevel(size=6, depth=120, soften=1, style="inner"|"outer"|"emboss"|"pillow", angle=120, altitude=30)` | `fx_satin(blur=14, dist=11, angle=19, color=, opacity=0.5, invert=true)` | `bake_styles()` (rasterize styles on demand).
- **Pixel Grading, Indexed Quantization, GEGL Filters & GIMP Paint Kernel:**
  - Grading & GEGL filters: `levels(black=0, gamma=1.0, white=255)` | `curves([(0,0),(255,255)])` | `color_balance(shadows=, midtones=, highlights=)` | `hsl(h, s, l)` | `temp(-100..100)` | `threshold(low=0.5, high=1.0, channel="value")` | `posterize(levels=4)` | `quantize(colors=16, dither="floyd_steinberg"|"bayer4"|"atkinson"|"none", palette=)` | `vignette(strength=0.4, radius=0.7)` | `grain(amount=0.02, seed=1)` | `noise(amount=0.15, kind="perlin", scale=24, seed=1)` | `blur(r)` | `sharpen(amount=1.0, radius=1.0)` | `median(r=2, percentile=0.5)` | `offset(dx, dy, wrap=true, half=false)` | `displace(map_layer, amount_x=20, amount_y=20, mode="cartesian"|"polar")` | `shadow(blur=24, dx=0, dy=12, color=)` | `stroke_out(w, color=)`
  - Paint & retouch: `stroke(path, brush=, color=, blend="normal", taper=(0,0), sym="none"|"mirror_x"|"mirror_y"|"tiling"|"mandala:8", dynamics=)` | `pencil(path, r=0.5, color=, pixel_perfect=true, sym=, dynamics=)` | `smudge(path, brush=, rate=0.75, flow=0.0, color=, merged=false, taper=(0,0), sym="none", dynamics=)` | `heal(at=(x,y), from=(sx,sy), r=16)` | `heal_line(path, offset=(dx,dy), r=12)` | `clone(path, offset=(dx,dy), brush=, aligned=true)` | `dodge(path, r=20, exposure=0.5, range="midtones"|"shadows"|"highlights")` | `burn(path, r=20, exposure=0.5, range=)` | `convolve(path, mode="blur"|"sharpen", r=12, rate=0.5)` | `erase(path, r=16, hard=0.5, opacity=1.0)`
- **On-Demand Introspection:** Call `inspect({ op: "<name>" })` for any operator's exact signature or `inspect({ topic: "<domain>" })` (`all|fonts|blend|color|adj|vmask|select|warp|text|mask|group|paint|psd|fx`).

---

## 4. Verified Recipes

### Editable Glassmorphism Promotional Poster (`.psd` + `.png` in One Call)
```python
canvas(1200, 630, bg="#070b14", safe=48, ppi=300)
global_light(angle=125, alt=35)

_tile = group([layer(24, 24, fill="#0b1222"), rect(2, 24, fill="#1e293b88"), rect(24, 2, fill="#1e293b88")])
define_pattern("Grid24", _tile, w=24, h=24)
bg_grid = pattern_fill("Grid24", scale=100) | opacity(0.55)

tag = badge_pill("KALQUE · EDITABLE PSD", bg="#0ea5e933", fg="#7dd3fc", stroke="#38bdf8", size=16, pad=(16, 8))
  | place(at=anchor("top_left_safe"), dy=20)

headline = text("无头图层合成，\n交付可编辑 PSD。", font="cjk", size=52, weight=700, color="#f8fafc", max_w=540, line_h=1.22)
  | below(tag, gap=24, align="left")
  | fx_outer_glow(blur=16, color="#38bdf844")

sub = text("64×64 CoW 瓦片 · 湿画笔涂抹 · 泊松修复 · TySh 文本与 lfx2 样式", font="cjk", size=20, weight=500, color="#cbd5e1", max_w=540)
  | below(headline, gap=18, align="left")

glass_card = rect(460, 380, radius=28, fill="#ffffff")
  | place(at=anchor("right_safe"))
  | fill_opacity(0.08)
  | fx_grad_overlay(stops=[(0.0, "#38bdf833"), (1.0, "#a855f722")], angle=130)
  | fx_stroke(size=2, pos="inside", stops=[(0.0, "#38bdf8"), (1.0, "#f472b6")])
  | fx_shadow(blur=28, dist=14, color="#020617cc")
  | color_tag("blue")

ring = layer(1200, 630, fill="#38bdf8")
  | vmask([
      vmask_ellipse(922, 315, 110, 110, op="combine"),
      vmask_ellipse(922, 315, 54, 54, op="subtract")
    ])
  | fx_bevel(size=7, depth=130, soften=2, style="inner")
  | fx_shadow(blur=18, dist=10, color="#020617aa")

ring_grade = adj_hsl(h=18, s=0.15) | clip_to(ring)
```
Export both preview and editable layered source together — MCP: `eval({ code, out: ["poster.png", "poster.psd"] })`, or CLI: `kalque eval --strict --out poster.png --out poster.psd poster.kq`.

### Wet Oil-Paint Smudge, Mandala Symmetry & Poisson Laplace Healing
```python
canvas(960, 540, bg="#090d16", safe=36)

_mixer = brush(r=85, hard=0.15, spacing=0.14)
_rim   = brush(r=6, hard=0.3, aspect=1.6, angle=30, spacing=0.2, jitter=0.03, seed=7)

backdrop = layer(960, 540, fill="#090d16")
  | stroke(spline([(180, 460), (480, 270), (790, 110)]), brush=brush(r=140, hard=0.08), color="#1d4ed899")
  | smudge(spline([(200, 440), (500, 260), (780, 130)]), brush=_mixer, rate=0.82, flow=0.30, color="#38bdf8", taper=(0.1, 0.35))
  | blur(10)

emblem = ellipse(160, 160, fill="#1e293b")
  | stroke(line((195, 110), (202, 115)), brush=brush(r=6, hard=0.9), color="#ffffff")
  | heal(at=(198, 112), from=(150, 112), r=16)
  | stroke(arc((160, 160), 108, -30, 30), brush=brush(r=4, hard=0.45), color="#38bdf877", taper=(0.25, 0.25), sym="mandala:6")
  | stroke(along_alpha(side="top_left", offset=-6), brush=_rim, color="#bae6fd66", blend="screen", taper=(0.2, 0.25))
  | place(at=anchor("center"))
  | fx_shadow(blur=28, dist=14, color="#000000aa")
```

### Green-Screen Chroma-Key Cutout & 8-DOF 3D Perspective Screen Mockup
```python
canvas(1200, 800, bg="#0f172a", safe=48)

screen_ui = rect(600, 400, radius=20, fill="#1e293b")
  | stroke_out(4, color="#38bdf8")
  | perspective([(140, 160), (680, 110), (710, 590), (115, 640)])
  | fx_shadow(blur=32, dist=18, color="#020617cc")

subject = open("examples/greenscreen_orb.jpg")
  | chroma_key(color="#00ff00", tol=0.22, soft=0.08, despill=0.85)
  | shrink(1)
  | place(at=anchor("right_safe"), dx=-40)

grade = adj_curves([(0, 0), (64, 56), (192, 212), (255, 255)])
```

### Bidirectional `.psd` / 64-Bit `.psb` Import & Non-Destructive Round-Trip
```python
import_psd("examples/demo_card.psd", resize_canvas=true)
accent_grade = adj_photo_filter(color="#38bdf8", density=0.18, preserve_lum=true)
badge_update = badge_pill("UPDATED IN KALQUE", bg="#10b98133", fg="#6ee7b7", stroke="#10b981", size=15)
  | place(at=anchor("top_right_safe"))
```

---

## 5. Troubleshooting & Best Practices

- **Preventing `OVF` strict rollbacks:** Always pass `max_w=` on multi-word `text(...)` layers so lines wrap inside the safe zone, and anchor root components via `anchor("top_left_safe")` / `anchor("right_safe")` / `anchor("center")` instead of `(0, 0)` canvas corners (`strict: true` rolls back when any non-background layer overflows the canvas by `> 2.0%`).
- **Passing `WCAG` text contrast checks:** Check `WCAG=<ratio>(AAA|AA|FAIL)` in the `eval` diff (`>= 4.5` required for normal text, `>= 3.0` for `size >= 24`, `>= 7.0` for `AAA`). Over busy backgrounds, place a dark/translucent card or gradient scrim behind text rather than leaving raw glyphs over high-variance pixels.
- **Glassmorphism (`fill_opacity` vs `opacity`):** Use `fill_opacity(0.08..0.45)` (PSD `iOpa`) rather than `opacity(...)` on glass cards so interior fill becomes translucent while `fx_stroke`, `fx_shadow`, `fx_bevel`, and `fx_inner_glow` stay crisp at full strength.
- **Portable CJK & custom fonts:** Prefer semantic aliases (`font="cjk"`, `"cjk-serif"`, `"cjk-kai"`, `"sans"`, `"serif"`, `"mono"`) for cross-platform portability, or inspect installed host faces first via `inspect({ topic: "fonts", filter: "cjk" })` / `kalque fonts cjk` to avoid `font_fallback` warnings.
- **Clean cutouts & seamless Laplace healing:** Chain `shrink(1)` after `chroma_key` or `wand_cut` to remove 1 px background fringe halos. For `heal(at=, from=, r=)`, pick a clean `from=` patch at least `2 * r` away from `at=` with matching local gradient so `SEAM` stays `< 0.18`.
- **Wet vs. dry `smudge` & fold-free `warp`:** Use `flow=0.0` for dry pixel blending (`rate=0.5..0.85`) and `flow=0.15..0.40` + `color="#hex"` for wet paint pickup/deposition. Keep Liquify `warp` `strength <= 0.7` relative to brush radius `r` so `TEAR=0`.
- **Verify operator signatures on demand:** Never guess unfamiliar kwargs — call `inspect({ op: "<name>" })` (or `kalque spec --topic <domain>`) for exact parameter names and defaults.
