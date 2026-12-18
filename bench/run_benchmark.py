#!/usr/bin/env python3
"""
Automated Head-to-Head Benchmark Suite (`bench/run_benchmark.py`):
Evaluates Kalque (`Kalque-Pipe`) vs. Idiomatic Python `Pillow` (`PIL`)
across 6 canonical 2D compositing, retouching, matting & perspective tasks.
"""
import inspect
import json
import math
import re
import subprocess
import tempfile
import textwrap
import time
from pathlib import Path
from typing import Callable

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
KALQUE_BIN = ROOT / "target" / "static-release" / "kalque"
RESULTS_DIR = ROOT / "bench" / "results"


def approx_tokens(code: str) -> int:
    # Conservative lexical token estimator (~o200k split on words/operators/numbers)
    cleaned = re.sub(r"#.*", "", code)
    toks = re.findall(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+(?:\.[0-9]+)?|[^\sA-Za-z0-9_]", cleaned)
    return len(toks)


def function_body_source(fn: Callable[..., None]) -> str:
    lines = inspect.getsource(fn).splitlines()
    return textwrap.dedent("\n".join(lines[1:])).strip()


# ============================================================================
# 6 Canonical Pillow Baseline Functions (Direct Calls — No Dynamic `exec`)
# ============================================================================


def pillow_01_hero_banner(OUT_PNG: str, GREEN_IMG: str) -> None:
    img = Image.new("RGBA", (1200, 630), (9, 13, 22, 255))
    glow = Image.new("RGBA", (1200, 630), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    for p in [(640, 540), (760, 430), (880, 320), (1000, 230), (1120, 140)]:
        gd.ellipse((p[0]-140, p[1]-140, p[0]+140, p[1]+140), fill=(29, 78, 216, 95))
    glow = glow.filter(ImageFilter.GaussianBlur(36))
    img = Image.alpha_composite(img, glow)
    sh = Image.new("RGBA", (420, 420), (0, 0, 0, 0))
    sd = ImageDraw.Draw(sh)
    sd.ellipse((45, 61, 375, 391), fill=(0, 0, 0, 160))
    sh = sh.filter(ImageFilter.GaussianBlur(24))
    sd2 = ImageDraw.Draw(sh)
    sd2.ellipse((45, 45, 375, 375), fill=(30, 41, 59, 255), outline=(51, 65, 85, 255), width=5)
    img.alpha_composite(sh, (730, 105))
    d = ImageDraw.Draw(img)
    f_tag = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 16)
    f_h1 = ImageFont.truetype("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 52)
    f_sub = ImageFont.truetype("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 21)
    d.rounded_rectangle((48, 72, 198, 106), radius=17, fill=(56, 189, 248, 38), outline=(56, 189, 248, 255), width=2)
    d.text((66, 80), "PRO SERIES", font=f_tag, fill=(56, 189, 248, 255))
    d.multiline_text((48, 130), "无头图层合成，\n像素级可控。", font=f_h1, fill=(248, 250, 252, 255), spacing=14)
    d.text((48, 282), "纯 Rust 线性色彩与泊松无缝修复内核", font=f_sub, fill=(203, 213, 225, 255))
    img.save(OUT_PNG)


def pillow_02_card_grid_clipping(OUT_PNG: str, GREEN_IMG: str) -> None:
    img = Image.new("RGBA", (1200, 520), (8, 12, 23, 255))
    titles = ["Alpha Engine", "Clip Masking", "RLE PSD Export"]
    colors = [(56, 189, 248), (167, 139, 250), (52, 211, 153)]
    f_t = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 24)
    for i in range(3):
        card = Image.new("RGBA", (346, 360), (0, 0, 0, 0))
        mask = Image.new("L", (346, 360), 0)
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, 345, 359), radius=24, fill=255)
        body = Image.new("RGBA", (346, 360), (17, 24, 39, 255))
        bd = ImageDraw.Draw(body)
        c = colors[i]
        for y in range(170):
            t = y / 170.0
            r = int(c[0]*(1-t) + 15*t)
            g = int(c[1]*(1-t) + 23*t)
            b = int(c[2]*(1-t) + 42*t)
            bd.line([(0, y), (346, y)], fill=(r, g, b, 255))
        bd.text((24, 210), f"0{i+1} · {titles[i]}", font=f_t, fill=(248, 250, 252, 255))
        card.paste(body, (0, 0), mask)
        ImageDraw.Draw(card).rounded_rectangle((0, 0, 345, 359), radius=24, outline=(30, 41, 59, 255), width=2)
        img.alpha_composite(card, (48 + i * 379, 80))
    img.save(OUT_PNG)


def pillow_03_perspective_mockup(OUT_PNG: str, GREEN_IMG: str) -> None:
    img = Image.new("RGBA", (1000, 600), (7, 11, 20, 255))
    ui = Image.new("RGBA", (420, 280), (0, 0, 0, 0))
    ud = ImageDraw.Draw(ui)
    ud.rounded_rectangle((0, 0, 419, 279), radius=18, fill=(15, 23, 42, 255), outline=(56, 189, 248, 255), width=3)
    f1 = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 28)
    f2 = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 18)
    ud.text((32, 42), "3D Homography OK", font=f1, fill=(56, 189, 248, 255))
    ud.text((32, 92), "Subpixel Bilinear Quad", font=f2, fill=(203, 213, 225, 255))
    # Pillow requires manually solving 8x8 linear equations to pass PERSPECTIVE coeffs!
    import numpy as np
    dst = np.array([[460, 95], [910, 155], [875, 475], [430, 415]], dtype=float)
    src = np.array([[0, 0], [420, 0], [420, 280], [0, 280]], dtype=float)
    A, B = [], []
    for (x, y), (u, v) in zip(dst, src):
        A.append([x, y, 1, 0, 0, 0, -u*x, -u*y])
        A.append([0, 0, 0, x, y, 1, -v*x, -v*y])
        B.extend([u, v])
    coeffs = np.linalg.solve(np.array(A), np.array(B))
    warped = ui.transform((1000, 600), Image.Transform.PERSPECTIVE, coeffs, Image.Resampling.BICUBIC)
    img = Image.alpha_composite(img, warped)
    fh = ImageFont.truetype("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 44)
    ImageDraw.Draw(img).text((40, 270), "四点透视样机", font=fh, fill=(248, 250, 252, 255))
    img.save(OUT_PNG)


def pillow_04_chroma_key_composite(OUT_PNG: str, GREEN_IMG: str) -> None:
    import numpy as np
    bg = Image.new("RGBA", (800, 500), (15, 23, 42, 255))
    fg = Image.open(GREEN_IMG).convert("RGBA")
    arr = np.array(fg, dtype=np.float32) / 255.0
    r, g, b, a = arr[..., 0], arr[..., 1], arr[..., 2], arr[..., 3]
    dist = np.sqrt((r - 0.0)**2 + (g - 0.90)**2 + (b - 0.10)**2)
    alpha = np.clip((dist - 0.28) / 0.12, 0.0, 1.0)
    limit = np.maximum(r, b)
    g = np.where(g > limit, g - (g - limit) * 0.85, g)
    out = np.stack([r, g, b, a * alpha], axis=-1)
    cut = Image.fromarray((np.clip(out, 0, 1) * 255).astype(np.uint8), "RGBA")
    bg.alpha_composite(cut, (460, 110))
    fh = ImageFont.truetype("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 40)
    ImageDraw.Draw(bg).text((36, 225), "零绿边色度键抠像", font=fh, fill=(248, 250, 252, 255))
    bg.save(OUT_PNG)


def pillow_05_mandala_badge(OUT_PNG: str, GREEN_IMG: str) -> None:
    img = Image.new("RGBA", (720, 720), (9, 13, 22, 255))
    d = ImageDraw.Draw(img, "RGBA")
    cx, cy = 360, 360
    pts = [(360, 360), (405, 280), (440, 220), (405, 155), (360, 95)]
    for k in range(8):
        ang = k * (2 * math.pi / 8)
        ca, sa = math.cos(ang), math.sin(ang)
        rpts = []
        for px, py in pts:
            dx, dy = px - cx, py - cy
            rpts.append((cx + dx*ca - dy*sa, cy + dx*sa + dy*ca))
        d.line(rpts, fill=(56, 189, 248, 200), width=12, joint="curve")
    f = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 18)
    d.rounded_rectangle((255, 636, 465, 676), radius=20, fill=(56, 189, 248, 35), outline=(56, 189, 248, 255), width=2)
    d.text((273, 646), "SYMMETRY ENGINE", font=f, fill=(56, 189, 248, 255))
    img.save(OUT_PNG)


def pillow_06_svg_texture_brush_psd(OUT_PNG: str, GREEN_IMG: str) -> None:
    # Note: Pillow cannot natively rasterize SVG without external C cairosvg! Simulate polygon fallback:
    img = Image.new("RGBA", (960, 540), (11, 16, 32, 255))
    tip = Image.new("RGBA", (48, 48), (0, 0, 0, 0))
    ImageDraw.Draw(tip).polygon([(24,3),(30,17),(45,18),(33,28),(37,44),(24,36),(11,44),(15,28),(3,18),(18,17)], fill=(251,191,36,255))
    for i in range(18):
        u = i / 17.0
        x = int((1-u)**2 * 120 + 2*(1-u)*u * 460 + u**2 * 840)
        y = int((1-u)**2 * 420 + 2*(1-u)*u * 160 + u**2 * 360)
        img.alpha_composite(tip, (x - 24, y - 24))
    logo = tip.resize((92, 92), Image.Resampling.LANCZOS)
    img.alpha_composite(logo, (40, 40))
    fh = ImageFont.truetype("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 38)
    ImageDraw.Draw(img).text((152, 62), "SVG 矢量导入与纹理笔刷", font=fh, fill=(248, 250, 252, 255))
    img.save(OUT_PNG)


# ============================================================================
# 6 Canonical Benchmark Tasks (Pillow Baseline Function vs. Kalque-Pipe Script)
# ============================================================================

TASKS = [
    {
        "id": "01_hero_banner",
        "name": "Product Hero Banner (Heal + Smudge + Relational CJK)",
        "kalque": '''canvas(1200, 630, bg="#090d16", safe=48)
bg = layer(1200, 630, fill="#090d16")
  | stroke(spline([(640,540),(880,320),(1120,140)]), brush=brush(r=150,hard=0.1), color="#1d4ed899")
  | smudge(spline([(660,520),(900,300),(1100,160)]), brush=brush(r=90,hard=0.15), rate=0.8, flow=0.3, color="#38bdf8")
  | blur(12)
disc = ellipse(165, 165, fill="#1e293b") | stroke_out(5, color="#334155")
  | stroke(line((200,115),(206,120)), brush=brush(r=6,hard=0.9), color="#fff")
  | heal(at=(203,118), from=(155,118), r=14)
  | place(at=anchor("right_safe"), dx=-40) | shadow(blur=28, dy=16)
tag = badge_pill("PRO SERIES", size=16) | place(at=anchor("top_left_safe"), dy=24)
t = text("无头图层合成，\\n像素级可控。", size=52, weight=700, max_w=560) | below(tag, gap=24)
s = text("纯 Rust 线性色彩与泊松无缝修复内核", size=21, color="#cbd5e1") | below(t, gap=18)''',
        "pillow_fn": pillow_01_hero_banner,
    },
    {
        "id": "02_card_grid_clipping",
        "name": "3-Card Parametric Grid with Clipping Masks",
        "kalque": '''canvas(1200, 520, bg="#080c17", safe=48)
titles = ["Alpha Engine", "Clip Masking", "RLE PSD Export"]
colors = ["#38bdf8", "#a78bfa", "#34d399"]
def card(i, label, col) = (
  group([
    rect(346, 360, radius=24, fill="#111827", stroke="#1e293b", sw=2) | named("b") | place(0,0),
    gradient("linear", w=350, h=170, from=(0,0), to=(350,170), stops=[(0,col),(1,"#0f172a")]) | place(0,0) | clip_to("b"),
    text("0" + str(i+1) + " · " + label, size=24, weight=700) | place(24, 210)
  ], isolated=true) | place(48 + i * 379, 80) | shadow(blur=20, dy=10)
)
cards = [card(i, titles[i], colors[i]) for i in range(3)]''',
        "pillow_fn": pillow_02_card_grid_clipping,
    },
    {
        "id": "03_perspective_mockup",
        "name": "4-Point 3D Homography Screen Mockup",
        "kalque": '''canvas(1000, 600, bg="#070b14", safe=40)
screen = group([
  rect(420, 280, radius=18, fill="#0f172a", stroke="#38bdf8", sw=3) | place(0,0),
  text("3D Homography OK", size=28, weight=700, color="#38bdf8") | place(32, 42),
  text("Subpixel Bilinear Quad", size=18, color="#cbd5e1") | place(32, 92)
], isolated=true)
  | perspective([(460, 95), (910, 155), (875, 475), (430, 415)])
  | shadow(blur=28, dy=18)
h = text("四点透视样机", size=44, weight=700) | place(at=anchor("left_safe"))''',
        "pillow_fn": pillow_03_perspective_mockup,
    },
    {
        "id": "04_chroma_key_composite",
        "name": "Green-Screen Chroma-Key Matting & Despill",
        "kalque": '''canvas(800, 500, bg="#0f172a", safe=36)
fg = open(GREEN_IMG)
  | chroma_key(color="#00e61a", tol=0.22, soft=0.09, despill=0.85)
  | shrink(1.0)
  | place(at=anchor("right_safe"), dx=-40)
  | shadow(blur=24, dy=14)
label = text("零绿边色度键抠像", size=40, weight=700) | place(at=anchor("left_safe"))''',
        "pillow_fn": pillow_04_chroma_key_composite,
    },
    {
        "id": "05_mandala_badge",
        "name": "6-Fold Mandala Symmetry & Glass Card",
        "kalque": '''canvas(720, 720, bg="#090d16", safe=40)
art = layer(720, 720)
  | stroke(spline([(360,360),(440,220),(360,95)]), brush=brush(r=7,hard=0.45), color="#38bdf8cc", taper=(0.15,0.25), sym="mandala:8")
glow_ring = ellipse(180, 180, fill="#38bdf818") | place(at=anchor("center"))
cap = badge_pill("SYMMETRY ENGINE", size=18) | place(at=anchor("bottom_center_safe"))''',
        "pillow_fn": pillow_05_mandala_badge,
    },
    {
        "id": "06_svg_texture_brush_psd",
        "name": "SVG Vector Import + Tangent Texture Brush + RLE PSD",
        "kalque": '''canvas(960, 540, bg="#0b1020", safe=40)
_tip = brush_tex(SVG_STAR, r=18, spacing=0.42, follow=true, alpha_mask=true, jitter=0.04, seed=5)
trail = layer(960, 540)
  | stroke(spline([(120, 420), (460, 160), (840, 360)]), brush=_tip, color="#fbbf24", taper=(0.2, 0.2))
logo = open(SVG_STAR, w=92) | place(at=anchor("top_left_safe"))
t = text("SVG 矢量导入与纹理笔刷", size=38, weight=700) | beside(logo, gap=20, align="center")''',
        "pillow_fn": pillow_06_svg_texture_brush_psd,
    },
]


def main():
    RESULTS_DIR.mkdir(parents=True, exist_ok=True)
    green_img = str(ROOT / "examples" / "greenscreen_orb.jpg")
    svg_star = RESULTS_DIR / "bench_star.svg"
    svg_star.write_text(
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">'
        '<polygon points="16,2 20,11 30,12 22,19 24,29 16,24 8,29 10,19 2,12 12,11" fill="#fbbf24"/>'
        "</svg>",
        encoding="utf-8",
    )

    rows = []
    total_pil_toks = 0
    total_kalque_toks = 0

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        for task in TASKS:
            tid = task["id"]
            s_code = (
                task["kalque"]
                .replace("GREEN_IMG", f'"{green_img}"')
                .replace("SVG_STAR", f'"{svg_star}"')
            )
            pillow_fn = task["pillow_fn"]
            p_code = function_body_source(pillow_fn)

            s_toks = approx_tokens(task["kalque"])
            p_toks = approx_tokens(p_code)
            total_kalque_toks += s_toks
            total_pil_toks += p_toks

            # 1. Run Pillow baseline directly (no runtime exec)
            pil_png = tmp_dir / f"{tid}_pil.png"
            t0 = time.perf_counter()
            pillow_fn(str(pil_png), green_img)
            pil_ms = (time.perf_counter() - t0) * 1000.0

            # 2. Run Kalque native binary (PNG + RLE PSD + JSON lint)
            kalque_png = RESULTS_DIR / f"{tid}_kalque.png"
            kalque_psd = tmp_dir / f"{tid}.psd"
            t1 = time.perf_counter()
            proc = subprocess.run(
                [
                    str(KALQUE_BIN),
                    "eval",
                    "--strict",
                    "--json",
                    "--out",
                    str(kalque_png),
                    "--out",
                    str(kalque_psd),
                ],
                input=s_code,
                text=True,
                capture_output=True,
                check=True,
            )
            kalque_ms = (time.perf_counter() - t1) * 1000.0
            lint = json.loads(proc.stdout)
            psd_kb = round(kalque_psd.stat().st_size / 1024.0, 1)
            raw_equiv_kb = round(
                (lint["canvas_size"][0] * lint["canvas_size"][1] * 4 * (lint["visible_layers"] + 1)) / 1024.0,
                1,
            )

            rows.append(
                {
                    "id": tid,
                    "name": task["name"],
                    "pillow_tokens": p_toks,
                    "kalque_tokens": s_toks,
                    "token_reduction_x": round(p_toks / max(1, s_toks), 2),
                    "pillow_ms": round(pil_ms, 1),
                    "kalque_ms": round(kalque_ms, 1),
                    "ovf_pct": lint["max_overflow_pct"],
                    "warnings": len(lint["warnings"]),
                    "rle_psd_kb": psd_kb,
                    "psd_compression_x": round(raw_equiv_kb / max(1.0, psd_kb), 1),
                }
            )

    summary = {
        "binary_kb": round(KALQUE_BIN.stat().st_size / 1024.0, 1),
        "total_pillow_tokens": total_pil_toks,
        "total_kalque_tokens": total_kalque_toks,
        "mean_token_reduction_x": round(total_pil_toks / max(1, total_kalque_toks), 2),
        "strict_pass_rate": f"{sum(1 for r in rows if r['ovf_pct'] == 0.0 and r['warnings'] == 0)}/{len(rows)}",
        "tasks": rows,
    }
    (RESULTS_DIR / "benchmark_summary.json").write_text(
        json.dumps(summary, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    print(json.dumps(summary, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
