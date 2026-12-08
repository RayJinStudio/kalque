//! `kalque-lang`: Zero-dep `Kalque-Pipe` parser & evaluator with `def` macros, `[... for i in ...]` comprehensions, indexing, Layer Groups, and `clip_to`.

use kalque_core::filters::{
    apply_color_balance, apply_curves, apply_displace, apply_drop_shadow, apply_film_grain,
    apply_hsl, apply_levels_full, apply_mask, apply_median_blur, apply_offset, apply_outer_stroke,
    apply_posterize, apply_procedural_noise, apply_temperature, apply_threshold, apply_vignette,
    builtin_indexed_palette, crop_surface, fit_surface, flip_surface, gaussian_blur,
    quantize_indexed, render_procedural_noise_surface, resize_bilinear, rotate_surface,
    unsharp_mask, DisplaceMode, IndexedDitherMode, MedianNeighborhood, OffsetEdgeMode,
    ProceduralNoiseKind, ThresholdChannel,
};
use kalque_core::select::{
    apply_chroma_key, border_alpha, lineart_bucket_fill, magic_wand_mask, morph_alpha,
    select_by_color_mask, wand_cutout, LineArtDetectMode,
};
use kalque_core::warp::{paint_warp, perspective_warp, resize_lanczos3};
use kalque_core::paint::{
    extract_alpha_contours, paint_clone, paint_convolve_or_erase, paint_dodge_burn,
    paint_heal_line, paint_heal_spot, paint_pencil, paint_smudge_with_dynamics,
    paint_stroke_with_dynamics, paint_texture_stroke_with_dynamics, sample_arc, sample_catmull_rom,
    sample_cubic_bezier, BrushSpec, PaintTelemetry, SymmetryMode, TextureBrushSpec,
};
use kalque_core::shapes::{load_image_file_sized, render_ellipse, render_gradient, render_rounded_rect};
use std::borrow::Cow;
use std::sync::Arc;
use kalque_core::text::{
    format_font_catalog_for_agent, is_sfnt_extension, render_rich_text_block,
    render_text_along_path, warp_surface_along_path, TextAlign, TextSpanSpec,
};
use kalque_core::{
    DynamicsSource, FadeRepeat, PaintDynamicsSpec, PsdTextLayerInfo, PsdTextStyleRun,
};
use kalque_core::scene::composite_layer_list;
use kalque_core::{
    audit_scene, bezier_ellipse_subpath, import_psd_into_scene, load_psd_file,
    render_pattern_fill_surface, union_children_bbox, AdjustmentSpec, BevelKind, BevelStyle,
    BezierKnot, BezierSubpath, BlendMode, CanvasScene, ColorOverlayStyle, GlowStyle,
    GradientOverlayStyle, Layer, LayerKind, LayerStyles, LevelsChannel, PatternBitmap,
    PatternOverlayStyle, PremulRgba, PsdBlackWhiteSpec, PsdChannelMixerSpec, PsdColorBalanceSpec,
    PsdCurvesSpec, PsdExposureSpec, PsdGuide, PsdHueSatSpec, PsdLayerMeta, PsdLevelsSpec,
    PsdPattern, PsdPatternFillSpec, PsdPhotoFilterSpec, SatinStyle, SceneLintReport, ShadowStyle,
    Srgb8, StrokePosition, StrokeStyle, StyleFill, StyleGradKind, TileSurface, VectorPathOp,
};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SPEC_PIPE_GBNF: &str = include_str!("../../../grammar/kalque_pipe.gbnf");

/// Concise reference embedded directly into `eval` MCP tool description (covers all 120 built-in functions & pipe operators).
pub const SPEC_PIPE: &str = r##"Kalque-Pipe (top-left, linear-premul RGBA, px; scalars/macros/patterns/layers persist):
Canvas/Math: canvas(w,h,bg="#0b1020",safe=48,ppi=300) global_light(angle=120,alt=30,visible=true) guide(pos,vertical=true) define_pattern("name",tile,w=,h=,id=) import_psd("f.psd|psb",resize_canvas=true) del("name") def f(a,b=1)=expr [e for i in range(n)] sin(x) cos(x) sqrt(x) abs(x) str(x)
Sources/Text/Paths: open("p.png|jpg|webp|svg|psd|psb|gbr",w=,h=,layer=,channel=) layer(w,h,fill=) noise_layer(w=,h=,kind="perlin"|"simplex"|"worley"|"turbulence",scale=32,octaves=4,seed=1,tileable=false) pattern_fill("pat",w=,h=,scale=100,angle=0,phase=(0,0),align=true) group([l1,l2],isolated=false) rect(w,h,radius=0,fill=,stroke=,sw=0) ellipse(rx,ry,fill=) gradient("linear"|"radial",w=,h=,from=,to=,stops=) text("s"|[spans],font="cjk",size=32,weight=700,color="#fff",max_w=,line_h=1.2,align="left",italic=false,letter_spacing=0,vertical=false,path=) span("s",font=,size=,weight=,color=,italic=,underline=,strike=,letter_spacing=) rich_text([span(...)],max_w=,line_h=1.22,align="left",vertical=false) text_path("s"|[spans],path,font="cjk",size=32,color="#fff",letter_spacing=0,align="center",offset=0) badge_pill("s",bg=,fg=,stroke=,size=16,pad=(14,6)) anchor("center") brush(r=16,hard=0.5,spacing=0.1) brush_tex("tip.gbr",r=20) dynamics("pressure"|"calligraphy"|"watercolor"|"fade"|"scatter",pressure_size=,velocity_size=,direction_angle=,color_stops=) line(p0,p1) spline(pts) bezier(p0,c1,c2,p3) arc(c,r,a0,a1) along_alpha(side="all",offset=0)
PSD Adj/VMask: adj_levels(black=0,gamma=1,white=255,r=,g=,b=) adj_curves(pts=[(0,0),(255,255)],r=,g=,b=) adj_hsl(h=0,s=0,l=0,colorize=false,reds=,blues=...) adj_color_balance(shadows=,midtones=,highlights=) adj_channel_mixer(mono=false,r=,g=,b=) adj_exposure(exp=0,offset=0,gamma=1) adj_photo_filter(color=,density=0.25) adj_black_white() adj_invert() vmask_ellipse(cx,cy,rx,ry,op="combine"|"subtract") vmask_rect(x,y,w,h,radius=0,op=) vmask_bezier(knots,closed=true,op=)
Layout/Select (|): fit(w,h,mode="cover") resize(w=,h=,filter="lanczos") crop(x,y,w,h) rot(deg)|rotate(deg) flip("x"|"y") move(dx,dy)|translate(dx,dy) perspective([tl,tr,br,bl]) on_path(path,align="center",offset=0) place(at=anchor("top_left_safe"|"right_safe"|"center"),dx=0,dy=0) below(ref,gap=16,align="left")|above(...)|beside(...)|inside(ref,pad=20) named("id") opacity(a) fill_opacity(a) blend("normal"|"multiply"|"screen"|"overlay"|"soft_light"|"lch_color") clip_to(base) clip_group(true) knockout("none"|"shallow"|"deep") color_tag("red") mask(m,invert=false,feather=0) vmask([subpaths],invert=false,even_odd=false) chroma_key(color="#0f0",tol=0.2,soft=0.08,despill=0.8) wand_cut((x,y),tol=0.12) magic_wand((x,y),tol=0.12) select_color("#hex",tol=0.15) color_cut("#hex",tol=0.15) lineart_fill((x,y),color="#38bdf8",max_gap=16,thresh=0.3,grow=2,ref=) grow(px) shrink(px) border(px)
PSD Layer Styles (| non-destructive lfx2): fx_shadow(blur=16,dist=10,angle=120,spread=0,color=) fx_inner_shadow(blur=10,dist=5,angle=120,choke=0,color=) fx_outer_glow(blur=16,spread=0.15,color=) fx_inner_glow(blur=12,choke=0,color=,center=false) fx_stroke(size=3,color=,pos="outside"|"inside"|"center",stops=,pattern=) fx_color_overlay(color=,opacity=0.6,blend=) fx_grad_overlay(stops=[(0,"#hex"),...],angle=90,kind="linear"|"radial",opacity=1) fx_pattern_overlay("pat",opacity=1,blend="normal",scale=100,angle=0,phase=(0,0)) fx_bevel(size=6,depth=120,soften=1,style="inner"|"outer"|"emboss"|"pillow") fx_satin(blur=14,dist=11,angle=19,color=) bake_styles()
Filters/Paint (|): levels(b,g,w) curves([(0,0),(255,255)]) color_balance(shadows=,midtones=,highlights=) hsl(h,s,l) temp(k) threshold(low=0.5,high=1.0,channel="value") posterize(levels=4) quantize(colors=16,dither="floyd_steinberg"|"bayer4"|"atkinson"|"none",palette=) vignette(strength=0.4,radius=0.7) grain(amt=0.02,seed=1) noise(amt=0.15,kind="perlin",scale=24,seed=1) blur(r) sharpen(amt,r=1) median(r=2,percentile=0.5) offset(dx,dy,wrap=true,half=false) displace(map,amount_x=20,amount_y=20,mode="cartesian") shadow(blur=24,dx=0,dy=12,color=) stroke_out(w,color=) stroke(path,brush=,color=,blend="normal",taper=(0,0),sym="none",dynamics=) pencil(path,r=0.5,color=,pixel_perfect=true,sym="none",dynamics=) smudge(path,brush=,rate=0.75,flow=0,color=,dynamics=) warp(path,r=36,strength=0.5,mode="push"|"bloat"|"pinch"|"swirl") heal(at=,from=,r=16) heal_line(from=,to=,offset=,r=12) clone(path,offset=,brush=) dodge(path,r=20) burn(path,r=20) convolve(path,mode="blur",r=12) erase(path,r=16)
Topics (inspect): all ops fonts blend color adj vmask select warp text mask group paint psd io fx (or pass op="<name>")"##;

/// Complete 120-operator machine-readable catalog returned by `inspect(topic="all")` / `inspect(topic="ops")`.
pub const SPEC_ALL_CATALOG: &str = r##"Kalque-Pipe Complete Operator Catalog (120 Built-Ins = 46 Top-Level Functions + 74 Pipe Operators)

[1] Canvas, Document, Pattern Registry & Math Helpers (12 functions)
- canvas(w, h, bg="#0b1020", safe=48, ppi=300)
- global_light(angle=120, alt=30, visible=true)
- guide(pos, vertical=true)
- define_pattern("name", tile_layer_or_path, w=, h=, id=)
- import_psd("file.psd|psb", resize_canvas=true, include_hidden=true, extra_channels=false)
- del("layer_name")
- range(end) | range(start, end, step)
- sin(rad) | cos(rad) | sqrt(x) | abs(x) | str(val)

[2] Layer Sources, Procedural Noise, Shapes, Rich Typography & Brush/Dynamics/Path Builders (22 functions)
- open("path.png|jpg|webp|svg|psd|psb|gbr", w=, h=, layer=, channel=)
- layer(w, h, fill="#00000000")
- noise_layer(w=, h=, kind="perlin"|"simplex"|"worley"|"turbulence"|"rgb", scale=32, octaves=4, persistence=0.5, lacunarity=2.0, seed=1, low="#000000", high="#ffffff", tileable=false)
- pattern_fill("pat", w=, h=, scale=100, angle=0, phase=(0,0), align=true, linked=true)
- group([layer1, layer2, ...], isolated=false)
- rect(w, h, radius=0, fill="#ffffff", stroke=, sw=0)
- ellipse(rx, ry=rx, fill="#ffffff")
- gradient("linear"|"radial", w=, h=, from=(0,0), to=(w,h), stops=[(0,"#000"),(1,"#fff")])
- text("str"|[spans], font="cjk", size=32, weight=700, color="#ffffff", max_w=, line_h=1.2, align="left"|"center"|"right", italic=false, letter_spacing=0.0, vertical=false, underline=false, strike=false, path=)
- span("str", font="cjk", size=32, weight=700, color="#ffffff", italic=false, underline=false, strike=false, letter_spacing=0.0)
- rich_text([span1, span2, ...], max_w=, line_h=1.22, align="left"|"center"|"right", vertical=false)
- text_path("str"|[spans], path, font="cjk", size=32, weight=700, color="#ffffff", letter_spacing=0.0, align="center"|"left"|"right", offset=0.0, baseline_shift=0.0, italic=false)
- badge_pill("str", bg="#1e293b", fg="#f8fafc", stroke=, size=16, pad=(14,6))
- anchor("center"|"top_left_safe"|"top_right_safe"|"bottom_left_safe"|"bottom_right_safe"|"left_safe"|"right_safe"|"top_safe"|"bottom_safe")
- brush(r=16, hard=0.5, spacing=0.10, aspect=1.0, angle=0, opacity=1.0, flow=1.0, jitter=0.0, seed=1)
- brush_tex("tip.png|svg|webp|gbr", r=24, spacing=0.22, angle=0, follow=true, alpha_mask=false, opacity=1.0, jitter=0.0, seed=1)
- dynamics(preset="off"|"pressure"|"calligraphy"|"watercolor"|"fade"|"scatter", pressure_size=0.0, pressure_opacity=0.0, velocity_size=0.0, fade_size=0.0, fade_opacity=0.0, fade_px=200, direction_angle=false, random_size=0.0, random_angle=0.0, scatter=0.0, color_stops=, color_src="fade")
- line((x0,y0), (x1,y1))
- spline([(x0,y0), (x1,y1), ...], segs=16)
- bezier((x0,y0), (c1x,c1y), (c2x,c2y), (x3,y3), segs=24)
- arc((cx,cy), r, start_deg, end_deg, segs=32)
- along_alpha(side="all"|"top_left"|"top"|"bottom"|"left"|"right", offset=0.0)

[3] PSD Non-Destructive Adjustment Layers & Bezier Vector Subpaths (12 functions)
- adj_levels(black=0, gamma=1.0, white=255, out_black=0, out_white=255, r=, g=, b=)
- adj_curves(pts=[(0,0),(255,255)], r=, g=, b=)
- adj_hsl(h=0, s=0, l=0, colorize=false, reds=, yellows=, greens=, cyans=, blues=, magentas=)
- adj_color_balance(shadows=(0,0,0), midtones=(0,0,0), highlights=(0,0,0), preserve_lum=true)
- adj_channel_mixer(mono=false, r=(1,0,0,0), g=(0,1,0,0), b=(0,0,1,0), gray=(0.4,0.4,0.2,0))
- adj_exposure(exp=0.0, offset=0.0, gamma=1.0)
- adj_photo_filter(color="#ec8a00", density=0.25, preserve_lum=true)
- adj_black_white(reds=0.4, yellows=0.6, greens=0.4, cyans=0.6, blues=0.2, magentas=0.8, tint=)
- adj_invert()
- vmask_ellipse(cx, cy, rx, ry=rx, op="combine"|"subtract"|"intersect"|"exclude")
- vmask_rect(x, y, w, h, radius=0, op="combine"|"subtract"|"intersect"|"exclude")
- vmask_bezier([((in_x,in_y),(ax,ay),(out_x,out_y)), ...], closed=true, op="combine")

[4] Transform, Path Placement, Relative Layout & Layer Compositing Pipe Operators (24 pipe ops)
- move(dx, dy) | translate(dx, dy)
- place(x, y) | place(at=anchor("center"), dx=0, dy=0)
- below(ref_layer, gap=16, align="left"|"center"|"right")
- above(ref_layer, gap=16, align="left"|"center"|"right")
- beside(ref_layer, gap=16, align="top"|"center"|"bottom")
- inside(ref_layer, pad=20, align="center"|"top_left")
- fit(w, h, mode="cover"|"contain")
- resize(w=, h=, filter="lanczos"|"bilinear")
- crop(x, y, w, h)
- flip("x"|"y")
- rot(angle_deg) | rotate(angle_deg)
- perspective([(x0,y0), (x1,y1), (x2,y2), (x3,y3)])
- on_path(path, align="center"|"left"|"right", offset=0.0, baseline_shift=0.0)
- warp(path, r=36, strength=0.5, mode="push"|"bloat"|"pinch"|"swirl")
- named("layer_id")
- opacity(0.0..1.0)
- fill_opacity(0.0..1.0)
- blend("normal"|"multiply"|"screen"|"overlay"|"soft_light"|...)
- clip_to(base_layer)
- clip_group(blend_clipped_as_group=true)
- knockout("none"|"shallow"|"deep")
- color_tag("none"|"red"|"orange"|"yellow"|"green"|"blue"|"violet"|"gray")

[5] Selection, Line-Art Smart Fill, Matting, Morphology & Mask Pipe Operators (11 pipe ops)
- magic_wand((seed_x, seed_y), tol=0.12, aa=true)
- wand_cut((seed_x, seed_y), tol=0.12, feather=0.0)
- select_color("#hex", tol=0.15, aa=true)
- color_cut("#hex", tol=0.15, feather=0.0)
- chroma_key(color="#00ff00", tol=0.20, soft=0.08, despill=0.80)
- lineart_fill((seed_x, seed_y), color="#38bdf8", max_gap=16, thresh=0.30, grow=2, mode="auto"|"alpha"|"luma", ref=, merged=false, blend="normal")
- grow(radius_px)
- shrink(radius_px)
- border(width_px, color=)
- mask(mask_layer, invert=false, feather=0.0)
- vmask(subpath_or_list, invert=false, even_odd=false)

[6] PSD Non-Destructive Layer Styles `lfx2` Pipe Operators (11 pipe ops)
- fx_shadow(blur=16, dist=10, angle=120, spread=0.0, color="#000000aa", blend="multiply", global=true)
- fx_inner_shadow(blur=10, dist=5, angle=120, choke=0.0, color="#00000088", blend="multiply", global=true)
- fx_outer_glow(blur=16, spread=0.15, color="#38bdf8cc", blend="screen")
- fx_inner_glow(blur=12, choke=0.0, color="#ffffff88", center=false, blend="screen")
- fx_stroke(size=3, color="#fbbf24", pos="outside"|"inside"|"center", blend="normal", opacity=1.0, stops=, pattern=, pat_scale=100)
- fx_color_overlay(color="#ff3366", opacity=0.6, blend="normal")
- fx_grad_overlay(stops=[(0,"#38bdf8"),(1,"#a855f7")], angle=90, kind="linear"|"radial"|"angle"|"reflected"|"diamond", opacity=1.0, scale=100, reverse=false)
- fx_pattern_overlay("pat", opacity=1.0, blend="normal", scale=100, angle=0, phase=(0,0), align=true)
- fx_bevel(size=6, depth=120, soften=1, style="inner"|"outer"|"emboss"|"pillow", angle=120, altitude=30, global=true, hi_color="#ffffff", hi_opacity=0.75, sh_color="#000000", sh_opacity=0.75)
- fx_satin(blur=14, dist=11, angle=19, color="#00000066", opacity=0.5, blend="multiply", invert=true)
- bake_styles()

[7] Pixel Grading, Indexed Quantization, GEGL Spatial Filters & GIMP Paint Engine Pipe Operators (28 pipe ops)
- levels(black=0, gamma=1.0, white=255)
- curves([(0,0), (128,140), (255,255)])
- color_balance(shadows=(0,0,0), midtones=(0,0,0), highlights=(0,0,0))
- hsl(h=0, s=0, l=0)
- temp(shift=-100..100)
- threshold(low=0.5, high=1.0, channel="value"|"luminance"|"red"|"green"|"blue"|"alpha"|"rgb")
- posterize(levels=4, alpha=false)
- quantize(colors=16, dither="floyd_steinberg"|"fs_low_bleed"|"atkinson"|"bayer4"|"bayer8"|"none", palette=, amount=1.0, alpha_thresh=)
- vignette(strength=0.4, radius=0.7)
- grain(amount=0.02, seed=1)
- noise(amount=0.15, kind="perlin"|"simplex"|"worley"|"turbulence"|"rgb", scale=24.0, octaves=4, seed=1, mono=true, tileable=false)
- blur(radius_px)
- sharpen(amount=1.0, radius=1.0)
- median(r=2, percentile=0.5, shape="circle"|"square"|"diamond")
- offset(dx=0, dy=0, wrap=true, edge="wrap"|"transparent"|"color"|"clamp", fill="#00000000", half=false)
- displace(map_layer, amount_x=20.0, amount_y=20.0, mode="cartesian"|"polar", edge="clamp"|"wrap"|"transparent", center=0.5)
- shadow(blur=24, dx=0, dy=12, color="#00000088")
- stroke_out(width_px, color="#ffffff")
- stroke(path, brush=brush(r=12), color="#ffffffff", blend="normal", taper=(0,0), sym="none"|"mirror_x"|"mirror_y"|"tiling"|"mandala:8", dynamics=)
- pencil(path, brush=brush(r=0.5), color="#ffffffff", pixel_perfect=true, blend="normal", taper=(0,0), sym="none"|"tiling"|"mandala:8", dynamics=)
- smudge(path, brush=brush(r=16,hard=0.3), rate=0.75, flow=0.0, color=, merged=false, taper=(0,0), sym="none", dynamics=)
- heal(at=(x,y), from=(sx,sy), r=16)
- heal_line(path, offset=(dx,dy), r=12)
- clone(path, offset=(dx,dy), brush=brush(r=16), aligned=true)
- dodge(path, r=20, exposure=0.5, range="midtones"|"shadows"|"highlights")
- burn(path, r=20, exposure=0.5, range="midtones"|"shadows"|"highlights")
- convolve(path, mode="blur"|"sharpen", r=12, rate=0.5)
- erase(path, r=16, hard=0.5, opacity=1.0)"##;

/// Exact 100%-coverage per-operator signature hint (covers all 105 built-in functions & pipe operators).
pub fn op_usage_hint(name: &str) -> Option<&'static str> {
    match name {
        // [1] Canvas, Document & Math
        "canvas" => Some("canvas(w, h, bg=\"#0b1020\", safe=48, ppi=300)"),
        "global_light" => Some("global_light(angle=120, alt=30, visible=true)"),
        "guide" => Some("guide(pos_px, vertical=true)"),
        "define_pattern" => Some("define_pattern(\"checker\", tile_layer, w=, h=, id=)"),
        "import_psd" => Some("import_psd(\"design.psd|psb\", resize_canvas=true, include_hidden=true, extra_channels=false)"),
        "del" => Some("del(\"layer_name\")"),
        "range" => Some("range(end) or range(start, end, step)"),
        "sin" => Some("sin(angle_radians)"),
        "cos" => Some("cos(angle_radians)"),
        "sqrt" => Some("sqrt(non_negative_number)"),
        "abs" => Some("abs(number)"),
        "str" => Some("str(value)  # converts number/bool to string for \"prefix_\" + str(i)"),
        // [2] Layer Sources, Shapes, Typography, Dynamics & Paths
        "open" => Some("open(\"file.png|jpg|webp|svg|psd|psb|gbr\", w=, h=, layer=\"name\", channel=\"Spot 1\")"),
        "layer" => Some("layer(w, h, fill=\"#00000000\")"),
        "noise_layer" => Some("noise_layer(w=, h=, kind=\"perlin\"|\"simplex\"|\"worley\"|\"turbulence\"|\"rgb\", scale=32, octaves=4, persistence=0.5, lacunarity=2.0, seed=1, low=\"#000000\", high=\"#ffffff\", tileable=false)"),
        "pattern_fill" => Some("pattern_fill(\"checker\", w=, h=, scale=100, angle=0, phase=(0,0), align=true, linked=true)"),
        "group" => Some("group([layer1, layer2, ...], isolated=false)"),
        "rect" => Some("rect(w, h, radius=0, fill=\"#ffffff\", stroke=, sw=0)"),
        "ellipse" => Some("ellipse(rx, ry=rx, fill=\"#ffffff\")"),
        "gradient" => Some("gradient(\"linear\"|\"radial\", w=, h=, from=(0,0), to=(w,h), stops=[(0,\"#000\"),(1,\"#fff\")])"),
        "text" => Some("text(\"str\"|[spans], font=\"cjk\"|\"cjk-serif\"|\"cjk-kai\"|\"sans\"|\"serif\"|\"mono\"|\"<family>\", size=32, weight=700, color=\"#ffffff\", max_w=, line_h=1.2, align=\"left\"|\"center\"|\"right\", italic=false, letter_spacing=0.0, vertical=false, underline=false, strike=false, path=)"),
        "span" => Some("span(\"str\", font=\"cjk\", size=32, weight=700, color=\"#ffffff\", italic=false, underline=false, strike=false, letter_spacing=0.0)"),
        "rich_text" => Some("rich_text([span(\"A\", color=\"#38bdf8\", size=40), span(\"B\", color=\"#f8fafc\", underline=true)], max_w=, line_h=1.22, align=\"left\", vertical=false)"),
        "text_path" => Some("text_path(\"str\"|[spans], arc((300,300), 180, -150, -30), font=\"cjk\", size=32, weight=700, color=\"#ffffff\", letter_spacing=2.0, align=\"center\", offset=0.0, baseline_shift=0.0)"),
        "badge_pill" => Some("badge_pill(\"str\", bg=\"#1e293b\", fg=\"#f8fafc\", stroke=, size=16, pad=(14,6))"),
        "anchor" => Some("anchor(\"center\"|\"top_left_safe\"|\"top_right_safe\"|\"bottom_left_safe\"|\"bottom_right_safe\"|\"left_safe\"|\"right_safe\"|\"top_safe\"|\"bottom_safe\")"),
        "brush" => Some("brush(r=16, hard=0.5, spacing=0.10, aspect=1.0, angle=0, opacity=1.0, flow=1.0, jitter=0.0, seed=1)"),
        "brush_tex" => Some("brush_tex(\"tip.png|svg|webp|gbr\", r=24, spacing=0.22, angle=0, follow=true, alpha_mask=false, jitter=0.05, seed=1)"),
        "dynamics" => Some("dynamics(preset=\"pressure\"|\"calligraphy\"|\"watercolor\"|\"fade\"|\"scatter\", pressure_size=0.75, pressure_opacity=0.6, velocity_size=-0.4, fade_px=200, direction_angle=false, scatter=0.0, color_stops=[(0,\"#38bdf8\"),(1,\"#f472b6\")], color_src=\"fade\")"),
        "line" => Some("line((x0, y0), (x1, y1))"),
        "spline" => Some("spline([(x0, y0), (x1, y1), ...], segs=16)"),
        "bezier" => Some("bezier((x0, y0), (c1x, c1y), (c2x, c2y), (x3, y3), segs=24)"),
        "arc" => Some("arc((cx, cy), r, start_deg, end_deg, segs=32)"),
        "along_alpha" => Some("along_alpha(side=\"all\"|\"top_left\"|\"top\"|\"bottom\"|\"left\"|\"right\", offset=-2)"),
        // [3] PSD Adjustment Layers & Vector Subpaths
        "adj_levels" => Some("adj_levels(black=0, gamma=1.0, white=255, out_black=0, out_white=255, r=(b,g,w), g=, b=)"),
        "adj_curves" => Some("adj_curves(pts=[(0,0),(128,145),(255,255)], r=, g=, b=)"),
        "adj_hsl" => Some("adj_hsl(h=0, s=0.0, l=0.0, colorize=false, reds=(dh,ds,dl), yellows=, greens=, cyans=, blues=, magentas=)"),
        "adj_color_balance" => Some("adj_color_balance(shadows=(0,0,0), midtones=(0,0,0), highlights=(0,0,0), preserve_lum=true)"),
        "adj_channel_mixer" => Some("adj_channel_mixer(mono=false, r=(1,0,0,0), g=(0,1,0,0), b=(0,0,1,0), gray=(0.4,0.4,0.2,0))"),
        "adj_exposure" => Some("adj_exposure(exp=0.0, offset=0.0, gamma=1.0)"),
        "adj_photo_filter" => Some("adj_photo_filter(color=\"#ec8a00\", density=0.25, preserve_lum=true)"),
        "adj_black_white" => Some("adj_black_white(reds=0.4, yellows=0.6, greens=0.4, cyans=0.6, blues=0.2, magentas=0.8, tint=)"),
        "adj_invert" => Some("adj_invert()"),
        "vmask_ellipse" => Some("vmask_ellipse(cx, cy, rx, ry=rx, op=\"combine\"|\"subtract\"|\"intersect\"|\"exclude\")"),
        "vmask_rect" => Some("vmask_rect(x, y, w, h, radius=0, op=\"combine\"|\"subtract\"|\"intersect\"|\"exclude\")"),
        "vmask_bezier" => Some("vmask_bezier([((in_x,in_y),(ax,ay),(out_x,out_y)), ...], closed=true, op=\"combine\")"),
        // [4] Transform, Layout & Layer Compositing Pipe Ops
        "move" | "translate" => Some("layer | move(dx, dy)  # alias: translate(dx, dy)"),
        "place" => Some("layer | place(at=anchor(\"top_left_safe\"|\"right_safe\"|\"center\"), dx=0, dy=0) or place(x, y)"),
        "below" | "above" | "beside" => Some("layer | below(ref_layer, gap=16, align=\"left\"|\"center\"|\"right\")  # also above(...) / beside(...)"),
        "inside" => Some("layer | inside(ref_layer, pad=20, align=\"center\"|\"top_left\")"),
        "fit" => Some("layer | fit(w, h, mode=\"cover\"|\"contain\")"),
        "resize" => Some("layer | resize(w=, h=, filter=\"lanczos\"|\"bilinear\")"),
        "crop" => Some("layer | crop(x, y, w, h)"),
        "flip" => Some("layer | flip(\"x\"|\"y\")"),
        "rot" | "rotate" => Some("layer | rot(angle_deg)  # alias: rotate(angle_deg)"),
        "perspective" => Some("layer | perspective([(x0,y0), (x1,y1), (x2,y2), (x3,y3)])  # [TL, TR, BR, BL] canvas quad"),
        "on_path" => Some("text_or_layer | on_path(arc((300,300), 160, -150, -30), align=\"center\"|\"left\"|\"right\", offset=0.0, baseline_shift=0.0)"),
        "warp" => Some("layer | warp(spline([...]), r=40, strength=0.6, mode=\"push\"|\"bloat\"|\"pinch\"|\"swirl\")"),
        "named" => Some("layer | named(\"layer_id\")"),
        "opacity" => Some("layer | opacity(0.0..1.0)"),
        "fill_opacity" => Some("layer | fill_opacity(0.0..1.0)  # lowers interior fill (PSD iOpa) while keeping fx_* layer styles at full opacity"),
        "blend" => Some("layer | blend(\"normal\"|\"multiply\"|\"screen\"|\"overlay\"|\"soft_light\"|\"lch_color\"|...)"),
        "clip_to" => Some("layer | clip_to(base_layer)  # non-destructively clips alpha to base_layer (PSD clipping=1)"),
        "clip_group" => Some("layer | clip_group(true|false)  # PSD `clbl` Blend Clipped Layers as Group"),
        "knockout" => Some("layer | knockout(\"none\"|\"shallow\"|\"deep\")  # PSD `knko` Knockout"),
        "color_tag" => Some("layer | color_tag(\"none\"|\"red\"|\"orange\"|\"yellow\"|\"green\"|\"blue\"|\"violet\"|\"gray\")  # PSD `lclr`"),
        // [5] Selection, Matting & Masks
        "magic_wand" => Some("layer | magic_wand((seed_x, seed_y), tol=0.12, aa=true)  # outputs alpha mask"),
        "wand_cut" => Some("layer | wand_cut((seed_x, seed_y), tol=0.12, feather=1.0)  # removes contiguous background"),
        "select_color" => Some("layer | select_color(\"#hex\", tol=0.15, aa=true)  # outputs global color-match alpha mask"),
        "color_cut" => Some("layer | color_cut(\"#hex\", tol=0.15, feather=0.0)  # knocks out matching color globally"),
        "chroma_key" => Some("layer | chroma_key(color=\"#00ff00\", tol=0.20, soft=0.08, despill=0.8)"),
        "lineart_fill" => Some("layer | lineart_fill((seed_x, seed_y), color=\"#38bdf8\", max_gap=16, thresh=0.30, grow=2, mode=\"auto\"|\"alpha\"|\"luma\", ref=ink_layer, merged=false, blend=\"normal\")"),
        "grow" => Some("layer | grow(radius_px)"),
        "shrink" => Some("layer | shrink(radius_px)"),
        "border" => Some("layer | border(width_px, color=\"#ffffff\")"),
        "mask" => Some("layer | mask(mask_layer, invert=false, feather=0.0)"),
        "vmask" => Some("layer | vmask([vmask_rect(...), vmask_ellipse(..., op=\"subtract\")], invert=false, even_odd=false)"),
        // [6] PSD Non-Destructive Layer Styles (`lfx2`)
        "fx_shadow" => Some("layer | fx_shadow(blur=16, dist=10, angle=120, spread=0.1, color=\"#000000aa\", blend=\"multiply\", global=true)"),
        "fx_inner_shadow" => Some("layer | fx_inner_shadow(blur=10, dist=5, angle=120, choke=0.1, color=\"#00000088\", blend=\"multiply\")"),
        "fx_outer_glow" => Some("layer | fx_outer_glow(blur=18, spread=0.15, color=\"#38bdf8cc\", blend=\"screen\")"),
        "fx_inner_glow" => Some("layer | fx_inner_glow(blur=12, choke=0.05, color=\"#ffffff88\", center=false, blend=\"screen\")"),
        "fx_stroke" => Some("layer | fx_stroke(size=3, color=\"#fbbf24\", pos=\"outside\"|\"inside\"|\"center\", stops=, pattern=, pat_scale=100)"),
        "fx_color_overlay" => Some("layer | fx_color_overlay(color=\"#ff3366\", opacity=0.6, blend=\"overlay\")"),
        "fx_grad_overlay" => Some("layer | fx_grad_overlay(stops=[(0,\"#38bdf8\"),(1,\"#a855f7\")], angle=90, kind=\"linear\"|\"radial\", opacity=0.9)"),
        "fx_pattern_overlay" => Some("layer | fx_pattern_overlay(\"checker\", opacity=0.8, blend=\"overlay\", scale=100, angle=0, phase=(0,0))"),
        "fx_bevel" => Some("layer | fx_bevel(size=6, depth=120, soften=1, angle=120, altitude=30, style=\"inner\"|\"outer\"|\"emboss\"|\"pillow\")"),
        "fx_satin" => Some("layer | fx_satin(blur=14, dist=11, angle=19, color=\"#00000066\", opacity=0.5, invert=true)"),
        "bake_styles" => Some("layer | bake_styles()  # rasterizes non-destructive lfx2 styles & masks into pixels"),
        // [7] Pixel Filters, GEGL Spatial Ops & GIMP Paint Engine
        "levels" => Some("layer | levels(black=0, gamma=1.0, white=255)"),
        "curves" => Some("layer | curves([(0,0), (128,145), (255,255)])"),
        "color_balance" => Some("layer | color_balance(shadows=(cr,mg,yb), midtones=(0,0,0), highlights=(0,0,0))"),
        "hsl" => Some("layer | hsl(h=0, s=0.0, l=0.0)"),
        "temp" => Some("layer | temp(shift=-100..100)"),
        "threshold" => Some("layer | threshold(low=0.5, high=1.0, channel=\"value\"|\"luminance\"|\"red\"|\"green\"|\"blue\"|\"alpha\"|\"rgb\")"),
        "posterize" => Some("layer | posterize(levels=4, alpha=false)"),
        "quantize" => Some("layer | quantize(colors=16, dither=\"floyd_steinberg\"|\"fs_low_bleed\"|\"atkinson\"|\"bayer4\"|\"bayer8\"|\"none\", palette=\"pico8\"|\"gameboy\"|[\"#000\",\"#fff\"], amount=1.0, alpha_thresh=)"),
        "vignette" => Some("layer | vignette(strength=0.4, radius=0.7)"),
        "grain" => Some("layer | grain(amount=0.02, seed=1)"),
        "noise" => Some("layer | noise(amount=0.15, kind=\"perlin\"|\"simplex\"|\"worley\"|\"turbulence\"|\"rgb\", scale=24.0, octaves=4, seed=1, mono=true, tileable=false)"),
        "blur" => Some("layer | blur(radius_px)"),
        "sharpen" => Some("layer | sharpen(amount=1.0, radius=1.0)"),
        "median" => Some("layer | median(r=2, percentile=0.5, shape=\"circle\"|\"square\"|\"diamond\")"),
        "offset" => Some("layer | offset(dx=0, dy=0, wrap=true, edge=\"wrap\"|\"transparent\"|\"color\"|\"clamp\", fill=\"#00000000\", half=false)"),
        "displace" => Some("layer | displace(map_layer, amount_x=20.0, amount_y=20.0, mode=\"cartesian\"|\"polar\", edge=\"clamp\"|\"wrap\"|\"transparent\", center=0.5)"),
        "shadow" => Some("layer | shadow(blur=24, dx=0, dy=12, color=\"#00000088\")"),
        "stroke_out" => Some("layer | stroke_out(width_px, color=\"#ffffff\")"),
        "stroke" => Some("layer | stroke(path, brush=brush(r=12), color=\"#ffffffff\", blend=\"normal\", taper=(0.1,0.2), sym=\"none\"|\"mirror_x\"|\"tiling\"|\"mandala:8\", dynamics=)"),
        "pencil" => Some("layer | pencil(path, brush=brush(r=0.5), color=\"#ffffffff\", pixel_perfect=true, blend=\"normal\", taper=(0,0), sym=\"none\"|\"tiling\"|\"mandala:8\", dynamics=)"),
        "smudge" => Some("layer | smudge(path, brush=brush(r=16,hard=0.3), rate=0.75, flow=0.0, color=\"#hex\", merged=false, taper=(0.1,0.3), sym=\"none\", dynamics=)"),
        "heal" => Some("layer | heal(at=(x, y), from=(src_x, src_y), r=16)"),
        "heal_line" => Some("layer | heal_line(path, offset=(dx, dy), r=12)"),
        "clone" => Some("layer | clone(path, offset=(dx, dy), brush=brush(r=16), aligned=true)"),
        "dodge" | "burn" => Some("layer | dodge(path, r=20, exposure=0.5, range=\"midtones\"|\"shadows\"|\"highlights\")  # or burn(...)"),
        "convolve" => Some("layer | convolve(path, mode=\"blur\"|\"sharpen\", r=12, rate=0.5)"),
        "erase" => Some("layer | erase(path, r=16, hard=0.5, opacity=1.0)"),
        _ => None,
    }
}

pub fn spec_topic(topic: &str) -> Result<Cow<'static, str>, String> {
    let key = topic.trim();
    let low = key.to_ascii_lowercase();
    if low == "fonts" || low == "font" {
        return Ok(Cow::Owned(format_font_catalog_for_agent(None)));
    }
    if let Some(flt) = key
        .strip_prefix("fonts:")
        .or_else(|| key.strip_prefix("font:"))
        .or_else(|| key.strip_prefix("FONTS:"))
    {
        return Ok(Cow::Owned(format_font_catalog_for_agent(Some(flt))));
    }
    match low.as_str() {
        "all" | "ops" | "catalog" => Ok(Cow::Borrowed(SPEC_ALL_CATALOG)),
        "blend" => Ok(Cow::Borrowed("Blend topic (GIMP parity):\n- RGB_LINEAR blend_space: normal (UNION), multiply, add, subtract, divide, darken, lighten (CLIP_TO_BACKDROP on layers).\n- RGB_PERCEPTUAL (sRGB) blend_space: screen, overlay, soft_light (Pegtop), hard_light, dodge, burn, diff, exclusion, grain_extract, grain_merge, vivid_light, pin_light, linear_light, linear_burn, hard_mix, hsv_hue, hsv_saturation, hsl_color, hsv_value.\n- CIE 1976 LAB (D50) blend_space: lch_hue, lch_chroma, lch_color, lch_lightness.")),
        "color" => Ok(Cow::Borrowed("Color & GEGL Filters topic (destructive per-layer grading; for non-destructive PSD adjustment layers see topic=\"adj\"):\n- `levels(black=0..255, gamma=0.1..5.0, white=0..255)` | `curves([(in,out),...])` | `color_balance(...)` | `hsl(h, s, l)` | `temp(k)`\n- `threshold(low=0.5, high=1.0, channel=\"value\"|\"luminance\"|\"alpha\")` | `posterize(levels=4)` | `quantize(colors=16, dither=\"floyd_steinberg\"|\"bayer4\"|\"atkinson\"|\"none\", palette=\"pico8\"|\"gameboy\"|[...])`\n- `noise_layer(w=, h=, kind=\"perlin\"|\"simplex\"|\"worley\"|\"turbulence\", scale=32, tileable=true)` | `layer | noise(amount=0.15, kind=\"perlin\", scale=24)`\n- `median(r=2, percentile=0.5)` | `offset(dx, dy, wrap=true, half=false)` | `displace(map_layer, amount_x=20, amount_y=20, mode=\"cartesian\"|\"polar\")` | `vignette(...)` | `grain(...)`.")),
        "adj" | "adjustments" => Ok(Cow::Borrowed("PSD Non-Destructive Adjustment Layers topic (`levl`/`curv`/`hue2`/`blnc`/`mixr`/`expA`/`phfl`/`blwh`/`nvrt`):\n- `adj_levels(black=0, gamma=1.0, white=255, out_black=0, out_white=255, r=(b,g,w), g=, b=)`\n- `adj_curves(pts=[(0,0),(128,145),(255,255)], r=, g=, b=)`\n- `adj_hsl(h=0, s=0, l=0, colorize=false, reds=(dh,ds,dl), yellows=, greens=, cyans=, blues=, magentas=)`\n- `adj_color_balance(shadows=(0,0,0), midtones=(0,0,0), highlights=(0,0,0), preserve_lum=true)`\n- `adj_channel_mixer(mono=false, r=(1,0,0,0), g=(0,1,0,0), b=(0,0,1,0), gray=(0.4,0.4,0.2,0))`\n- `adj_exposure(exp=0.0, offset=0.0, gamma=1.0)` | `adj_photo_filter(color=\"#ec8a00\", density=0.25)` | `adj_black_white(...)` | `adj_invert()`\n- Scope with `| clip_to(base_layer)`, `| mask(m)`, `| vmask(...)`, or place inside `group([...], isolated=true)`.")),
        "vmask" | "vector" => Ok(Cow::Borrowed("Bezier Vector Masks (`vmsk`/`vsms`) & Compositing Flags topic:\n- Builders: `vmask_ellipse(cx, cy, rx, ry, op=\"combine\"|\"subtract\"|\"intersect\"|\"exclude\")`, `vmask_rect(x, y, w, h, radius=0, op=)`, `vmask_bezier([((ix,iy),(ax,ay),(ox,oy)), ...], closed=true, op=)`.\n- Attach to any raster, fill, shape, or adjustment layer: `layer | vmask([sp1, sp2], invert=false, even_odd=false)` (saved as 26-byte 8.24 fixed-point PSD `vmsk` records).\n- Advanced PSD compositing flags: `layer | clip_group(true|false)` (`clbl`), `layer | knockout(\"none\"|\"shallow\"|\"deep\")` (`knko`), `layer | color_tag(\"red\")` (`lclr`).")),
        "text" => Ok(Cow::Borrowed("Text, Inline Spans, Vertical CJK, Text-on-Path & GIMP Font Factory topic:\n- `text(\"str\"|[spans], font=\"cjk\", size=32, weight=700, color=\"#fff\", max_w=520, line_h=1.2, align=\"left\"|\"center\"|\"right\", italic=false, letter_spacing=0.0, vertical=false, underline=false, strike=false, path=)`\n- Multi-style inline spans (exports single multi-run Adobe `TySh` PSD layer!): `rich_text([span(\"NEW \", color=\"#38bdf8\", size=36, letter_spacing=3), span(\"Kalque\", color=\"#fff\", underline=true)], max_w=520)`\n- Vertical East Asian layout (`WritingDirection=2`): `text(\"竖排排版，标点自动旋转（测试）\", vertical=true, letter_spacing=4, line_h=1.35)`\n- Text along Bezier/Arc/Spline path: `text_path(\"CURVED BADGE TEXT\", arc((300,300), 140, -150, -30), size=24, letter_spacing=3, align=\"center\")` or `text(...) | on_path(path, align=\"center\", offset=0)`\n- `badge_pill(str, bg=, fg=, stroke=, size=16, pad=(14,6))` | Query fonts via `inspect(topic=\"fonts\", filter=\"...\")`.")),
        "mask" => Ok(Cow::Borrowed("Mask & Clipping topic:\n1. Alpha mask: `_m = rect(w,h,radius=24)` -> `layer | mask(_m, invert=false, feather=8)`\n2. Vector mask: `layer | vmask(vmask_rect(16, 16, 200, 120, radius=20))`\n3. Non-destructive Clipping Mask: `photo | clip_to(card_bg)` constrains `photo` strictly to `card_bg` alpha silhouette while preserving `card_bg` below (saved with PSD clipping byte=1).")),
        "group" => Ok(Cow::Borrowed("Group & Macro topic:\n- `card = group([bg, photo | clip_to(bg), label], isolated=false) | move(dx, dy) | shadow(...)`\n- `isolated=false` (default when opacity=1 & blend=normal): Pass-Through group; `isolated=true`: composites children in isolated buffer first.\n- Macros & Comprehensions: `def make_card(i, title=\"Card\") = group([...]) | move(i * 340, 0)` then `cards = [make_card(i, labels[i]) for i in range(3)]`.")),
        "paint" => Ok(Cow::Borrowed("Paint, Pixel-Art Pencil, Line-Art Fill & Brush Dynamics topic:\n- Brush & Dynamics: `brush(...)`, `brush_tex(...)`, `dynamics(\"pressure\"|\"calligraphy\"|\"watercolor\"|\"fade\"|\"scatter\", pressure_size=0.8, velocity_size=-0.4, direction_angle=true, color_stops=[(0,\"#38bdf8\"),(1,\"#f472b6\")])`\n- Paths: `line(p0,p1)`, `spline(pts)`, `bezier(p0,c1,c2,p3)`, `arc((cx,cy),r,a0,a1)`, `along_alpha(side=\"all\", offset=-2)`\n- Symmetry: `sym=\"none\"|\"mirror_x\"|\"mirror_y\"|\"tiling\"|\"mandala:N\"`\n- Tools: `stroke(..., dynamics=)`, `pencil(path, r=0.5, pixel_perfect=true, color=, sym=, dynamics=)` (zero-AA 1-bit pixel-art pencil), `lineart_fill((x,y), color=, max_gap=16, grow=2, ref=ink_layer)` (gap-closing smart bucket fill), `quantize(colors=16, dither=\"floyd_steinberg\"|\"bayer4\"|\"atkinson\", palette=\"pico8\")`, `smudge(..., dynamics=)`, `heal(...)`, `heal_line(...)`, `clone(...)`, `dodge(...)`, `burn(...)`, `convolve(...)`, `erase(...)`.")),
        "psd" | "io" => Ok(Cow::Borrowed("PSD/PSB Complete 1:1 GIMP file-psd & 64-Bit PSB Export Engine topic:\n- 64-Bit Large Document PSB (up to `300,000x300,000` px) & PSD Export: `--out file.psb` / `--out file.psd` writes 8-byte `u64` section & channel lengths, 4-byte `u32` PackBits RLE scanline tables, `_BIG_KEYS` 64-bit tagged blocks, `Patt` VirtualMemoryArrayList patterns, and non-destructive `PtFl` pattern fill layers.\n- Full Layer Tree + Patterns + Smart Objects + Type Tool + Styles Import: `import_psd(\"design.psd|psb\", resize_canvas=true, include_hidden=true, extra_channels=false)` loads `Patt`/`Pat2`/`Pat3`, `PtFl` Pattern Fill layers, `lfx2` `patternFill`/`patternFillMulti`, `FrFX` `Ptrn` strokes, `vscg` `PtFl` vector shapes, `8BIM`/`8B64` & `MIB8`, `lsct` groups, `luni`, `TySh`/`Txt2`, `SoLd`/`lnk2`, all adjustment layers, `vmsk`/`vsms`, `SoCo`/`GdFl`, and Image Resources `1005`..`2999`.")),
        "fx" | "styles" => Ok(Cow::Borrowed("PSD Non-Destructive Layer Styles (`lfx2` / `lrFX`) & Patterns (`Patt` / `PtFl`) topic:\n- `define_pattern(\"name\", tile_layer, w=, h=, id=)` registers a `Patt` pattern; `pattern_fill(\"name\", scale=100, angle=0, phase=(0,0), align=true)` creates a non-destructive `PtFl` Pattern Fill layer.\n- `fill_opacity(0..1)` scales interior fill (`iOpa`) without fading styles.\n- Stackable `*Multi` ops: `fx_shadow(...)`, `fx_inner_shadow(...)`, `fx_stroke(size, color=, pos=\"outside\"|\"inside\"|\"center\", stops=, pattern=)`, `fx_color_overlay(...)`, `fx_grad_overlay(...)`, `fx_pattern_overlay(\"name\", opacity=, blend=, scale=, angle=, phase=)`.\n- Single-slot ops: `fx_outer_glow(...)`, `fx_inner_glow(..., center=true|false)`, `fx_bevel(...)`, `fx_satin(...)`, plus `bake_styles()`.")),
        "select" => Ok(Cow::Borrowed("Selection, Line-Art Smart Fill & Matting topic:\n- `lineart_fill((x,y), color=\"#38bdf8\", max_gap=16, thresh=0.30, grow=2, ref=ink_layer)` bridges hand-drawn line gaps automatically and expands beneath anti-aliased stroke fringes without bleeding.\n- `chroma_key(color=\"#00ff00\", tol=0.2, soft=0.08, despill=0.8)` removes green/blue screens with color-spill suppression.\n- `wand_cut((x,y), tol=0.12, feather=1.0)` & `color_cut(\"#hex\", tol=0.15)` knock out background; `magic_wand(...)` & `select_color(\"#hex\", tol=0.15)` output reusable alpha masks.\n- Morphology: `grow(px)`, `shrink(px)` (shaves fringe halos), `border(px, color=\"#fff\")`.")),
        "warp" => Ok(Cow::Borrowed("Perspective & Liquify Warp topic:\n- `perspective([(x0,y0), (x1,y1), (x2,y2), (x3,y3)])` solves exact 8-DOF homography mapping `[TL, TR, BR, BL]` onto 3D mockups.\n- `warp(path, r=36, strength=0.5, mode=\"push\"|\"bloat\"|\"pinch\"|\"swirl\")` applies fold-free inverse displacement field sculpting.\n- `resize(w=, h=, filter=\"lanczos\"|\"bilinear\")` defaults to crisp 2-pass Lanczos-3.")),
        other => {
            if let Some(sig) = op_usage_hint(other) {
                Ok(Cow::Borrowed(sig))
            } else {
                Err(format!(
                    "Unknown spec topic or operator '{key}'. Available topics: all, ops, fonts, blend, color, adj, vmask, select, warp, text, mask, group, paint, psd, io, fx (or pass any of the 120 operator names)."
                ))
            }
        }
    }
}

// ============================================================================
// Lexer & AST
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Eq,
    Pipe,
    Plus,
    Minus,
    Star,
    Slash,
    Newline,
    Eof,
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
}

impl Lexer {
    fn new(src: &str) -> Self {
        Self {
            chars: src.chars().collect(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next_ch(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn tokenize(&mut self) -> Result<Vec<Tok>, String> {
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            match c {
                ' ' | '\t' | '\r' => self.pos += 1,
                '#' => {
                    while let Some(nc) = self.peek() {
                        if nc == '\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                '\n' | ';' => {
                    self.pos += 1;
                    if !matches!(out.last(), Some(Tok::Newline) | None) {
                        out.push(Tok::Newline);
                    }
                }
                '(' => {
                    self.pos += 1;
                    out.push(Tok::LParen);
                }
                ')' => {
                    self.pos += 1;
                    out.push(Tok::RParen);
                }
                '[' => {
                    self.pos += 1;
                    out.push(Tok::LBracket);
                }
                ']' => {
                    self.pos += 1;
                    out.push(Tok::RBracket);
                }
                ',' => {
                    self.pos += 1;
                    out.push(Tok::Comma);
                }
                '=' => {
                    self.pos += 1;
                    out.push(Tok::Eq);
                }
                '|' => {
                    self.pos += 1;
                    out.push(Tok::Pipe);
                }
                '+' => {
                    self.pos += 1;
                    out.push(Tok::Plus);
                }
                '-' => {
                    self.pos += 1;
                    out.push(Tok::Minus);
                }
                '*' => {
                    self.pos += 1;
                    out.push(Tok::Star);
                }
                '/' => {
                    self.pos += 1;
                    out.push(Tok::Slash);
                }
                '"' | '\'' => {
                    let quote = self.next_ch().unwrap_or('"');
                    let mut s = String::new();
                    let mut closed = false;
                    while let Some(nc) = self.next_ch() {
                        if nc == quote {
                            closed = true;
                            break;
                        }
                        if nc == '\\' {
                            if let Some(esc) = self.next_ch() {
                                match esc {
                                    'n' => s.push('\n'),
                                    't' => s.push('\t'),
                                    '\\' => s.push('\\'),
                                    '"' => s.push('"'),
                                    '\'' => s.push('\''),
                                    other => s.push(other),
                                }
                            }
                        } else {
                            s.push(nc);
                        }
                    }
                    if !closed {
                        return Err("Unterminated string literal".to_string());
                    }
                    out.push(Tok::Str(s));
                }
                d if d.is_ascii_digit() || (d == '.' && self.chars.get(self.pos + 1).is_some_and(|x| x.is_ascii_digit())) => {
                    let mut num_s = String::new();
                    while let Some(nc) = self.peek() {
                        if nc.is_ascii_digit() || nc == '.' || nc == 'e' || nc == 'E' {
                            num_s.push(nc);
                            self.pos += 1;
                            if (nc == 'e' || nc == 'E') && matches!(self.peek(), Some('+') | Some('-')) {
                                if let Some(sign) = self.next_ch() {
                                    num_s.push(sign);
                                }
                            }
                        } else {
                            break;
                        }
                    }
                    let val: f64 = num_s
                        .parse()
                        .map_err(|_| format!("Invalid number literal '{num_s}'"))?;
                    out.push(Tok::Num(val));
                }
                a if a.is_alphabetic() || a == '_' => {
                    let mut id = String::new();
                    while let Some(nc) = self.peek() {
                        if nc.is_alphanumeric() || nc == '_' {
                            id.push(nc);
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    out.push(Tok::Ident(id));
                }
                other => return Err(format!("Unexpected character '{other}'")),
            }
        }
        out.push(Tok::Eof);
        Ok(out)
    }
}

#[derive(Debug, Clone)]
enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Ident(String),
    Tuple(Vec<Expr>),
    List(Vec<Expr>),
    ListComp {
        body: Box<Expr>,
        var: String,
        iter_expr: Box<Expr>,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Binary(char, Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Call {
        name: String,
        args: Vec<CallArg>,
    },
    Pipe {
        base: Box<Expr>,
        ops: Vec<(String, Vec<CallArg>)>,
    },
}

#[derive(Debug, Clone)]
struct CallArg {
    key: Option<String>,
    val: Expr,
}

#[derive(Debug, Clone)]
pub struct UserMacro {
    params: Vec<(String, Option<Expr>)>,
    body: Expr,
}

#[derive(Debug, Clone)]
enum Stmt {
    DefMacro {
        name: String,
        params: Vec<(String, Option<Expr>)>,
        body: Expr,
    },
    Assign(String, Expr),
    Expr(Expr),
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    paren_depth: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Self {
            toks,
            pos: 0,
            paren_depth: 0,
        }
    }

    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.pos += 1;
        }
    }

    fn next_tok(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek(), Tok::Eof) {
            if let Tok::Ident(kw) = self.peek().clone() {
                if kw == "def" {
                    self.pos += 1;
                    stmts.push(self.parse_def_macro()?);
                    self.skip_newlines();
                    continue;
                }
                if self.toks.get(self.pos + 1) == Some(&Tok::Eq) {
                    self.pos += 2;
                    self.skip_newlines();
                    let expr = self.parse_pipe()?;
                    stmts.push(Stmt::Assign(kw, expr));
                    self.skip_newlines();
                    continue;
                }
            }
            let expr = self.parse_pipe()?;
            stmts.push(Stmt::Expr(expr));
            self.skip_newlines();
        }
        Ok(stmts)
    }

    fn parse_def_macro(&mut self) -> Result<Stmt, String> {
        let name = match self.next_tok() {
            Tok::Ident(s) => s,
            other => return Err(format!("Expected macro name after 'def', got {other:?}")),
        };
        if !matches!(self.next_tok(), Tok::LParen) {
            return Err(format!("Expected '(' after 'def {name}'"));
        }
        self.paren_depth += 1;
        self.skip_newlines();
        let mut params = Vec::new();
        while !matches!(self.peek(), Tok::RParen | Tok::Eof) {
            let pname = match self.next_tok() {
                Tok::Ident(s) => s,
                other => return Err(format!("Expected parameter name in 'def {name}', got {other:?}")),
            };
            self.skip_newlines();
            let default_expr = if matches!(self.peek(), Tok::Eq) {
                self.pos += 1;
                self.skip_newlines();
                Some(self.parse_pipe()?)
            } else {
                None
            };
            params.push((pname, default_expr));
            self.skip_newlines();
            if matches!(self.peek(), Tok::Comma) {
                self.pos += 1;
                self.skip_newlines();
            } else {
                break;
            }
        }
        if !matches!(self.next_tok(), Tok::RParen) {
            return Err(format!("Expected ')' closing parameter list of 'def {name}'"));
        }
        self.paren_depth -= 1;
        self.skip_newlines();
        if !matches!(self.next_tok(), Tok::Eq) {
            return Err(format!("Expected '=' after 'def {name}(...)'"));
        }
        self.skip_newlines();
        let body = self.parse_pipe()?;
        Ok(Stmt::DefMacro { name, params, body })
    }

    fn parse_pipe(&mut self) -> Result<Expr, String> {
        let base = self.parse_add()?;
        let mut ops = Vec::new();
        loop {
            let mut look = self.pos;
            while matches!(self.toks.get(look), Some(Tok::Newline)) {
                look += 1;
            }
            if matches!(self.toks.get(look), Some(Tok::Pipe)) {
                self.pos = look + 1;
                self.skip_newlines();
                let op_name = match self.next_tok() {
                    Tok::Ident(s) => s,
                    other => return Err(format!("Expected pipe operator name after '|', got {other:?}")),
                };
                let args = if matches!(self.peek(), Tok::LParen) {
                    self.parse_arg_list()?
                } else {
                    Vec::new()
                };
                ops.push((op_name, args));
            } else {
                break;
            }
        }
        if ops.is_empty() {
            Ok(base)
        } else {
            Ok(Expr::Pipe {
                base: Box::new(base),
                ops,
            })
        }
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        loop {
            if self.paren_depth > 0 {
                self.skip_newlines();
            }
            match self.peek() {
                Tok::Plus => {
                    self.pos += 1;
                    self.skip_newlines();
                    let r = self.parse_mul()?;
                    left = Expr::Binary('+', Box::new(left), Box::new(r));
                }
                Tok::Minus => {
                    self.pos += 1;
                    self.skip_newlines();
                    let r = self.parse_mul()?;
                    left = Expr::Binary('-', Box::new(left), Box::new(r));
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            if self.paren_depth > 0 {
                self.skip_newlines();
            }
            match self.peek() {
                Tok::Star => {
                    self.pos += 1;
                    self.skip_newlines();
                    let r = self.parse_unary()?;
                    left = Expr::Binary('*', Box::new(left), Box::new(r));
                }
                Tok::Slash => {
                    self.pos += 1;
                    self.skip_newlines();
                    let r = self.parse_unary()?;
                    left = Expr::Binary('/', Box::new(left), Box::new(r));
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.paren_depth > 0 {
            self.skip_newlines();
        }
        match self.peek() {
            Tok::Minus => {
                self.pos += 1;
                Ok(Expr::Neg(Box::new(self.parse_unary()?)))
            }
            Tok::Plus => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_atom()?;
        while matches!(self.peek(), Tok::LBracket) {
            self.pos += 1;
            self.paren_depth += 1;
            self.skip_newlines();
            let idx = self.parse_pipe()?;
            self.skip_newlines();
            if !matches!(self.next_tok(), Tok::RBracket) {
                return Err("Expected ']' closing index expression".to_string());
            }
            self.paren_depth -= 1;
            expr = Expr::Index {
                target: Box::new(expr),
                index: Box::new(idx),
            };
        }
        Ok(expr)
    }

    fn parse_atom(&mut self) -> Result<Expr, String> {
        if self.paren_depth > 0 {
            self.skip_newlines();
        }
        match self.next_tok() {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(id) => {
                if id == "true" {
                    return Ok(Expr::Bool(true));
                }
                if id == "false" {
                    return Ok(Expr::Bool(false));
                }
                if matches!(self.peek(), Tok::LParen) {
                    let args = self.parse_arg_list()?;
                    Ok(Expr::Call { name: id, args })
                } else {
                    Ok(Expr::Ident(id))
                }
            }
            Tok::LParen => {
                self.paren_depth += 1;
                self.skip_newlines();
                if matches!(self.peek(), Tok::RParen) {
                    self.pos += 1;
                    self.paren_depth -= 1;
                    return Ok(Expr::Tuple(Vec::new()));
                }
                let first = self.parse_pipe()?;
                self.skip_newlines();
                if matches!(self.peek(), Tok::Comma) {
                    let mut items = vec![first];
                    while matches!(self.peek(), Tok::Comma) {
                        self.pos += 1;
                        self.skip_newlines();
                        if matches!(self.peek(), Tok::RParen) {
                            break;
                        }
                        items.push(self.parse_pipe()?);
                        self.skip_newlines();
                    }
                    if !matches!(self.next_tok(), Tok::RParen) {
                        return Err("Expected ')' closing tuple".to_string());
                    }
                    self.paren_depth -= 1;
                    Ok(Expr::Tuple(items))
                } else {
                    if !matches!(self.next_tok(), Tok::RParen) {
                        return Err("Expected ')' closing parenthesized expression".to_string());
                    }
                    self.paren_depth -= 1;
                    Ok(first)
                }
            }
            Tok::LBracket => {
                self.paren_depth += 1;
                self.skip_newlines();
                if matches!(self.peek(), Tok::RBracket) {
                    self.pos += 1;
                    self.paren_depth -= 1;
                    return Ok(Expr::List(Vec::new()));
                }
                let first = self.parse_pipe()?;
                self.skip_newlines();

                // Check for List Comprehension: `[body for var in iter_expr]`
                if let Tok::Ident(kw) = self.peek().clone() {
                    if kw == "for" {
                        self.pos += 1;
                        self.skip_newlines();
                        let var = match self.next_tok() {
                            Tok::Ident(v) => v,
                            other => return Err(format!("Expected loop variable after 'for', got {other:?}")),
                        };
                        self.skip_newlines();
                        match self.next_tok() {
                            Tok::Ident(in_kw) if in_kw == "in" => {}
                            other => return Err(format!("Expected 'in' after 'for {var}', got {other:?}")),
                        }
                        self.skip_newlines();
                        let iter_expr = self.parse_pipe()?;
                        self.skip_newlines();
                        if !matches!(self.next_tok(), Tok::RBracket) {
                            return Err("Expected ']' closing list comprehension".to_string());
                        }
                        self.paren_depth -= 1;
                        return Ok(Expr::ListComp {
                            body: Box::new(first),
                            var,
                            iter_expr: Box::new(iter_expr),
                        });
                    }
                }

                let mut items = vec![first];
                while matches!(self.peek(), Tok::Comma) {
                    self.pos += 1;
                    self.skip_newlines();
                    if matches!(self.peek(), Tok::RBracket) {
                        break;
                    }
                    items.push(self.parse_pipe()?);
                    self.skip_newlines();
                }
                if !matches!(self.next_tok(), Tok::RBracket) {
                    return Err("Expected ']' closing list".to_string());
                }
                self.paren_depth -= 1;
                Ok(Expr::List(items))
            }
            other => Err(format!("Unexpected token {other:?} in expression")),
        }
    }

    fn parse_arg_list(&mut self) -> Result<Vec<CallArg>, String> {
        if !matches!(self.next_tok(), Tok::LParen) {
            return Err("Expected '('".to_string());
        }
        self.paren_depth += 1;
        self.skip_newlines();
        let mut args = Vec::new();
        while !matches!(self.peek(), Tok::RParen | Tok::Eof) {
            let mut key = None;
            if let Tok::Ident(k) = self.peek().clone() {
                if self.toks.get(self.pos + 1) == Some(&Tok::Eq) {
                    self.pos += 2;
                    self.skip_newlines();
                    key = Some(k);
                }
            }
            let val = self.parse_pipe()?;
            args.push(CallArg { key, val });
            self.skip_newlines();
            if matches!(self.peek(), Tok::Comma) {
                self.pos += 1;
                self.skip_newlines();
            } else {
                break;
            }
        }
        if !matches!(self.next_tok(), Tok::RParen) {
            return Err("Expected ')' closing argument list".to_string());
        }
        self.paren_depth -= 1;
        Ok(args)
    }
}

// ============================================================================
// Runtime Values & Evaluator
// ============================================================================

#[derive(Debug, Clone)]
enum Val {
    Num(f64),
    Str(String),
    Bool(bool),
    Tuple(Vec<Val>),
    List(Vec<Val>),
    Brush(BrushSpec),
    TexBrush(TextureBrushSpec),
    Dynamics(PaintDynamicsSpec),
    TextSpan(TextSpanSpec),
    Anchor(String),
    PathSpec(PathVal),
    VecSubpath(BezierSubpath),
    LayerObj(Box<Layer>),
    Unit,
}

#[derive(Debug, Clone)]
enum PathVal {
    Explicit(Vec<Vec<(f32, f32)>>),
    AlongAlpha { side: String, offset: f32 },
}

impl PathVal {
    fn resolve(&self, surf: &TileSurface) -> Vec<Vec<(f32, f32)>> {
        match self {
            Self::Explicit(c) => c.clone(),
            Self::AlongAlpha { side, offset } => extract_alpha_contours(surf, side, *offset),
        }
    }
}

/// Persistent macro & session table across calls, plus local evaluation environment.
pub struct EvalSession {
    pub scene: CanvasScene,
    pub macros: BTreeMap<String, UserMacro>,
    locals: BTreeMap<String, Val>,
}

impl Default for EvalSession {
    fn default() -> Self {
        Self {
            scene: CanvasScene::new(),
            macros: BTreeMap::new(),
            locals: BTreeMap::new(),
        }
    }
}

struct EvalEnv<'a> {
    scene: &'a mut CanvasScene,
    macros: &'a mut BTreeMap<String, UserMacro>,
    base_dir: PathBuf,
    locals: BTreeMap<String, Val>,
    call_depth: usize,
}

struct EvalArgs(Vec<(Option<String>, Val)>);

impl EvalArgs {
    fn get_pos_or_kw(&self, pos: usize, kw: &str) -> Option<&Val> {
        for (k, v) in &self.0 {
            if k.as_deref() == Some(kw) {
                return Some(v);
            }
        }
        let mut p_idx = 0;
        for (k, v) in &self.0 {
            if k.is_none() {
                if p_idx == pos {
                    return Some(v);
                }
                p_idx += 1;
            }
        }
        None
    }

    fn kw_only(&self, kw: &str) -> Option<&Val> {
        self.0
            .iter()
            .find(|(k, _)| k.as_deref() == Some(kw))
            .map(|(_, v)| v)
    }

    fn num(&self, pos: usize, kw: &str, default: f64) -> Result<f64, String> {
        match self.get_pos_or_kw(pos, kw) {
            Some(Val::Num(n)) => Ok(*n),
            Some(other) => Err(format!("Argument '{kw}' expected number, got {other:?}")),
            None => Ok(default),
        }
    }

    fn req_num(&self, pos: usize, kw: &str) -> Result<f64, String> {
        match self.get_pos_or_kw(pos, kw) {
            Some(Val::Num(n)) => Ok(*n),
            Some(other) => Err(format!("Required argument '{kw}' expected number, got {other:?}")),
            None => Err(format!("Missing required numeric argument '{kw}'")),
        }
    }

    fn str_val(&self, pos: usize, kw: &str, default: &str) -> Result<String, String> {
        match self.get_pos_or_kw(pos, kw) {
            Some(Val::Str(s)) => Ok(s.clone()),
            Some(other) => Err(format!("Argument '{kw}' expected string, got {other:?}")),
            None => Ok(default.to_string()),
        }
    }

    fn bool_val(&self, pos: usize, kw: &str, default: bool) -> Result<bool, String> {
        match self.get_pos_or_kw(pos, kw) {
            Some(Val::Bool(b)) => Ok(*b),
            Some(other) => Err(format!("Argument '{kw}' expected bool, got {other:?}")),
            None => Ok(default),
        }
    }

    fn pair_f32(&self, pos: usize, kw: &str, default: (f32, f32)) -> Result<(f32, f32), String> {
        match self.get_pos_or_kw(pos, kw) {
            Some(Val::Tuple(items) | Val::List(items)) if items.len() == 2 => {
                let a = val_as_f32(&items[0])?;
                let b = val_as_f32(&items[1])?;
                Ok((a, b))
            }
            Some(other) => Err(format!("Argument '{kw}' expected (x, y) pair, got {other:?}")),
            None => Ok(default),
        }
    }

    fn color(&self, pos: usize, kw: &str, default: PremulRgba) -> Result<PremulRgba, String> {
        match self.get_pos_or_kw(pos, kw) {
            Some(Val::Str(s)) => Ok(Srgb8::parse(s)?.to_premul_linear()),
            Some(Val::Tuple(items)) if items.len() == 3 || items.len() == 4 => {
                let r = val_as_f32(&items[0])? as u8;
                let g = val_as_f32(&items[1])? as u8;
                let b = val_as_f32(&items[2])? as u8;
                let a = if items.len() == 4 { val_as_f32(&items[3])? as u8 } else { 255 };
                Ok(Srgb8([r, g, b, a]).to_premul_linear())
            }
            Some(other) => Err(format!("Argument '{kw}' expected '#hex' color, got {other:?}")),
            None => Ok(default),
        }
    }

    fn opt_color(&self, kw: &str) -> Result<Option<PremulRgba>, String> {
        match self.kw_only(kw) {
            Some(Val::Str(s)) => Ok(Some(Srgb8::parse(s)?.to_premul_linear())),
            Some(other) => Err(format!("Argument '{kw}' expected '#hex' color, got {other:?}")),
            None => Ok(None),
        }
    }
}

fn val_as_f32(v: &Val) -> Result<f32, String> {
    match v {
        Val::Num(n) => Ok(*n as f32),
        other => Err(format!("Expected number, got {other:?}")),
    }
}

fn val_as_pt_list(v: &Val) -> Result<Vec<(f32, f32)>, String> {
    match v {
        Val::List(items) | Val::Tuple(items) => {
            let mut pts = Vec::with_capacity(items.len());
            for it in items {
                match it {
                    Val::Tuple(p) | Val::List(p) if p.len() == 2 => {
                        pts.push((val_as_f32(&p[0])?, val_as_f32(&p[1])?));
                    }
                    other => return Err(format!("Expected (x, y) point tuple, got {other:?}")),
                }
            }
            Ok(pts)
        }
        other => Err(format!("Expected list of (x, y) points, got {other:?}")),
    }
}

fn collect_layers_recursive(val: &Val, prefix: &str, is_helper: bool, out: &mut Vec<Layer>) {
    match val {
        Val::LayerObj(l) => {
            let mut layer = (**l).clone();
            if layer.name.is_empty() {
                layer.name = prefix.to_string();
            }
            layer.is_helper = is_helper;
            out.push(layer);
        }
        Val::List(items) | Val::Tuple(items) => {
            for (idx, it) in items.iter().enumerate() {
                collect_layers_recursive(it, &format!("{prefix}_{idx}"), is_helper, out);
            }
        }
        _ => {}
    }
}

fn expr_has_explicit_named(expr: &Expr) -> bool {
    match expr {
        Expr::Pipe { base, ops } => {
            ops.iter().any(|(op, _)| op == "named") || expr_has_explicit_named(base)
        }
        _ => false,
    }
}

fn decorate_err(op: &str, msg: String) -> String {
    if let Some(hint) = op_usage_hint(op) {
        format!("{msg}\n  hint: {hint}")
    } else {
        msg
    }
}

impl<'a> EvalEnv<'a> {
    fn materialize_pattern_source(
        &self,
        val: &Val,
        w_opt: Option<u32>,
        h_opt: Option<u32>,
    ) -> Result<TileSurface, String> {
        match val {
            Val::LayerObj(l) => {
                let surf = match &l.kind {
                    LayerKind::Group { children, .. } if l.surface.allocated_tile_count() == 0 => {
                        let [bx, by, bw, bh] = union_children_bbox(children).unwrap_or([0, 0, 32, 32]);
                        let tw = w_opt.unwrap_or_else(|| {
                            if bx >= 0 { (bx + bw).max(1) as u32 } else { bw.max(1) as u32 }
                        });
                        let th = h_opt.unwrap_or_else(|| {
                            if by >= 0 { (by + bh).max(1) as u32 } else { bh.max(1) as u32 }
                        });
                        let ox = if bx < 0 { -bx } else { 0 };
                        let oy = if by < 0 { -by } else { 0 };
                        let mut dst = TileSurface::new(tw, th);
                        composite_layer_list(&mut dst, children, ox, oy);
                        dst
                    }
                    _ => {
                        let mut cloned = (**l).clone();
                        cloned.bake_styles_with_doc(
                            cloned.surface.width.max(1),
                            cloned.surface.height.max(1),
                            self.scene.current.global_light_angle,
                            self.scene.current.global_light_altitude,
                        );
                        match (w_opt, h_opt) {
                            (Some(w), Some(h)) if w != cloned.surface.width || h != cloned.surface.height => {
                                resize_lanczos3(&cloned.surface, w, h)
                            }
                            _ => cloned.surface,
                        }
                    }
                };
                Ok(surf)
            }
            Val::Str(s) => {
                if let Some(pat) = self.scene.find_pattern(s, s) {
                    let surf = match (w_opt, h_opt) {
                        (Some(w), Some(h)) if w != pat.surface.width || h != pat.surface.height => {
                            resize_lanczos3(&pat.surface, w, h)
                        }
                        _ => pat.surface.clone(),
                    };
                    return Ok(surf);
                }
                if let Some(local_v) = self.locals.get(s) {
                    if matches!(local_v, Val::LayerObj(_)) {
                        return self.materialize_pattern_source(local_v, w_opt, h_opt);
                    }
                }
                let full = if Path::new(s).is_absolute() {
                    PathBuf::from(s)
                } else {
                    self.base_dir.join(s)
                };
                load_image_file_sized(&full, w_opt, h_opt)
            }
            other => Err(format!("Expected pattern layer or name/path string, got {other:?}")),
        }
    }

    fn resolve_or_register_pattern_spec(&mut self, val: &Val) -> Result<PsdPatternFillSpec, String> {
        match val {
            Val::Str(s) => {
                if let Some(pat) = self.scene.find_pattern(s, s) {
                    return Ok(PsdPatternFillSpec {
                        pattern_id: pat.pattern_id.clone(),
                        pattern_name: pat.name.clone(),
                        bitmap: Some(PatternBitmap(Arc::new(pat.surface.clone()))),
                        ..Default::default()
                    });
                }
                if let Some(local_v) = self.locals.get(s).cloned() {
                    if matches!(local_v, Val::LayerObj(_)) {
                        let surf = self.materialize_pattern_source(&local_v, None, None)?;
                        let pat = PsdPattern::from_surface(s.clone(), None, surf);
                        let spec = PsdPatternFillSpec {
                            pattern_id: pat.pattern_id.clone(),
                            pattern_name: pat.name.clone(),
                            bitmap: Some(PatternBitmap(Arc::new(pat.surface.clone()))),
                            ..Default::default()
                        };
                        self.scene.define_pattern(pat);
                        return Ok(spec);
                    }
                }
                let full = if Path::new(s).is_absolute() {
                    PathBuf::from(s)
                } else {
                    self.base_dir.join(s)
                };
                let surf = load_image_file_sized(&full, None, None).map_err(|_| {
                    format!("Pattern '{s}' not found in defined patterns or image files")
                })?;
                let stem = full
                    .file_stem()
                    .and_then(|st| st.to_str())
                    .unwrap_or("Pattern")
                    .to_string();
                let pat = PsdPattern::from_surface(stem, None, surf);
                let spec = PsdPatternFillSpec {
                    pattern_id: pat.pattern_id.clone(),
                    pattern_name: pat.name.clone(),
                    bitmap: Some(PatternBitmap(Arc::new(pat.surface.clone()))),
                    ..Default::default()
                };
                self.scene.define_pattern(pat);
                Ok(spec)
            }
            Val::LayerObj(l) => {
                let nm = if l.name.is_empty() {
                    format!("Pattern_{}", self.scene.current.patterns.len() + 1)
                } else {
                    l.name.clone()
                };
                let surf = self.materialize_pattern_source(val, None, None)?;
                if !l.name.is_empty() {
                    self.scene.delete_layer(&l.name);
                }
                let pat = PsdPattern::from_surface(nm, None, surf);
                let spec = PsdPatternFillSpec {
                    pattern_id: pat.pattern_id.clone(),
                    pattern_name: pat.name.clone(),
                    bitmap: Some(PatternBitmap(Arc::new(pat.surface.clone()))),
                    ..Default::default()
                };
                self.scene.define_pattern(pat);
                Ok(spec)
            }
            other => Err(format!("Pattern argument must be pattern name/id, layer, or file path, got {other:?}")),
        }
    }
    fn eval_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::DefMacro { name, params, body } => {
                self.macros.insert(
                    name.clone(),
                    UserMacro {
                        params: params.clone(),
                        body: body.clone(),
                    },
                );
            }
            Stmt::Assign(name, expr) => {
                let v = self.eval_expr(expr)?;
                let is_helper = name.starts_with('_');
                match v {
                    Val::Num(n) => {
                        self.scene.current.scalars.insert(name.clone(), n);
                        self.locals.insert(name.clone(), Val::Num(n));
                    }
                    Val::LayerObj(mut layer) => {
                        if !expr_has_explicit_named(expr) || layer.name.is_empty() {
                            layer.name = name.clone();
                        }
                        layer.is_helper = is_helper;
                        self.locals.insert(name.clone(), Val::LayerObj(layer.clone()));
                        self.scene.upsert_layer(*layer);
                    }
                    Val::List(ref items) => {
                        let mut extracted = Vec::new();
                        for (idx, it) in items.iter().enumerate() {
                            collect_layers_recursive(it, &format!("{name}_{idx}"), is_helper, &mut extracted);
                        }
                        for l in extracted {
                            self.scene.upsert_layer(l);
                        }
                        self.locals.insert(name.clone(), v);
                    }
                    other => {
                        self.locals.insert(name.clone(), other);
                    }
                }
            }
            Stmt::Expr(expr) => {
                let v = self.eval_expr(expr)?;
                let base_idx = self.scene.current.layers.len() + 1;
                let mut extracted = Vec::new();
                collect_layers_recursive(&v, &format!("layer_{base_idx}"), false, &mut extracted);
                for l in extracted {
                    self.scene.upsert_layer(l);
                }
            }
        }
        Ok(())
    }

    fn eval_expr(&mut self, expr: &Expr) -> Result<Val, String> {
        match expr {
            Expr::Num(n) => Ok(Val::Num(*n)),
            Expr::Str(s) => Ok(Val::Str(s.clone())),
            Expr::Bool(b) => Ok(Val::Bool(*b)),
            Expr::Ident(id) => {
                if id == "pi" {
                    return Ok(Val::Num(std::f64::consts::PI));
                }
                if let Some(v) = self.locals.get(id) {
                    return Ok(v.clone());
                }
                if let Some(&n) = self.scene.current.scalars.get(id) {
                    return Ok(Val::Num(n));
                }
                if let Some(l) = self.scene.find_layer(id) {
                    return Ok(Val::LayerObj(Box::new(l.clone())));
                }
                Ok(Val::Str(id.clone()))
            }
            Expr::Tuple(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.eval_expr(it)?);
                }
                Ok(Val::Tuple(out))
            }
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.eval_expr(it)?);
                }
                Ok(Val::List(out))
            }
            Expr::ListComp { body, var, iter_expr } => {
                let iter_items = match self.eval_expr(iter_expr)? {
                    Val::List(v) | Val::Tuple(v) => v,
                    other => {
                        return Err(format!(
                            "List comprehension target after 'in' must be range(...) or list, got {other:?}"
                        ))
                    }
                };
                if iter_items.len() > 10_000 {
                    return Err("List comprehension exceeds 10,000 iteration safety limit".to_string());
                }
                let prev_binding = self.locals.get(var).cloned();
                let mut results = Vec::with_capacity(iter_items.len());
                for item in iter_items {
                    self.locals.insert(var.clone(), item);
                    results.push(self.eval_expr(body)?);
                }
                match prev_binding {
                    Some(old) => {
                        self.locals.insert(var.clone(), old);
                    }
                    None => {
                        self.locals.remove(var);
                    }
                }
                Ok(Val::List(results))
            }
            Expr::Index { target, index } => {
                let container = self.eval_expr(target)?;
                let idx_num = match self.eval_expr(index)? {
                    Val::Num(n) => n.round() as isize,
                    other => return Err(format!("List/tuple index must be number, got {other:?}")),
                };
                match container {
                    Val::List(items) | Val::Tuple(items) => {
                        let len = items.len() as isize;
                        let actual = if idx_num < 0 { len + idx_num } else { idx_num };
                        if actual < 0 || actual >= len {
                            return Err(format!("Index {idx_num} out of bounds for length {len}"));
                        }
                        Ok(items[actual as usize].clone())
                    }
                    other => Err(format!("Cannot index into {other:?}")),
                }
            }
            Expr::Neg(inner) => match self.eval_expr(inner)? {
                Val::Num(n) => Ok(Val::Num(-n)),
                other => Err(format!("Cannot negate non-numeric value {other:?}")),
            },
            Expr::Binary(op, l, r) => {
                let lv = self.eval_expr(l)?;
                let rv = self.eval_expr(r)?;
                if *op == '+' {
                    if let (Val::Str(sa), Val::Str(sb)) = (&lv, &rv) {
                        return Ok(Val::Str(format!("{sa}{sb}")));
                    }
                }
                let ln = match lv {
                    Val::Num(n) => n,
                    o => return Err(format!("Left operand of '{op}' must be number, got {o:?}")),
                };
                let rn = match rv {
                    Val::Num(n) => n,
                    o => return Err(format!("Right operand of '{op}' must be number, got {o:?}")),
                };
                match op {
                    '+' => Ok(Val::Num(ln + rn)),
                    '-' => Ok(Val::Num(ln - rn)),
                    '*' => Ok(Val::Num(ln * rn)),
                    '/' => {
                        if rn.abs() < 1e-12 {
                            Err("Division by zero".to_string())
                        } else {
                            Ok(Val::Num(ln / rn))
                        }
                    }
                    _ => Err(format!("Unknown binary operator '{op}'")),
                }
            }
            Expr::Call { name, args } => {
                let ea = self.eval_args(args)?;
                if let Some(mac) = self.macros.get(name).cloned() {
                    return self.invoke_user_macro(name, &mac, &ea);
                }
                self.eval_call(name, &ea).map_err(|e| decorate_err(name, e))
            }
            Expr::Pipe { base, ops } => {
                let mut cur = self.eval_expr(base)?;
                for (op_name, raw_args) in ops {
                    let ea = self.eval_args(raw_args)?;
                    let Val::LayerObj(layer) = cur else {
                        return Err(format!("Pipe operator '{op_name}' expects a layer or group input"));
                    };
                    let next_layer = self
                        .eval_pipe_op(*layer, op_name, &ea)
                        .map_err(|e| decorate_err(op_name, e))?;
                    cur = Val::LayerObj(Box::new(next_layer));
                }
                Ok(cur)
            }
        }
    }

    fn invoke_user_macro(&mut self, name: &str, mac: &UserMacro, args: &EvalArgs) -> Result<Val, String> {
        if self.call_depth >= 32 {
            return Err(format!("Macro recursion limit exceeded in '{name}'"));
        }
        let mut bound = BTreeMap::new();
        for (idx, (pname, default_expr)) in mac.params.iter().enumerate() {
            if let Some(v) = args.get_pos_or_kw(idx, pname) {
                bound.insert(pname.clone(), v.clone());
            } else if let Some(def_e) = default_expr {
                let dv = self.eval_expr(def_e)?;
                bound.insert(pname.clone(), dv);
            } else {
                return Err(format!("Missing required argument '{pname}' in call to macro '{name}()'"));
            }
        }

        let saved_locals = self.locals.clone();
        for (k, v) in bound {
            self.locals.insert(k, v);
        }
        self.call_depth += 1;
        let res = self.eval_expr(&mac.body);
        self.call_depth -= 1;
        self.locals = saved_locals;
        res
    }

    fn eval_args(&mut self, raw: &[CallArg]) -> Result<EvalArgs, String> {
        let mut out = Vec::with_capacity(raw.len());
        for a in raw {
            out.push((a.key.clone(), self.eval_expr(&a.val)?));
        }
        Ok(EvalArgs(out))
    }

    fn eval_call(&mut self, name: &str, args: &EvalArgs) -> Result<Val, String> {
        match name {
            "sin" => Ok(Val::Num(args.req_num(0, "x")?.sin())),
            "cos" => Ok(Val::Num(args.req_num(0, "x")?.cos())),
            "sqrt" => Ok(Val::Num(args.req_num(0, "x")?.max(0.0).sqrt())),
            "abs" => Ok(Val::Num(args.req_num(0, "x")?.abs())),
            "str" => match args.get_pos_or_kw(0, "val") {
                Some(Val::Num(n)) => {
                    if (n.fract()).abs() < 1e-9 {
                        Ok(Val::Str(format!("{}", *n as i64)))
                    } else {
                        Ok(Val::Str(format!("{n:.2}")))
                    }
                }
                Some(Val::Str(s)) => Ok(Val::Str(s.clone())),
                Some(Val::Bool(b)) => Ok(Val::Str(b.to_string())),
                other => Err(format!("str() unsupported argument {other:?}")),
            },
            "range" => {
                let pos_nums: Vec<i64> = args
                    .0
                    .iter()
                    .filter(|(k, _)| k.is_none())
                    .map(|(_, v)| match v {
                        Val::Num(n) => Ok(n.round() as i64),
                        other => Err(format!("range() expects integer arguments, got {other:?}")),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let (start, stop, step) = match pos_nums.as_slice() {
                    [stop] => (0, *stop, 1),
                    [start, stop] => (*start, *stop, 1),
                    [start, stop, step] => (*start, *stop, *step),
                    _ => return Err("range() expects 1, 2, or 3 arguments".to_string()),
                };
                if step == 0 {
                    return Err("range() step cannot be 0".to_string());
                }
                let mut seq = Vec::new();
                let mut cur = start;
                while (step > 0 && cur < stop) || (step < 0 && cur > stop) {
                    if seq.len() >= 10_000 {
                        return Err("range() exceeds 10,000 items limit".to_string());
                    }
                    seq.push(Val::Num(cur as f64));
                    cur += step;
                }
                Ok(Val::List(seq))
            }
            "canvas" => {
                let w = args.req_num(0, "w")?.max(1.0) as u32;
                let h = args.req_num(1, "h")?.max(1.0) as u32;
                let bg = args.color(2, "bg", Srgb8([15, 23, 42, 255]).to_premul_linear())?;
                let safe = args.num(3, "safe", 40.0)? as i32;
                let ppi = args.num(4, "ppi", 72.0)? as f32;
                self.scene.current.width = w;
                self.scene.current.height = h;
                self.scene.current.bg_color = bg;
                self.scene.current.safe_margin = safe.max(0);
                self.scene.current.resolution_ppi = (ppi.max(1.0), ppi.max(1.0));
                Ok(Val::Unit)
            }
            "guide" => {
                let pos = args.req_num(0, "pos")? as f32;
                let vertical = args.bool_val(1, "vertical", true)?;
                self.scene.current.guides.push(PsdGuide {
                    position_px: pos,
                    vertical,
                });
                Ok(Val::Unit)
            }
            "global_light" => {
                let angle = args.num(0, "angle", 120.0)? as f32;
                let alt = args.num(1, "alt", 30.0)? as f32;
                let visible = args.bool_val(2, "visible", true)?;
                self.scene.current.global_light_angle = angle;
                self.scene.current.global_light_altitude = alt.clamp(0.0, 90.0);
                self.scene.current.effects_visible = visible;
                Ok(Val::Unit)
            }
            "del" => {
                let target = args.str_val(0, "name", "")?;
                self.scene.delete_layer(&target);
                self.locals.remove(&target);
                Ok(Val::Unit)
            }
            "define_pattern" => {
                let name = args.str_val(0, "name", "Pattern")?;
                let src_val = args
                    .get_pos_or_kw(1, "tile")
                    .ok_or_else(|| "define_pattern() requires a tile layer or image path as argument 2".to_string())?;
                let w_opt = args.kw_only("w").map(val_as_f32).transpose()?.map(|v| v.max(1.0) as u32);
                let h_opt = args.kw_only("h").map(val_as_f32).transpose()?.map(|v| v.max(1.0) as u32);
                let id_opt = args
                    .kw_only("id")
                    .and_then(|v| if let Val::Str(s) = v { Some(s.clone()) } else { None });
                let surf = self.materialize_pattern_source(src_val, w_opt, h_opt)?;
                if let Val::LayerObj(ref l) = src_val {
                    if !l.name.is_empty() {
                        self.scene.delete_layer(&l.name);
                    }
                }
                let pat = PsdPattern::from_surface(name, id_opt.as_deref(), surf);
                let pid = pat.pattern_id.clone();
                self.scene.define_pattern(pat);
                Ok(Val::Str(pid))
            }
            "pattern_fill" => {
                let pat_arg = args
                    .get_pos_or_kw(0, "pattern")
                    .ok_or_else(|| "pattern_fill() requires pattern name/id, layer, or image path".to_string())?;
                let w = args
                    .kw_only("w")
                    .or_else(|| match args.get_pos_or_kw(1, "w") {
                        Some(v @ Val::Num(_)) => Some(v),
                        _ => None,
                    })
                    .map(val_as_f32)
                    .transpose()?
                    .map(|v| v.max(1.0) as u32)
                    .unwrap_or_else(|| self.scene.current.width.max(1));
                let h = args
                    .kw_only("h")
                    .or_else(|| match args.get_pos_or_kw(2, "h") {
                        Some(v @ Val::Num(_)) => Some(v),
                        _ => None,
                    })
                    .map(val_as_f32)
                    .transpose()?
                    .map(|v| v.max(1.0) as u32)
                    .unwrap_or_else(|| self.scene.current.height.max(1));
                let scale_pct = (args.num(3, "scale", 100.0)? as f32).clamp(1.0, 1000.0);
                let angle_deg = args.num(4, "angle", 0.0)? as f32;
                let phase = args.pair_f32(5, "phase", (0.0, 0.0))?;
                let align_with_layer = args.bool_val(6, "align", true)?;
                let linked = args.bool_val(7, "linked", true)?;
                let mut spec = self.resolve_or_register_pattern_spec(pat_arg)?;
                spec.scale_pct = scale_pct;
                spec.angle_deg = angle_deg;
                spec.phase = phase;
                spec.align_with_layer = align_with_layer;
                spec.linked = linked;
                let surf = render_pattern_fill_surface(w, h, 0, 0, None, &spec);
                let mut lyr = new_layer(LayerKind::Raster, surf);
                let mut meta = PsdLayerMeta::default();
                meta.pattern_fill = Some(spec);
                lyr.psd_meta = Some(Box::new(meta));
                Ok(Val::LayerObj(Box::new(lyr)))
            }
            "import_psd" => {
                let rel = args.str_val(0, "path", "")?;
                let resize_canvas = args.bool_val(1, "resize_canvas", true)?;
                let include_hidden = args.bool_val(2, "include_hidden", true)?;
                let extra_channels = args.bool_val(3, "extra_channels", false)?;
                let full = if Path::new(&rel).is_absolute() {
                    PathBuf::from(&rel)
                } else {
                    self.base_dir.join(&rel)
                };
                let names = import_psd_into_scene(
                    &mut self.scene,
                    &full,
                    resize_canvas,
                    include_hidden,
                    extra_channels,
                )?;
                for lname in names {
                    if let Some(layer_ref) = self.scene.find_layer(&lname).cloned() {
                        self.locals.insert(lname, Val::LayerObj(Box::new(layer_ref)));
                    }
                }
                Ok(Val::Unit)
            }
            "group" => {
                let list_val = args
                    .get_pos_or_kw(0, "layers")
                    .ok_or_else(|| "group() requires a list of layers `[l1, l2, ...]`".to_string())?;
                let isolated = args.bool_val(1, "isolated", false)?;
                let mut children = Vec::new();
                collect_layers_recursive(list_val, "child", false, &mut children);
                // Remove grouped named layers from root scene if they were previously auto-inserted, preventing double draw!
                for ch in &children {
                    if !ch.name.is_empty() {
                        self.scene.delete_layer(&ch.name);
                    }
                }
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Group { children, isolated },
                    TileSurface::new(1, 1),
                ))))
            }
            "anchor" => {
                let a = args.str_val(0, "name", "center")?;
                Ok(Val::Anchor(a))
            }
            "brush" => {
                let r = args.num(0, "r", 14.0)? as f32;
                let hard = args.num(1, "hard", 0.5)? as f32;
                let spacing = args.num(2, "spacing", 0.12)? as f32;
                let aspect = args.num(3, "aspect", 1.0)? as f32;
                let angle_deg = args.num(4, "angle", 0.0)? as f32;
                let jitter = args.num(5, "jitter", 0.0)? as f32;
                let seed = args.num(6, "seed", 1.0)? as u64;
                Ok(Val::Brush(BrushSpec {
                    radius: r,
                    hardness: hard,
                    spacing,
                    aspect,
                    angle_deg,
                    jitter,
                    seed,
                }))
            }
            "line" => {
                let p0 = args.pair_f32(0, "from", (0.0, 0.0))?;
                let p1 = args.pair_f32(1, "to", (100.0, 100.0))?;
                Ok(Val::PathSpec(PathVal::Explicit(vec![vec![p0, p1]])))
            }
            "spline" => {
                let pts_val = args
                    .get_pos_or_kw(0, "pts")
                    .ok_or_else(|| "spline() requires list of (x,y) points".to_string())?;
                let pts = val_as_pt_list(pts_val)?;
                Ok(Val::PathSpec(PathVal::Explicit(vec![sample_catmull_rom(&pts, 20)])))
            }
            "bezier" => {
                let p0 = args.pair_f32(0, "p0", (0.0, 0.0))?;
                let c1 = args.pair_f32(1, "c1", (30.0, 0.0))?;
                let c2 = args.pair_f32(2, "c2", (70.0, 100.0))?;
                let p3 = args.pair_f32(3, "p3", (100.0, 100.0))?;
                Ok(Val::PathSpec(PathVal::Explicit(vec![sample_cubic_bezier(p0, c1, c2, p3, 32)])))
            }
            "arc" => {
                let center = args.pair_f32(0, "center", (0.0, 0.0))?;
                let r = args.req_num(1, "r")? as f32;
                let a0 = args.num(2, "start", 0.0)? as f32;
                let a1 = args.num(3, "end", 180.0)? as f32;
                Ok(Val::PathSpec(PathVal::Explicit(vec![sample_arc(center, r, a0, a1, 36)])))
            }
            "along_alpha" => {
                let side = args.str_val(0, "side", "all")?;
                let offset = args.num(1, "offset", 0.0)? as f32;
                Ok(Val::PathSpec(PathVal::AlongAlpha { side, offset }))
            }
            "open" => {
                let rel = args.str_val(0, "path", "")?;
                let w_opt = args.kw_only("w").or_else(|| {
                    match args.get_pos_or_kw(1, "w") {
                        Some(v @ Val::Num(_)) => Some(v),
                        _ => None,
                    }
                }).map(val_as_f32).transpose()?.map(|v| v.max(1.0) as u32);
                let h_opt = args.kw_only("h").or_else(|| {
                    match args.get_pos_or_kw(2, "h") {
                        Some(v @ Val::Num(_)) => Some(v),
                        _ => None,
                    }
                }).map(val_as_f32).transpose()?.map(|v| v.max(1.0) as u32);
                let full = if Path::new(&rel).is_absolute() {
                    PathBuf::from(&rel)
                } else {
                    self.base_dir.join(&rel)
                };
                if let Some(layer_sel) = args.kw_only("layer") {
                    let doc = load_psd_file(&full)?;
                    let picked = match layer_sel {
                        Val::Str(q) => doc
                            .find_layer_by_path(q)
                            .cloned()
                            .ok_or_else(|| format!("PSD layer '{q}' not found in '{}'", full.display()))?,
                        Val::Num(idx) => {
                            let i = (*idx as usize).min(doc.layers.len().saturating_sub(1));
                            doc.layers
                                .get(i)
                                .cloned()
                                .ok_or_else(|| format!("PSD '{}' has no layers", full.display()))?
                        }
                        other => return Err(format!("open(..., layer=) expects layer name or index, got {other:?}")),
                    };
                    return Ok(Val::LayerObj(Box::new(picked)));
                }
                if let Some(ch_sel) = args.kw_only("channel") {
                    let doc = load_psd_file(&full)?;
                    let ch_surf = match ch_sel {
                        Val::Str(cname) => doc
                            .extra_channels
                            .iter()
                            .find(|c| c.name == *cname)
                            .map(|c| c.surface.clone())
                            .ok_or_else(|| format!("PSD extra channel '{cname}' not found in '{}'", full.display()))?,
                        Val::Num(idx) => doc
                            .extra_channels
                            .get(*idx as usize)
                            .map(|c| c.surface.clone())
                            .ok_or_else(|| format!("PSD extra channel index {idx} out of range"))?,
                        other => return Err(format!("open(..., channel=) expects channel name or index, got {other:?}")),
                    };
                    return Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Raster, ch_surf))));
                }
                let surf = load_image_file_sized(&full, w_opt, h_opt)?;
                Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Raster, surf))))
            }
            "brush_tex" => {
                let tip_surf = match args.get_pos_or_kw(0, "tip") {
                    Some(Val::Str(rel)) => {
                        let full = if Path::new(rel).is_absolute() {
                            PathBuf::from(rel)
                        } else {
                            self.base_dir.join(rel)
                        };
                        let r_hint = args.num(1, "r", 24.0)? as u32 * 2;
                        load_image_file_sized(&full, Some(r_hint.max(16)), None)?
                    }
                    Some(Val::LayerObj(l)) => l.surface.clone(),
                    other => return Err(format!("brush_tex() first argument must be file path or layer, got {other:?}")),
                };
                let r = args.num(1, "r", 24.0)? as f32;
                let spacing = args.num(2, "spacing", 0.25)? as f32;
                let angle_deg = args.num(3, "angle", 0.0)? as f32;
                let follow = args.bool_val(4, "follow", true)?;
                let alpha_mask = args.bool_val(5, "alpha_mask", false)?;
                let jitter = args.num(6, "jitter", 0.0)? as f32;
                let seed = args.num(7, "seed", 1.0)? as u64;
                Ok(Val::TexBrush(TextureBrushSpec {
                    tip: Arc::new(tip_surf),
                    radius: r,
                    spacing,
                    angle_deg,
                    follow_tangent: follow,
                    alpha_mask,
                    jitter,
                    seed,
                }))
            }
            "layer" => {
                let w = args.num(0, "w", self.scene.current.width as f64)? as u32;
                let h = args.num(1, "h", self.scene.current.height as f64)? as u32;
                let fill = args.color(2, "fill", PremulRgba::TRANSPARENT)?;
                let surf = TileSurface::new_filled(w, h, fill);
                Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Raster, surf))))
            }
            "noise_layer" => {
                let w = args.num(0, "w", self.scene.current.width as f64)?.max(1.0) as u32;
                let h = args.num(1, "h", self.scene.current.height as f64)?.max(1.0) as u32;
                let kind = ProceduralNoiseKind::parse(&args.str_val(2, "kind", "perlin")?)?;
                let scale = args.num(3, "scale", 32.0)? as f32;
                let octaves = args.num(4, "octaves", 4.0)? as u32;
                let persistence = args.num(5, "persistence", 0.5)? as f32;
                let lacunarity = args.num(6, "lacunarity", 2.0)? as f32;
                let seed = args.num(7, "seed", 1.0)? as u64;
                let low = args.color(8, "low", Srgb8::BLACK.to_premul_linear())?;
                let high = args.color(9, "high", Srgb8::WHITE.to_premul_linear())?;
                let tileable = args.bool_val(10, "tileable", false)?;
                let surf = render_procedural_noise_surface(
                    w,
                    h,
                    kind,
                    scale,
                    octaves,
                    persistence,
                    lacunarity,
                    seed,
                    low,
                    high,
                    tileable,
                );
                Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Raster, surf))))
            }
            "dynamics" => {
                let mut spec = if let Some(Val::Str(preset)) = args.get_pos_or_kw(0, "preset") {
                    PaintDynamicsSpec::from_preset(preset)?
                } else {
                    PaintDynamicsSpec::default()
                };
                if let Some(v) = args.kw_only("pressure_size") {
                    spec.pressure_size = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("pressure_opacity") {
                    spec.pressure_opacity = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("pressure_hardness") {
                    spec.pressure_hardness = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("velocity_size") {
                    spec.velocity_size = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("velocity_opacity") {
                    spec.velocity_opacity = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("fade_size") {
                    spec.fade_size = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("fade_opacity") {
                    spec.fade_opacity = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("fade_px") {
                    spec.fade_px = val_as_f32(v)?.max(1.0);
                }
                if let Some(Val::Str(s)) = args.kw_only("fade_repeat") {
                    spec.fade_repeat = FadeRepeat::parse(s)?;
                }
                if let Some(v) = args.kw_only("random_size") {
                    spec.random_size = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("random_opacity") {
                    spec.random_opacity = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("random_hardness") {
                    spec.random_hardness = val_as_f32(v)?;
                }
                if let Some(v) = args.kw_only("random_angle") {
                    spec.random_angle = val_as_f32(v)?;
                }
                if let Some(Val::Bool(b)) = args.kw_only("direction_angle") {
                    spec.direction_angle = *b;
                }
                if let Some(v) = args.kw_only("scatter") {
                    spec.scatter = val_as_f32(v)?.max(0.0);
                }
                if let Some(pc) = args.kw_only("pressure_curve") {
                    spec.pressure_curve = val_as_pt_list(pc)?;
                }
                if let Some(cs) = args.kw_only("color_stops") {
                    spec.color_stops = parse_color_stops_val(cs)?;
                }
                if let Some(Val::Str(src_s)) = args.kw_only("color_src") {
                    spec.color_source = DynamicsSource::parse(src_s)?;
                }
                Ok(Val::Dynamics(spec))
            }
            "rect" => {
                let w = args.req_num(0, "w")? as u32;
                let h = args.req_num(1, "h")? as u32;
                let radius = args.num(2, "radius", 0.0)? as f32;
                let fill = if args.kw_only("fill").is_some() {
                    args.opt_color("fill")?
                } else {
                    Some(Srgb8::WHITE.to_premul_linear())
                };
                let stroke = args.opt_color("stroke")?;
                let sw = args.num(5, "sw", if stroke.is_some() { 2.0 } else { 0.0 })? as f32;
                let surf = render_rounded_rect(w, h, radius, fill, stroke, sw);
                Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Shape, surf))))
            }
            "ellipse" => {
                let rx = args.req_num(0, "rx")? as f32;
                let ry = args.num(1, "ry", rx as f64)? as f32;
                let fill = args.color(2, "fill", Srgb8::WHITE.to_premul_linear())?;
                let surf = render_ellipse(rx, ry, fill);
                Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Shape, surf))))
            }
            "gradient" => {
                let kind = args.str_val(0, "kind", "linear")?;
                let w = args.num(1, "w", self.scene.current.width as f64)? as u32;
                let h = args.num(2, "h", self.scene.current.height as f64)? as u32;
                let from = args.pair_f32(3, "from", (0.0, 0.0))?;
                let to = args.pair_f32(4, "to", (w as f32, 0.0))?;
                let stops_val = args
                    .get_pos_or_kw(5, "stops")
                    .ok_or_else(|| "gradient() requires stops=[(0,\"#hex\"), (1,\"#hex\")]".to_string())?;
                let mut stops = Vec::new();
                if let Val::List(items) | Val::Tuple(items) = stops_val {
                    for it in items {
                        if let Val::Tuple(pair) | Val::List(pair) = it {
                            if pair.len() == 2 {
                                let t = val_as_f32(&pair[0])?;
                                let c_str = match &pair[1] {
                                    Val::Str(s) => s,
                                    o => return Err(format!("Stop color must be hex string, got {o:?}")),
                                };
                                stops.push((t, Srgb8::parse(c_str)?.to_premul_linear()));
                            }
                        }
                    }
                }
                let surf = render_gradient(w, h, kind.eq_ignore_ascii_case("radial"), from, to, &stops);
                Ok(Val::LayerObj(Box::new(new_layer(LayerKind::Shape, surf))))
            }
            "span" => {
                let raw_text = args.str_val(0, "text", "")?;
                let mut font = args.str_val(1, "font", "cjk")?;
                if !font.is_empty() && is_sfnt_extension(Path::new(&font)) && !Path::new(&font).is_absolute() {
                    let candidate = self.base_dir.join(&font);
                    if candidate.exists() {
                        font = candidate.to_string_lossy().into_owned();
                    }
                }
                let size = args.num(2, "size", 32.0)? as f32;
                let weight = args.num(3, "weight", 600.0)? as u16;
                let color = args.color(4, "color", Srgb8::WHITE.to_premul_linear())?;
                let italic = args.bool_val(5, "italic", false)?;
                let underline = args.bool_val(6, "underline", false)?;
                let strike = args.bool_val(7, "strike", false)?
                    || args.kw_only("strikethrough").is_some_and(|v| matches!(v, Val::Bool(true)));
                let letter_spacing = args
                    .kw_only("letter_spacing")
                    .or_else(|| args.kw_only("tracking"))
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or_else(|| args.num(8, "letter_spacing", 0.0).unwrap_or(0.0) as f32);
                Ok(Val::TextSpan(TextSpanSpec {
                    text: raw_text,
                    font_name: font,
                    px_size: size,
                    weight,
                    italic,
                    underline,
                    strikethrough: strike,
                    color,
                    letter_spacing,
                }))
            }
            "rich_text" => {
                let spans_arg = args
                    .get_pos_or_kw(0, "spans")
                    .ok_or_else(|| "rich_text() requires `[span(...), ...]` list as first argument".to_string())?;
                let def_span = TextSpanSpec::default();
                let spans = extract_span_specs(spans_arg, &def_span)?;
                let max_ext = args
                    .kw_only("max_w")
                    .or_else(|| args.kw_only("max_h"))
                    .map(val_as_f32)
                    .transpose()?;
                let line_h = args.num(2, "line_h", 1.22)? as f32;
                let align = TextAlign::parse(&args.str_val(3, "align", "left")?)?;
                let vertical = args.bool_val(4, "vertical", false)?;
                let lyr = build_editable_psd_rich_text_layer(&spans, max_ext, line_h, align, vertical);
                Ok(Val::LayerObj(Box::new(lyr)))
            }
            "text_path" => {
                let mut font = args.str_val(2, "font", "cjk")?;
                if !font.is_empty() && is_sfnt_extension(Path::new(&font)) && !Path::new(&font).is_absolute() {
                    let candidate = self.base_dir.join(&font);
                    if candidate.exists() {
                        font = candidate.to_string_lossy().into_owned();
                    }
                }
                let size = args.num(3, "size", 32.0)? as f32;
                let weight = args.num(4, "weight", 600.0)? as u16;
                let color = args.color(5, "color", Srgb8::WHITE.to_premul_linear())?;
                let letter_spacing = args
                    .kw_only("letter_spacing")
                    .or_else(|| args.kw_only("tracking"))
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or_else(|| args.num(6, "letter_spacing", 0.0).unwrap_or(0.0) as f32);
                let align = TextAlign::parse(&args.str_val(7, "align", "center")?)?;
                let offset = args.num(8, "offset", 0.0)? as f32;
                let baseline_shift = args.num(9, "baseline_shift", 0.0)? as f32;
                let italic = args.bool_val(10, "italic", false)?;
                let underline = args.bool_val(11, "underline", false)?;
                let strike = args.bool_val(12, "strike", false)?;
                let def_span = TextSpanSpec {
                    text: String::new(),
                    font_name: font,
                    px_size: size,
                    weight,
                    italic,
                    underline,
                    strikethrough: strike,
                    color,
                    letter_spacing,
                };
                let first_arg = args
                    .get_pos_or_kw(0, "text")
                    .ok_or_else(|| "text_path() requires text string or `[span(...), ...]`".to_string())?;
                let spans = extract_span_specs(first_arg, &def_span)?;
                let dummy_surf = TileSurface::new(
                    self.scene.current.width.max(1),
                    self.scene.current.height.max(1),
                );
                let chains = extract_path_val_at(args, 1, "path", &dummy_surf)?;
                let lyr = build_text_on_path_layer(&spans, &chains, align, offset, baseline_shift);
                Ok(Val::LayerObj(Box::new(lyr)))
            }
            "text" => {
                let mut font = args.str_val(1, "font", "cjk")?;
                if !font.is_empty() && is_sfnt_extension(Path::new(&font)) && !Path::new(&font).is_absolute() {
                    let candidate = self.base_dir.join(&font);
                    if candidate.exists() {
                        font = candidate.to_string_lossy().into_owned();
                    }
                }
                let size = args.num(2, "size", 32.0)? as f32;
                let weight = args.num(3, "weight", 600.0)? as u16;
                let color = args.color(4, "color", Srgb8::WHITE.to_premul_linear())?;
                let max_ext = args
                    .kw_only("max_w")
                    .or_else(|| args.kw_only("max_h"))
                    .map(val_as_f32)
                    .transpose()?;
                let line_h = args.num(6, "line_h", 1.22)? as f32;
                let align = TextAlign::parse(&args.str_val(7, "align", "left")?)?;
                let italic = args.bool_val(8, "italic", false)?;
                let letter_spacing = args
                    .kw_only("letter_spacing")
                    .or_else(|| args.kw_only("tracking"))
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or_else(|| args.num(9, "letter_spacing", 0.0).unwrap_or(0.0) as f32);
                let vertical = args.bool_val(10, "vertical", false)?;
                let underline = args.bool_val(11, "underline", false)?;
                let strike = args.bool_val(12, "strike", false)?;
                let def_span = TextSpanSpec {
                    text: String::new(),
                    font_name: font,
                    px_size: size,
                    weight,
                    italic,
                    underline,
                    strikethrough: strike,
                    color,
                    letter_spacing,
                };
                let first_arg = args.get_pos_or_kw(0, "text").cloned().unwrap_or(Val::Str(String::new()));
                let spans = extract_span_specs(&first_arg, &def_span)?;

                if let Some(path_v) = args.kw_only("path") {
                    let dummy_surf = TileSurface::new(
                        self.scene.current.width.max(1),
                        self.scene.current.height.max(1),
                    );
                    let chains = resolve_path_val(path_v, &dummy_surf)?;
                    let offset = args.kw_only("offset").map(val_as_f32).transpose()?.unwrap_or(0.0);
                    let baseline_shift = args
                        .kw_only("baseline_shift")
                        .map(val_as_f32)
                        .transpose()?
                        .unwrap_or(0.0);
                    let lyr = build_text_on_path_layer(&spans, &chains, align, offset, baseline_shift);
                    return Ok(Val::LayerObj(Box::new(lyr)));
                }

                let lyr = build_editable_psd_rich_text_layer(&spans, max_ext, line_h, align, vertical);
                Ok(Val::LayerObj(Box::new(lyr)))
            }
            "adj_levels" => {
                let b0 = args.num(0, "black", 0.0)? as f32;
                let g0 = args.num(1, "gamma", 1.0)? as f32;
                let w0 = args.num(2, "white", 255.0)? as f32;
                let ob0 = args.num(3, "out_black", 0.0)? as f32;
                let ow0 = args.num(4, "out_white", 255.0)? as f32;
                let mut spec = PsdLevelsSpec::default();
                spec.channels[0] = LevelsChannel {
                    in_floor: b0.clamp(0.0, 253.0),
                    in_ceil: w0.clamp(2.0, 255.0),
                    out_floor: ob0.clamp(0.0, 255.0),
                    out_ceil: ow0.clamp(0.0, 255.0),
                    gamma: g0.clamp(0.10, 9.99),
                };
                for (ci, kw) in [(1_usize, "r"), (2, "g"), (3, "b")] {
                    if let Some(Val::Tuple(v) | Val::List(v)) = args.kw_only(kw) {
                        if v.len() >= 3 {
                            spec.channels[ci] = LevelsChannel {
                                in_floor: val_as_f32(&v[0])?.clamp(0.0, 253.0),
                                gamma: val_as_f32(&v[1])?.clamp(0.10, 9.99),
                                in_ceil: val_as_f32(&v[2])?.clamp(2.0, 255.0),
                                out_floor: if v.len() >= 4 { val_as_f32(&v[3])?.clamp(0.0, 255.0) } else { 0.0 },
                                out_ceil: if v.len() >= 5 { val_as_f32(&v[4])?.clamp(0.0, 255.0) } else { 255.0 },
                            };
                        }
                    }
                }
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::Levels(spec),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_curves" => {
                let mut spec = PsdCurvesSpec::default();
                if let Some(pts_v) = args.get_pos_or_kw(0, "pts") {
                    spec.curves[0] = val_as_pt_list(pts_v)?;
                }
                for (ci, kw) in [(1_usize, "r"), (2, "g"), (3, "b")] {
                    if let Some(ch_v) = args.kw_only(kw) {
                        spec.curves[ci] = val_as_pt_list(ch_v)?;
                    }
                }
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::Curves(spec),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_hsl" => {
                let h = args.num(0, "h", 0.0)? as f32;
                let s = args.num(1, "s", 0.0)? as f32;
                let l = args.num(2, "l", 0.0)? as f32;
                let is_colorize = args.bool_val(3, "colorize", false)?;
                let mut spec = PsdHueSatSpec::default();
                if is_colorize {
                    spec.is_colorize = true;
                    spec.colorize = [h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(-1.0, 1.0)];
                } else {
                    spec.master = [h.clamp(-180.0, 180.0), s.clamp(-1.0, 1.0), l.clamp(-1.0, 1.0)];
                }
                for (ri, kw) in [
                    (0_usize, "reds"),
                    (1, "yellows"),
                    (2, "greens"),
                    (3, "cyans"),
                    (4, "blues"),
                    (5, "magentas"),
                ] {
                    if let Some(Val::Tuple(v) | Val::List(v)) = args.kw_only(kw) {
                        if v.len() == 3 {
                            spec.ranges[ri] = [
                                val_as_f32(&v[0])?.clamp(-180.0, 180.0),
                                val_as_f32(&v[1])?.clamp(-1.0, 1.0),
                                val_as_f32(&v[2])?.clamp(-1.0, 1.0),
                            ];
                        }
                    }
                }
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::HueSaturation(spec),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_color_balance" => {
                let sh = parse_rgb_triplet(args.kw_only("shadows"))?;
                let mid = parse_rgb_triplet(args.kw_only("midtones"))?;
                let hi = parse_rgb_triplet(args.kw_only("highlights"))?;
                let preserve_luminosity = args.bool_val(3, "preserve_lum", true)?;
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::ColorBalance(PsdColorBalanceSpec {
                            shadows: sh,
                            midtones: mid,
                            highlights: hi,
                            preserve_luminosity,
                        }),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_channel_mixer" => {
                let monochrome = args.bool_val(0, "mono", false)?;
                let parse_row = |opt: Option<&Val>, def: [f32; 4]| -> Result<[f32; 4], String> {
                    if let Some(Val::Tuple(v) | Val::List(v)) = opt {
                        let r = if !v.is_empty() { val_as_f32(&v[0])? } else { def[0] };
                        let g = if v.len() >= 2 { val_as_f32(&v[1])? } else { def[1] };
                        let b = if v.len() >= 3 { val_as_f32(&v[2])? } else { def[2] };
                        let c = if v.len() >= 4 { val_as_f32(&v[3])? } else { def[3] };
                        Ok([r, g, b, c])
                    } else {
                        Ok(def)
                    }
                };
                let red = parse_row(
                    args.kw_only("r"),
                    if monochrome { [0.4, 0.4, 0.2, 0.0] } else { [1.0, 0.0, 0.0, 0.0] },
                )?;
                let green = parse_row(args.kw_only("g"), [0.0, 1.0, 0.0, 0.0])?;
                let blue = parse_row(args.kw_only("b"), [0.0, 0.0, 1.0, 0.0])?;
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::ChannelMixer(PsdChannelMixerSpec {
                            monochrome,
                            red,
                            green,
                            blue,
                        }),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_exposure" => {
                let exposure = args.num(0, "exp", 0.0)? as f32;
                let offset = args.num(1, "offset", 0.0)? as f32;
                let gamma_correction = args.num(2, "gamma", 1.0)? as f32;
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::Exposure(PsdExposureSpec {
                            exposure,
                            offset,
                            gamma_correction,
                        }),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_photo_filter" => {
                let color = args.color(0, "color", Srgb8([236, 138, 0, 255]).to_premul_linear())?;
                let density = (args.num(1, "density", 0.25)? as f32).clamp(0.0, 1.0);
                let preserve_luminosity = args.bool_val(2, "preserve_lum", true)?;
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::PhotoFilter(PsdPhotoFilterSpec {
                            color,
                            density,
                            preserve_luminosity,
                        }),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_black_white" => {
                let mut spec = PsdBlackWhiteSpec::default();
                for (i, kw) in ["reds", "yellows", "greens", "cyans", "blues", "magentas"].iter().enumerate() {
                    if let Some(v) = args.kw_only(kw) {
                        spec.weights[i] = val_as_f32(v)?;
                    }
                }
                if let Some(tc) = args.opt_color("tint")? {
                    spec.use_tint = true;
                    spec.tint_color = tc;
                }
                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Adjustment {
                        spec: AdjustmentSpec::BlackWhite(spec),
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            "adj_invert" => Ok(Val::LayerObj(Box::new(new_layer(
                LayerKind::Adjustment {
                    spec: AdjustmentSpec::Invert,
                },
                TileSurface::new(1, 1),
            )))),
            "vmask_ellipse" => {
                let cw = f64::from(self.scene.current.width.max(1));
                let ch = f64::from(self.scene.current.height.max(1));
                let cx = args.req_num(0, "cx")? / cw;
                let cy = args.req_num(1, "cy")? / ch;
                let rx = args.req_num(2, "rx")?.abs() / cw;
                let ry = args.req_num(3, "ry")?.abs() / ch;
                let op = parse_vec_path_op(&args.str_val(4, "op", "combine")?);
                Ok(Val::VecSubpath(bezier_ellipse_subpath(cx, cy, rx, ry, op)))
            }
            "vmask_rect" => {
                let cw = f64::from(self.scene.current.width.max(1));
                let ch = f64::from(self.scene.current.height.max(1));
                let x = args.req_num(0, "x")?;
                let y = args.req_num(1, "y")?;
                let w = args.req_num(2, "w")?.max(1.0);
                let h = args.req_num(3, "h")?.max(1.0);
                let r = args.num(4, "radius", 0.0)?.max(0.0).min(0.5 * w.min(h));
                let op = parse_vec_path_op(&args.str_val(5, "op", "combine")?);
                Ok(Val::VecSubpath(build_rounded_rect_subpath(x, y, w, h, r, cw, ch, op)))
            }
            "vmask_bezier" => {
                let cw = f64::from(self.scene.current.width.max(1));
                let ch = f64::from(self.scene.current.height.max(1));
                let knots_v = args
                    .get_pos_or_kw(0, "knots")
                    .ok_or_else(|| "vmask_bezier() requires knots list".to_string())?;
                let closed = args.bool_val(1, "closed", true)?;
                let op = parse_vec_path_op(&args.str_val(2, "op", "combine")?);
                let sp = parse_custom_bezier_subpath(knots_v, cw, ch, closed, op)?;
                Ok(Val::VecSubpath(sp))
            }
            "badge_pill" => {
                let label = args.str_val(0, "text", "")?;
                let bg = args.color(1, "bg", Srgb8([56, 189, 248, 40]).to_premul_linear())?;
                let fg = args.color(2, "fg", Srgb8([56, 189, 248, 255]).to_premul_linear())?;
                let stroke = args.opt_color("stroke")?;
                let size = args.num(4, "size", 18.0)? as f32;
                let pad_f = args.pair_f32(5, "pad", (16.0, 8.0))?;
                let pad_x = pad_f.0.max(2.0) as u32;
                let pad_y = pad_f.1.max(2.0) as u32;

                let mut txt_layer = build_editable_psd_text_layer(
                    &label,
                    "cjk",
                    size,
                    700,
                    false,
                    fg,
                    None,
                    1.15,
                    TextAlign::Left,
                );
                txt_layer.name = "胶囊文字".to_string();
                let bbox = txt_layer
                    .surface
                    .content_bbox(0.02)
                    .unwrap_or([0, 0, txt_layer.surface.width as i32, txt_layer.surface.height as i32]);
                let tw = bbox[2].max(1) as u32;
                let th = bbox[3].max(1) as u32;
                let pill_w = tw + pad_x * 2;
                let pill_h = th + pad_y * 2;
                let sw = if stroke.is_some() { 1.5 } else { 0.0 };
                let mut pill_bg = new_layer(
                    LayerKind::Shape,
                    render_rounded_rect(pill_w, pill_h, pill_h as f32 * 0.5, Some(bg), stroke, sw),
                );
                pill_bg.name = "胶囊底框".to_string();

                let ox = (pill_w as i32 - tw as i32) / 2 - bbox[0];
                let oy = (pill_h as i32 - th as i32) / 2 - bbox[1];
                txt_layer.translate(ox, oy);

                Ok(Val::LayerObj(Box::new(new_layer(
                    LayerKind::Group {
                        children: vec![pill_bg, txt_layer],
                        isolated: false,
                    },
                    TileSurface::new(1, 1),
                ))))
            }
            other => Err(format!("Unknown function or macro '{other}'")),
        }
    }

    fn eval_pipe_op(&mut self, mut layer: Layer, op: &str, args: &EvalArgs) -> Result<Layer, String> {
        // Raster-mutating ops on a Group layer materialize the group's children into `layer.surface` first!
        let requires_raster_bake = !matches!(
            op,
            "named"
                | "move"
                | "translate"
                | "place"
                | "below"
                | "above"
                | "beside"
                | "inside"
                | "opacity"
                | "fill_opacity"
                | "blend"
                | "clip_to"
                | "clip_group"
                | "knockout"
                | "color_tag"
                | "vmask"
                | "fx_shadow"
                | "fx_inner_shadow"
                | "fx_outer_glow"
                | "fx_inner_glow"
                | "fx_stroke"
                | "fx_color_overlay"
                | "fx_pattern_overlay"
                | "fx_grad_overlay"
                | "fx_bevel"
                | "fx_satin"
        );
        if requires_raster_bake && matches!(layer.kind, LayerKind::Group { .. }) {
            CanvasScene::bake_group_surface(&mut layer);
        }

        match op {
            "move" | "translate" => {
                let dx = args.req_num(0, "dx")? as i32;
                let dy = args.req_num(1, "dy")? as i32;
                layer.translate_on_canvas(dx, dy, self.scene.current.width, self.scene.current.height);
            }
            "named" => {
                layer.name = args.str_val(0, "name", "")?;
            }
            "clip_to" => {
                let base_name = match args.get_pos_or_kw(0, "base") {
                    None => "@prev".to_string(),
                    Some(Val::LayerObj(l)) => {
                        if l.name.is_empty() { "@prev".to_string() } else { l.name.clone() }
                    }
                    Some(Val::Str(s)) => s.clone(),
                    other => return Err(format!("clip_to() requires a target layer name or empty (), got {other:?}")),
                };
                layer.clip_to = Some(base_name);
            }
            "fit" => {
                let w = args.req_num(0, "w")? as u32;
                let h = args.req_num(1, "h")? as u32;
                let mode = args.str_val(2, "mode", "cover")?;
                layer.surface = fit_surface(&layer.surface, w, h, mode != "contain");
            }
            "resize" => {
                let w_opt = args.kw_only("w").or_else(|| args.get_pos_or_kw(0, "w")).map(val_as_f32).transpose()?;
                let h_opt = args.kw_only("h").or_else(|| {
                    // Only treat pos 1 as height if it's numeric
                    match args.get_pos_or_kw(1, "h") {
                        Some(v @ Val::Num(_)) => Some(v),
                        _ => None,
                    }
                }).map(val_as_f32).transpose()?;
                let filter = args.str_val(2, "filter", "lanczos")?;
                let aspect = layer.surface.width as f32 / layer.surface.height.max(1) as f32;
                let (tw, th) = match (w_opt, h_opt) {
                    (Some(w), Some(h)) => (w as u32, h as u32),
                    (Some(w), None) => (w as u32, (w / aspect).round() as u32),
                    (None, Some(h)) => ((h * aspect).round() as u32, h as u32),
                    (None, None) => return Err("resize() requires w= or h=".to_string()),
                };
                layer.surface = if filter.eq_ignore_ascii_case("bilinear") {
                    resize_bilinear(&layer.surface, tw, th)
                } else {
                    resize_lanczos3(&layer.surface, tw, th)
                };
            }
            "perspective" => {
                let pts_val = args
                    .get_pos_or_kw(0, "quad")
                    .ok_or_else(|| "perspective() requires 4 destination points [(x0,y0),(x1,y1),(x2,y2),(x3,y3)]".to_string())?;
                let pts = val_as_pt_list(pts_val)?;
                if pts.len() != 4 {
                    return Err(format!("perspective() requires exactly 4 quad points, got {}", pts.len()));
                }
                let (warped, ox, oy) = perspective_warp(&layer.surface, [pts[0], pts[1], pts[2], pts[3]])?;
                layer.surface = warped;
                layer.x = ox;
                layer.y = oy;
            }
            "on_path" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let align = TextAlign::parse(&args.str_val(1, "align", "center")?)?;
                let offset = args.num(2, "offset", 0.0)? as f32;
                let baseline_shift = args.num(3, "baseline_shift", 0.0)? as f32;
                if let Some(spans) = layer
                    .psd_meta
                    .as_ref()
                    .and_then(|m| m.text_info.as_ref())
                    .map(|ti| ti.to_span_specs(1.0))
                    .filter(|s| !s.is_empty())
                {
                    let res = render_text_along_path(&spans, &chains, align, offset, baseline_shift);
                    layer.surface = res.output.surface;
                    layer.x = res.offset_x;
                    layer.y = res.offset_y;
                    layer.telemetry.resolved_font = res.output.resolved_font;
                    layer.telemetry.font_fallback_note = res.output.fallback_note;
                    layer.telemetry.missing_glyphs = res.output.missing_glyphs;
                } else {
                    let (warped, ox, oy) = warp_surface_along_path(
                        &layer.surface,
                        &chains,
                        align,
                        offset,
                        baseline_shift,
                    );
                    layer.surface = warped;
                    layer.x = ox;
                    layer.y = oy;
                }
            }
            "lineart_fill" => {
                let seeds_val = args
                    .get_pos_or_kw(0, "seed")
                    .ok_or_else(|| "lineart_fill() requires `(x, y)` or `[(x1,y1), ...]` seed argument".to_string())?;
                let seeds: Vec<(i32, i32)> = match seeds_val {
                    Val::Tuple(p) if p.len() == 2 && matches!(p[0], Val::Num(_)) => {
                        vec![(val_as_f32(&p[0])?.round() as i32, val_as_f32(&p[1])?.round() as i32)]
                    }
                    other => val_as_pt_list(other)?
                        .into_iter()
                        .map(|(x, y)| (x.round() as i32, y.round() as i32))
                        .collect(),
                };
                let fill_color = args.color(1, "color", Srgb8([56, 189, 248, 255]).to_premul_linear())?;
                let max_gap = args.num(2, "max_gap", 16.0)?.max(0.0) as u32;
                let thresh = args.num(3, "thresh", 0.30)? as f32;
                let grow = args.num(4, "grow", 2.0)?.max(0.0) as u32;
                let detect_mode = LineArtDetectMode::parse(&args.str_val(5, "mode", "auto")?)?;
                let blend_mode = BlendMode::parse(&args.str_val(6, "blend", "normal")?)?;
                let merged = args.bool_val(7, "merged", false)?;

                let ref_surf_opt: Option<TileSurface> = if let Some(rv) = args.kw_only("ref") {
                    Some(self.resolve_layer_surface_arg(rv, "ref")?)
                } else if merged {
                    Some(self.scene.flatten())
                } else {
                    None
                };

                if let Some(ref rsurf) = ref_surf_opt {
                    lineart_bucket_fill(
                        &mut layer.surface,
                        rsurf,
                        &seeds,
                        fill_color,
                        thresh,
                        max_gap,
                        grow,
                        detect_mode,
                        blend_mode,
                    );
                } else {
                    let snap = layer.surface.clone();
                    lineart_bucket_fill(
                        &mut layer.surface,
                        &snap,
                        &seeds,
                        fill_color,
                        thresh,
                        max_gap,
                        grow,
                        detect_mode,
                        blend_mode,
                    );
                }
            }
            "magic_wand" => {
                let seed = args.pair_f32(0, "seed", (0.0, 0.0))?;
                let tol = args.num(1, "tol", 0.12)? as f32;
                let feather = args.num(2, "feather", 1.0)? as f32;
                layer.surface = magic_wand_mask(&layer.surface, (seed.0 as i32, seed.1 as i32), tol, feather);
            }
            "wand_cut" => {
                let seed = args.pair_f32(0, "seed", (0.0, 0.0))?;
                let tol = args.num(1, "tol", 0.12)? as f32;
                let feather = args.num(2, "feather", 1.0)? as f32;
                layer.surface = wand_cutout(&layer.surface, (seed.0 as i32, seed.1 as i32), tol, feather);
            }
            "select_color" => {
                let target = args.color(0, "color", Srgb8::WHITE.to_premul_linear())?;
                let tol = args.num(1, "tol", 0.15)? as f32;
                let feather = args.num(2, "feather", 1.0)? as f32;
                layer.surface = select_by_color_mask(&layer.surface, target, tol, feather);
            }
            "color_cut" => {
                let target = args.color(0, "color", Srgb8::WHITE.to_premul_linear())?;
                let tol = args.num(1, "tol", 0.15)? as f32;
                let feather = args.num(2, "feather", 1.0)? as f32;
                let m = select_by_color_mask(&layer.surface, target, tol, feather);
                layer.surface = apply_mask(&layer.surface, &m, true, 0.0);
            }
            "chroma_key" => {
                let key = args.color(0, "color", Srgb8([0, 255, 0, 255]).to_premul_linear())?;
                let tol = args.num(1, "tol", 0.20)? as f32;
                let soft = args.num(2, "soft", 0.08)? as f32;
                let despill = args.num(3, "despill", 0.80)? as f32;
                layer.surface = apply_chroma_key(&layer.surface, key, tol, soft, despill);
            }
            "grow" => {
                let px = args.req_num(0, "px")? as f32;
                layer.surface = morph_alpha(&layer.surface, px.max(0.0));
            }
            "shrink" => {
                let px = args.req_num(0, "px")? as f32;
                layer.surface = morph_alpha(&layer.surface, -px.max(0.0));
            }
            "border" => {
                let px = args.req_num(0, "px")? as f32;
                let col = args.opt_color("color")?;
                layer.surface = border_alpha(&layer.surface, px, col);
            }
            "color_balance" => {
                let sh = parse_rgb_triplet(args.kw_only("shadows"))?;
                let mid = parse_rgb_triplet(args.kw_only("midtones"))?;
                let hi = parse_rgb_triplet(args.kw_only("highlights"))?;
                let preserve = args.bool_val(3, "preserve_lum", true)?;
                layer.surface = apply_color_balance(&layer.surface, sh, mid, hi, preserve);
            }
            "vignette" => {
                let strength = args.num(0, "strength", 0.45)? as f32;
                let radius = args.num(1, "radius", 0.72)? as f32;
                layer.surface = apply_vignette(&layer.surface, strength, radius);
            }
            "grain" => {
                let amt = args.num(0, "amt", 0.025)? as f32;
                let seed = args.num(1, "seed", 42.0)? as u64;
                layer.surface = apply_film_grain(&layer.surface, amt, seed);
            }
            "warp" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let r = args.num(1, "r", 36.0)? as f32;
                let strength = args.num(2, "strength", 0.55)? as f32;
                let mode = args.str_val(3, "mode", "push")?;
                paint_warp(&mut layer.surface, &chains, r, strength, &mode, &mut layer.telemetry);
            }
            "crop" => {
                let x = args.req_num(0, "x")? as i32;
                let y = args.req_num(1, "y")? as i32;
                let w = args.req_num(2, "w")? as u32;
                let h = args.req_num(3, "h")? as u32;
                layer.surface = crop_surface(&layer.surface, x, y, w, h);
            }
            "flip" => {
                let axis = args.str_val(0, "axis", "x")?;
                layer.surface = flip_surface(&layer.surface, axis != "y");
            }
            "rot" | "rotate" => {
                let deg = args.req_num(0, "deg")? as f32;
                layer.surface = rotate_surface(&layer.surface, deg);
            }
            "place" => {
                let cw = self.scene.current.width;
                let ch = self.scene.current.height;
                let (target_x, target_y, is_bbox_target) = if let Some(at_val) = args.get_pos_or_kw(0, "at") {
                    match at_val {
                        Val::Anchor(anc) | Val::Str(anc) => {
                            let dx = args.num(1, "dx", 0.0)? as i32;
                            let dy = args.num(2, "dy", 0.0)? as i32;
                            let (px, py) = self.scene.resolve_layer_anchor(&layer, anc, dx, dy)?;
                            (px, py, false)
                        }
                        Val::Tuple(pt) if pt.len() == 2 => {
                            (val_as_f32(&pt[0])? as i32, val_as_f32(&pt[1])? as i32, true)
                        }
                        Val::Num(nx) => {
                            (*nx as i32, args.req_num(1, "y")? as i32, true)
                        }
                        other => return Err(format!("Invalid place() target {other:?}")),
                    }
                } else {
                    (args.req_num(0, "x")? as i32, args.req_num(1, "y")? as i32, false)
                };
                if matches!(layer.kind, LayerKind::Group { .. }) && layer.surface.allocated_tile_count() == 0 {
                    let [cur_bx, cur_by, _, _] = layer.canvas_bbox_with_doc(cw, ch);
                    let dx = if is_bbox_target { target_x - cur_bx } else { target_x - layer.x - cur_bx };
                    let dy = if is_bbox_target { target_y - cur_by } else { target_y - layer.y - cur_by };
                    layer.translate_on_canvas(dx, dy, cw, ch);
                } else if is_bbox_target {
                    let [cur_bx, cur_by, _, _] = layer.canvas_bbox_with_doc(cw, ch);
                    let local_bx = cur_bx - layer.x;
                    let local_by = cur_by - layer.y;
                    let new_x = target_x - local_bx;
                    let new_y = target_y - local_by;
                    let dx = new_x - layer.x;
                    let dy = new_y - layer.y;
                    layer.translate_on_canvas(dx, dy, cw, ch);
                } else {
                    let dx = target_x - layer.x;
                    let dy = target_y - layer.y;
                    layer.translate_on_canvas(dx, dy, cw, ch);
                }
            }
            "below" | "above" | "beside" | "inside" => {
                let ref_name = match args.get_pos_or_kw(0, "ref") {
                    Some(Val::LayerObj(l)) => l.name.clone(),
                    Some(Val::Str(s)) => s.clone(),
                    other => return Err(format!("{op}() requires a reference layer name, got {other:?}")),
                };
                let gap = if op == "inside" {
                    args.num(1, "pad", 20.0)? as i32
                } else {
                    args.num(1, "gap", 16.0)? as i32
                };
                let align = args.str_val(2, "align", "left")?;
                let cw = self.scene.current.width;
                let ch = self.scene.current.height;
                let (px, py) = self.scene.resolve_layer_relative(&layer, &ref_name, op, gap, &align)?;
                let dx = px - layer.x;
                let dy = py - layer.y;
                layer.translate_on_canvas(dx, dy, cw, ch);
            }
            "opacity" => {
                layer.opacity = (args.req_num(0, "a")? as f32).clamp(0.0, 1.0);
            }
            "fill_opacity" => {
                layer.fill_opacity = (args.req_num(0, "a")? as f32).clamp(0.0, 1.0);
            }
            "fx_shadow" => {
                let size = args.num(0, "blur", 16.0)? as f32;
                let distance = args.num(1, "dist", 10.0)? as f32;
                let angle_deg = args.num(2, "angle", 120.0)? as f32;
                let spread = (args.num(3, "spread", 0.0)? as f32).clamp(0.0, 1.0);
                let raw_col = args.color(4, "color", Srgb8([0, 0, 0, 180]).to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let opacity = args
                    .kw_only("opacity")
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or(a)
                    .clamp(0.0, 1.0);
                let blend_mode = BlendMode::parse(&args.str_val(5, "blend", "multiply")?)?;
                let use_global_light = args.bool_val(6, "global", false)?;
                let knock_out = args.bool_val(7, "knock_out", true)?;
                layer.styles.drop_shadows.push(ShadowStyle {
                    enabled: true,
                    blend_mode,
                    color: PremulRgba::from_straight_linear(r, g, b, 1.0),
                    opacity,
                    angle_deg,
                    use_global_light,
                    distance: distance.max(0.0),
                    spread,
                    size: size.max(0.0),
                    noise: 0.0,
                    layer_knock_out: knock_out,
                });
            }
            "fx_inner_shadow" => {
                let size = args.num(0, "blur", 10.0)? as f32;
                let distance = args.num(1, "dist", 5.0)? as f32;
                let angle_deg = args.num(2, "angle", 120.0)? as f32;
                let choke = (args.num(3, "choke", 0.0)? as f32).clamp(0.0, 1.0);
                let raw_col = args.color(4, "color", Srgb8([0, 0, 0, 160]).to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let opacity = args
                    .kw_only("opacity")
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or(a)
                    .clamp(0.0, 1.0);
                let blend_mode = BlendMode::parse(&args.str_val(5, "blend", "multiply")?)?;
                let use_global_light = args.bool_val(6, "global", false)?;
                layer.styles.inner_shadows.push(ShadowStyle {
                    enabled: true,
                    blend_mode,
                    color: PremulRgba::from_straight_linear(r, g, b, 1.0),
                    opacity,
                    angle_deg,
                    use_global_light,
                    distance: distance.max(0.0),
                    spread: choke,
                    size: size.max(0.0),
                    noise: 0.0,
                    layer_knock_out: true,
                });
            }
            "fx_outer_glow" => {
                let size = args.num(0, "blur", 16.0)? as f32;
                let spread = (args.num(1, "spread", 0.15)? as f32).clamp(0.0, 1.0);
                let raw_col = args.color(2, "color", Srgb8([56, 189, 248, 210]).to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let opacity = args
                    .kw_only("opacity")
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or(a)
                    .clamp(0.0, 1.0);
                let blend_mode = BlendMode::parse(&args.str_val(3, "blend", "screen")?)?;
                let range = (args.num(4, "range", 0.5)? as f32).clamp(0.05, 1.0);
                let fill = if let Some(stops_val) = args.kw_only("stops") {
                    StyleFill::Gradient {
                        stops: parse_color_stops_val(stops_val)?,
                        kind: StyleGradKind::Radial,
                        angle_deg: 0.0,
                        scale_pct: 100.0,
                        reverse: false,
                        offset_pct: (0.0, 0.0),
                    }
                } else {
                    StyleFill::Solid(PremulRgba::from_straight_linear(r, g, b, 1.0))
                };
                layer.styles.outer_glow = Some(GlowStyle {
                    enabled: true,
                    blend_mode,
                    fill,
                    opacity,
                    spread,
                    size: size.max(0.0),
                    range,
                    source_center: false,
                });
            }
            "fx_inner_glow" => {
                let size = args.num(0, "blur", 12.0)? as f32;
                let choke = (args.num(1, "choke", 0.05)? as f32).clamp(0.0, 1.0);
                let raw_col = args.color(2, "color", Srgb8([255, 255, 255, 160]).to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let opacity = args
                    .kw_only("opacity")
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or(a)
                    .clamp(0.0, 1.0);
                let center = args.bool_val(3, "center", false)?;
                let blend_mode = BlendMode::parse(&args.str_val(4, "blend", "screen")?)?;
                let range = (args.num(5, "range", 0.5)? as f32).clamp(0.05, 1.0);
                layer.styles.inner_glow = Some(GlowStyle {
                    enabled: true,
                    blend_mode,
                    fill: StyleFill::Solid(PremulRgba::from_straight_linear(r, g, b, 1.0)),
                    opacity,
                    spread: choke,
                    size: size.max(0.0),
                    range,
                    source_center: center,
                });
            }
            "fx_stroke" => {
                let size = (args.num(0, "size", 3.0)? as f32).max(0.0);
                let raw_col = args.color(1, "color", Srgb8::WHITE.to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let pos_s = args.str_val(2, "pos", "outside")?.to_ascii_lowercase();
                let position = match pos_s.as_str() {
                    "inside" | "in" => StrokePosition::Inside,
                    "center" | "ctr" => StrokePosition::Center,
                    _ => StrokePosition::Outside,
                };
                let blend_mode = BlendMode::parse(&args.str_val(3, "blend", "normal")?)?;
                let opacity = args
                    .kw_only("opacity")
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or(a)
                    .clamp(0.0, 1.0);
                let fill = if let Some(pat_val) = args.kw_only("pattern") {
                    let mut pspec = self.resolve_or_register_pattern_spec(pat_val)?;
                    if let Some(sc) = args.kw_only("pat_scale").or_else(|| args.kw_only("scale")) {
                        pspec.scale_pct = val_as_f32(sc)?.clamp(1.0, 1000.0);
                    }
                    if let Some(ang) = args.kw_only("pat_angle").or_else(|| args.kw_only("angle")) {
                        pspec.angle_deg = val_as_f32(ang)?;
                    }
                    if let Some(Val::Tuple(p) | Val::List(p)) = args.kw_only("pat_phase").or_else(|| args.kw_only("phase")) {
                        if p.len() == 2 {
                            pspec.phase = (val_as_f32(&p[0])?, val_as_f32(&p[1])?);
                        }
                    }
                    StyleFill::Pattern(pspec)
                } else if let Some(stops_val) = args.kw_only("stops") {
                    let angle_deg = args.kw_only("angle").map(val_as_f32).transpose()?.unwrap_or(90.0);
                    let kind = parse_grad_kind_str(
                        &args
                            .kw_only("kind")
                            .and_then(|v| if let Val::Str(s) = v { Some(s.clone()) } else { None })
                            .unwrap_or_else(|| "linear".to_string()),
                    );
                    StyleFill::Gradient {
                        stops: parse_color_stops_val(stops_val)?,
                        kind,
                        angle_deg,
                        scale_pct: 100.0,
                        reverse: false,
                        offset_pct: (0.0, 0.0),
                    }
                } else {
                    StyleFill::Solid(PremulRgba::from_straight_linear(r, g, b, 1.0))
                };
                layer.styles.strokes.push(StrokeStyle {
                    enabled: true,
                    position,
                    blend_mode,
                    opacity,
                    size,
                    fill,
                });
            }
            "fx_color_overlay" => {
                let raw_col = args.color(0, "color", Srgb8([56, 189, 248, 255]).to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let opacity = (args.num(1, "opacity", f64::from(a))? as f32).clamp(0.0, 1.0);
                let blend_mode = BlendMode::parse(&args.str_val(2, "blend", "normal")?)?;
                layer.styles.color_overlays.push(ColorOverlayStyle {
                    enabled: true,
                    blend_mode,
                    color: PremulRgba::from_straight_linear(r, g, b, 1.0),
                    opacity,
                });
            }
            "fx_pattern_overlay" => {
                let pat_val = args
                    .get_pos_or_kw(0, "pattern")
                    .ok_or_else(|| "fx_pattern_overlay() requires pattern name/id, layer, or image path".to_string())?;
                let opacity = (args.num(1, "opacity", 1.0)? as f32).clamp(0.0, 1.0);
                let blend_mode = BlendMode::parse(&args.str_val(2, "blend", "normal")?)?;
                let scale_pct = (args.num(3, "scale", 100.0)? as f32).clamp(1.0, 1000.0);
                let angle_deg = args.num(4, "angle", 0.0)? as f32;
                let phase = args.pair_f32(5, "phase", (0.0, 0.0))?;
                let align_with_layer = args.bool_val(6, "align", true)?;
                let mut spec = self.resolve_or_register_pattern_spec(pat_val)?;
                spec.scale_pct = scale_pct;
                spec.angle_deg = angle_deg;
                spec.phase = phase;
                spec.align_with_layer = align_with_layer;
                layer.styles.pattern_overlays.push(PatternOverlayStyle {
                    enabled: true,
                    blend_mode,
                    opacity,
                    spec,
                });
            }
            "fx_grad_overlay" => {
                let stops_val = args
                    .get_pos_or_kw(0, "stops")
                    .ok_or_else(|| "fx_grad_overlay() requires stops=[(0,'#hex'), (1,'#hex')]".to_string())?;
                let stops = parse_color_stops_val(stops_val)?;
                let angle_deg = args.num(1, "angle", 90.0)? as f32;
                let kind = parse_grad_kind_str(&args.str_val(2, "kind", "linear")?);
                let opacity = (args.num(3, "opacity", 1.0)? as f32).clamp(0.0, 1.0);
                let blend_mode = BlendMode::parse(&args.str_val(4, "blend", "normal")?)?;
                let scale_pct = (args.num(5, "scale", 100.0)? as f32).clamp(10.0, 500.0);
                let reverse = args.bool_val(6, "reverse", false)?;
                layer.styles.gradient_overlays.push(GradientOverlayStyle {
                    enabled: true,
                    blend_mode,
                    opacity,
                    stops,
                    kind,
                    angle_deg,
                    scale_pct,
                    reverse,
                    offset_pct: (0.0, 0.0),
                });
            }
            "fx_bevel" => {
                let size = (args.num(0, "size", 6.0)? as f32).max(0.5);
                let depth_pct = (args.num(1, "depth", 120.0)? as f32).clamp(1.0, 1000.0);
                let soften = (args.num(2, "soften", 1.0)? as f32).max(0.0);
                let angle_deg = args.num(3, "angle", 120.0)? as f32;
                let altitude_deg = (args.num(4, "altitude", 30.0)? as f32).clamp(0.0, 90.0);
                let style_s = args.str_val(5, "style", "inner")?.to_ascii_lowercase();
                let kind = match style_s.as_str() {
                    "outer" | "outer_bevel" => BevelKind::OuterBevel,
                    "emboss" => BevelKind::Emboss,
                    "pillow" | "pillow_emboss" => BevelKind::PillowEmboss,
                    _ => BevelKind::InnerBevel,
                };
                let direction_up = args.bool_val(6, "up", true)?;
                let hi_col = args.color(7, "hi_color", Srgb8::WHITE.to_premul_linear())?;
                let hi_op = (args.num(8, "hi_op", 0.75)? as f32).clamp(0.0, 1.0);
                let sh_col = args.color(9, "sh_color", Srgb8::BLACK.to_premul_linear())?;
                let sh_op = (args.num(10, "sh_op", 0.65)? as f32).clamp(0.0, 1.0);
                let use_global_light = args.bool_val(11, "global", false)?;
                layer.styles.bevel_emboss = Some(BevelStyle {
                    enabled: true,
                    kind,
                    direction_up,
                    depth_pct,
                    size,
                    soften,
                    angle_deg,
                    use_global_light,
                    altitude_deg,
                    highlight_mode: BlendMode::Screen,
                    highlight_color: hi_col,
                    highlight_opacity: hi_op,
                    shadow_mode: BlendMode::Multiply,
                    shadow_color: sh_col,
                    shadow_opacity: sh_op,
                });
            }
            "fx_satin" => {
                let size = (args.num(0, "blur", 14.0)? as f32).max(0.0);
                let distance = (args.num(1, "dist", 11.0)? as f32).max(0.0);
                let angle_deg = args.num(2, "angle", 19.0)? as f32;
                let raw_col = args.color(3, "color", Srgb8([0, 0, 0, 140]).to_premul_linear())?;
                let [r, g, b, a] = raw_col.to_straight_linear();
                let opacity = (args.num(4, "opacity", f64::from(a))? as f32).clamp(0.0, 1.0);
                let invert = args.bool_val(5, "invert", true)?;
                let blend_mode = BlendMode::parse(&args.str_val(6, "blend", "multiply")?)?;
                layer.styles.satin = Some(SatinStyle {
                    enabled: true,
                    blend_mode,
                    color: PremulRgba::from_straight_linear(r, g, b, 1.0),
                    opacity,
                    angle_deg,
                    distance,
                    size,
                    invert,
                });
            }
            "bake_styles" => {
                if let Some(ref mut meta) = layer.psd_meta {
                    meta.pattern_fill = None;
                    meta.pattern_user_mask = None;
                }
                layer.bake_styles_with_doc(
                    self.scene.current.width,
                    self.scene.current.height,
                    self.scene.current.global_light_angle,
                    self.scene.current.global_light_altitude,
                );
            }
            "blend" => {
                let m = args.str_val(0, "mode", "normal")?;
                layer.blend_mode = BlendMode::parse(&m)?;
            }
            "clip_group" => {
                let as_group = args.bool_val(0, "enabled", true)?;
                let meta = layer.psd_meta.get_or_insert_with(|| Box::new(PsdLayerMeta::default()));
                meta.blend_clipped_as_group = as_group;
            }
            "knockout" => {
                let mode = args.str_val(0, "mode", "shallow")?;
                let meta = layer.psd_meta.get_or_insert_with(|| Box::new(PsdLayerMeta::default()));
                meta.knockout = match mode.to_ascii_lowercase().as_str() {
                    "none" | "0" => 0,
                    "deep" | "2" => 2,
                    _ => 1,
                };
            }
            "color_tag" => {
                let tag: u16 = match args.get_pos_or_kw(0, "tag") {
                    Some(Val::Num(n)) => (*n).clamp(0.0, 7.0) as u16,
                    Some(Val::Str(s)) => match s.trim().to_ascii_lowercase().as_str() {
                        "red" => 1,
                        "orange" => 2,
                        "yellow" => 3,
                        "green" => 4,
                        "blue" | "cyan" => 5,
                        "violet" | "purple" => 6,
                        "gray" | "grey" => 7,
                        _ => 0,
                    },
                    other => return Err(format!("color_tag() expected color name or 0..7, got {other:?}")),
                };
                let meta = layer.psd_meta.get_or_insert_with(|| Box::new(PsdLayerMeta::default()));
                meta.color_tag = tag;
            }
            "vmask" => {
                let sp_arg = args
                    .get_pos_or_kw(0, "paths")
                    .ok_or_else(|| "vmask() requires subpath or [subpath1, subpath2, ...]".to_string())?;
                let mut subpaths = Vec::new();
                match sp_arg {
                    Val::VecSubpath(sp) => subpaths.push(sp.clone()),
                    Val::List(items) | Val::Tuple(items) => {
                        for it in items {
                            if let Val::VecSubpath(sp) = it {
                                subpaths.push(sp.clone());
                            } else {
                                return Err(format!("vmask() list items must be vmask_ellipse/vmask_rect/vmask_bezier, got {it:?}"));
                            }
                        }
                    }
                    other => return Err(format!("vmask() expected vector subpath(s), got {other:?}")),
                }
                let invert = args.bool_val(1, "invert", false)?;
                let even_odd = args.bool_val(2, "even_odd", false)?;
                let mut vm = layer.vector_mask.unwrap_or_default();
                vm.invert = invert;
                vm.even_odd = even_odd;
                vm.disabled = false;
                vm.subpaths.extend(subpaths);
                layer.vector_mask = Some(vm);
            }
            "mask" => {
                let mask_surf = match args.get_pos_or_kw(0, "mask") {
                    Some(Val::LayerObj(m)) => m.surface.clone(),
                    Some(Val::Str(name)) => {
                        if let Some(Val::LayerObj(m)) = self.locals.get(name) {
                            m.surface.clone()
                        } else if let Some(l) = self.scene.find_layer(name) {
                            l.surface.clone()
                        } else {
                            return Err(format!("Mask layer '{name}' not found"));
                        }
                    }
                    other => return Err(format!("mask() expects mask layer object, got {other:?}")),
                };
                let invert = args.bool_val(1, "invert", false)?;
                let feather = args.num(2, "feather", 0.0)? as f32;
                if let Some(ref mut meta) = layer.psd_meta {
                    if meta.pattern_fill.is_some() {
                        let base_white = TileSurface::new_filled(
                            layer.surface.width.max(1),
                            layer.surface.height.max(1),
                            PremulRgba([1.0, 1.0, 1.0, 1.0]),
                        );
                        let mut new_um = apply_mask(&base_white, &mask_surf, invert, feather);
                        if let Some(ref prev_um) = meta.pattern_user_mask {
                            new_um = apply_mask(&prev_um.0, &new_um, false, 0.0);
                        }
                        meta.pattern_user_mask = Some(PatternBitmap(Arc::new(new_um)));
                    }
                }
                layer.surface = apply_mask(&layer.surface, &mask_surf, invert, feather);
            }
            "levels" => {
                let black = args.num(0, "black", 0.0)? as f32;
                let gamma = args.num(1, "gamma", 1.0)? as f32;
                let white = args.num(2, "white", 255.0)? as f32;
                let out_black = args.num(3, "out_black", 0.0)? as f32;
                let out_white = args.num(4, "out_white", 255.0)? as f32;
                layer.surface = apply_levels_full(&layer.surface, black, gamma, white, out_black, out_white);
            }
            "curves" => {
                let pts_val = args
                    .get_pos_or_kw(0, "pts")
                    .ok_or_else(|| "curves() requires list of (in, out) points".to_string())?;
                let pts = val_as_pt_list(pts_val)?;
                layer.surface = apply_curves(&layer.surface, &pts);
            }
            "hsl" => {
                let h = args.num(0, "h", 0.0)? as f32;
                let s = args.num(1, "s", 0.0)? as f32;
                let l = args.num(2, "l", 0.0)? as f32;
                layer.surface = apply_hsl(&layer.surface, h, s, l);
            }
            "temp" => {
                let k = args.num(0, "k", 0.0)? as f32;
                layer.surface = apply_temperature(&layer.surface, k);
            }
            "threshold" => {
                let low = args.num(0, "low", 0.5)? as f32;
                let high = args.num(1, "high", if low > 1.001 { 255.0 } else { 1.0 })? as f32;
                let channel = ThresholdChannel::parse(&args.str_val(2, "channel", "value")?)?;
                layer.surface = apply_threshold(&layer.surface, low, high, channel);
            }
            "posterize" => {
                let levels = args.num(0, "levels", 4.0)?.clamp(2.0, 256.0) as u32;
                let quant_alpha = args.bool_val(1, "alpha", false)?;
                layer.surface = apply_posterize(&layer.surface, levels, quant_alpha);
            }
            "quantize" => {
                let colors = args.num(0, "colors", 16.0)?.clamp(2.0, 256.0) as usize;
                let dither = IndexedDitherMode::parse(&args.str_val(1, "dither", "floyd_steinberg")?)?;
                let custom_pal: Option<Vec<PremulRgba>> = match args.kw_only("palette") {
                    None => None,
                    Some(Val::Str(preset)) if preset.eq_ignore_ascii_case("auto") => None,
                    Some(Val::Str(preset)) => Some(builtin_indexed_palette(preset).ok_or_else(|| {
                        format!(
                            "Unknown indexed palette preset '{preset}', expected auto|bw|gameboy|cga|pico8|sweetie16|web or ['#hex', ...]"
                        )
                    })?),
                    Some(Val::List(items) | Val::Tuple(items)) => {
                        let mut pal = Vec::with_capacity(items.len());
                        for it in items {
                            match it {
                                Val::Str(s) => pal.push(Srgb8::parse(s)?.to_premul_linear()),
                                other => {
                                    return Err(format!(
                                        "Palette list items must be '#hex' color strings, got {other:?}"
                                    ))
                                }
                            }
                        }
                        if pal.is_empty() {
                            return Err("quantize(palette=[...]) cannot be empty".to_string());
                        }
                        Some(pal)
                    }
                    Some(other) => {
                        return Err(format!(
                            "quantize(palette=) expected preset string or list of '#hex' colors, got {other:?}"
                        ))
                    }
                };
                let amount = args.num(3, "amount", 1.0)? as f32;
                let alpha_thresh = args.kw_only("alpha_thresh").map(val_as_f32).transpose()?;
                layer.surface = quantize_indexed(
                    &layer.surface,
                    colors,
                    custom_pal.as_deref(),
                    dither,
                    amount,
                    alpha_thresh,
                );
            }
            "noise" => {
                let amt = args.num(0, "amount", args.kw_only("amt").and_then(|v| val_as_f32(v).ok()).map_or(0.15, f64::from))? as f32;
                let kind = ProceduralNoiseKind::parse(&args.str_val(1, "kind", "perlin")?)?;
                let scale = args.num(2, "scale", 24.0)? as f32;
                let octaves = args.num(3, "octaves", 4.0)? as u32;
                let seed = args.num(4, "seed", 1.0)? as u64;
                let mono = args.bool_val(5, "mono", true)?;
                let tileable = args.bool_val(6, "tileable", false)?;
                layer.surface = apply_procedural_noise(
                    &layer.surface,
                    amt,
                    kind,
                    scale,
                    octaves,
                    seed,
                    mono,
                    tileable,
                );
            }
            "median" => {
                let r = args.num(0, "r", 2.0)?.clamp(0.0, 16.0) as u32;
                let percentile = args.num(1, "percentile", 0.5)? as f32;
                let shape = MedianNeighborhood::parse(&args.str_val(2, "shape", "circle")?)?;
                layer.surface = apply_median_blur(&layer.surface, r, percentile, shape);
            }
            "offset" => {
                let half = args.bool_val(4, "half", false)?;
                let (dx, dy) = if half {
                    (layer.surface.width as i32 / 2, layer.surface.height as i32 / 2)
                } else {
                    (args.num(0, "dx", 0.0)? as i32, args.num(1, "dy", 0.0)? as i32)
                };
                let fill = args.opt_color("fill")?;
                let edge_mode = if let Some(Val::Str(es)) = args.kw_only("edge") {
                    OffsetEdgeMode::parse(es, fill)?
                } else if args.bool_val(2, "wrap", true)? {
                    OffsetEdgeMode::Wrap
                } else if let Some(fc) = fill {
                    OffsetEdgeMode::Color(fc)
                } else {
                    OffsetEdgeMode::Transparent
                };
                layer.surface = apply_offset(&layer.surface, dx, dy, edge_mode);
            }
            "displace" => {
                let map_val = args
                    .get_pos_or_kw(0, "map")
                    .ok_or_else(|| "displace() requires a displacement map layer as argument 1".to_string())?;
                let map_surf = self.resolve_layer_surface_arg(map_val, "map")?;
                let base_amt = args
                    .kw_only("amount")
                    .map(val_as_f32)
                    .transpose()?
                    .unwrap_or(20.0);
                let amount_x = args.num(1, "amount_x", f64::from(base_amt))? as f32;
                let amount_y = args.num(2, "amount_y", f64::from(amount_x))? as f32;
                let mode = DisplaceMode::parse(&args.str_val(3, "mode", "cartesian")?)?;
                let edge = OffsetEdgeMode::parse(&args.str_val(4, "edge", "clamp")?, None)?;
                let center = args.num(5, "center", 0.5)? as f32;
                layer.surface = apply_displace(
                    &layer.surface,
                    &map_surf,
                    amount_x,
                    amount_y,
                    mode,
                    edge,
                    center,
                );
            }
            "blur" => {
                let r = args.req_num(0, "r")? as f32;
                layer.surface = gaussian_blur(&layer.surface, r);
            }
            "sharpen" => {
                let amt = args.num(0, "amt", 1.0)? as f32;
                let r = args.num(1, "r", 1.5)? as f32;
                layer.surface = unsharp_mask(&layer.surface, amt, r);
            }
            "shadow" => {
                let blur = args.num(0, "blur", 24.0)? as f32;
                let dx = args.num(1, "dx", 0.0)? as i32;
                let dy = args.num(2, "dy", 12.0)? as i32;
                let color = args.color(3, "color", Srgb8([0, 0, 0, 140]).to_premul_linear())?;
                let (ns, ox, oy) = apply_drop_shadow(&layer.surface, blur, dx, dy, color);
                for ch in &mut layer.telemetry.spine_preview {
                    for pt in ch {
                        pt.0 -= ox as f32;
                        pt.1 -= oy as f32;
                    }
                }
                layer.surface = ns;
                layer.x += ox;
                layer.y += oy;
            }
            "stroke_out" => {
                let w = args.num(0, "w", 2.0)? as f32;
                let color = args.color(1, "color", Srgb8::WHITE.to_premul_linear())?;
                let (ns, ox, oy) = apply_outer_stroke(&layer.surface, w, color);
                for ch in &mut layer.telemetry.spine_preview {
                    for pt in ch {
                        pt.0 -= ox as f32;
                        pt.1 -= oy as f32;
                    }
                }
                layer.surface = ns;
                layer.x += ox;
                layer.y += oy;
            }
            "stroke" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let color = args.color(2, "color", Srgb8::WHITE.to_premul_linear())?;
                let mode = BlendMode::parse(&args.str_val(3, "blend", "normal")?)?;
                let taper = args.pair_f32(4, "taper", (0.0, 0.0))?;
                let sym = SymmetryMode::parse(&args.str_val(5, "sym", "none")?)?;
                let dyn_opt = extract_dynamics_arg(args, 6)?;
                if let Some(Val::TexBrush(tex)) = args.get_pos_or_kw(1, "brush") {
                    paint_texture_stroke_with_dynamics(
                        &mut layer.surface,
                        &chains,
                        tex,
                        color,
                        mode,
                        taper,
                        sym,
                        dyn_opt.as_ref(),
                        &mut layer.telemetry,
                    );
                } else {
                    let brush = extract_brush_arg(args, 1)?;
                    paint_stroke_with_dynamics(
                        &mut layer.surface,
                        &chains,
                        brush,
                        color,
                        mode,
                        taper,
                        sym,
                        dyn_opt.as_ref(),
                        &mut layer.telemetry,
                    );
                }
            }
            "pencil" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let brush = extract_pencil_brush_arg(args, 1)?;
                let color = args.color(2, "color", Srgb8::WHITE.to_premul_linear())?;
                let pixel_perfect = args.bool_val(3, "pixel_perfect", true)?;
                let mode = BlendMode::parse(&args.str_val(4, "blend", "normal")?)?;
                let taper = args.pair_f32(5, "taper", (0.0, 0.0))?;
                let sym = SymmetryMode::parse(&args.str_val(6, "sym", "none")?)?;
                let dyn_opt = extract_dynamics_arg(args, 7)?;
                paint_pencil(
                    &mut layer.surface,
                    &chains,
                    brush,
                    color,
                    mode,
                    pixel_perfect,
                    taper,
                    sym,
                    dyn_opt.as_ref(),
                    &mut layer.telemetry,
                );
            }
            "smudge" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let brush = extract_brush_arg(args, 1)?;
                let rate = args.num(2, "rate", 0.75)? as f32;
                let flow = args.num(3, "flow", 0.0)? as f32;
                let color = args.opt_color("color")?;
                let merged = args.bool_val(5, "merged", false)?;
                let taper = args.pair_f32(6, "taper", (0.0, 0.0))?;
                let sym = SymmetryMode::parse(&args.str_val(7, "sym", "none")?)?;
                let no_erasing = args.bool_val(8, "no_erasing", false)?;
                let dyn_opt = extract_dynamics_arg(args, 9)?;
                let merged_surf = if merged { Some(self.scene.flatten()) } else { None };
                paint_smudge_with_dynamics(
                    &mut layer.surface,
                    merged_surf.as_ref(),
                    &chains,
                    brush,
                    rate,
                    flow,
                    color,
                    no_erasing,
                    taper,
                    sym,
                    dyn_opt.as_ref(),
                    &mut layer.telemetry,
                );
            }
            "heal" => {
                let at = args.pair_f32(0, "at", (0.0, 0.0))?;
                let from = args.pair_f32(1, "from", (0.0, 0.0))?;
                let r = args.num(2, "r", 16.0)? as f32;
                paint_heal_spot(&mut layer.surface, at, from, r, &mut layer.telemetry);
            }
            "heal_line" => {
                let from = args.pair_f32(0, "from", (0.0, 0.0))?;
                let to = args.pair_f32(1, "to", (50.0, 50.0))?;
                let offset = args.pair_f32(2, "offset", (0.0, -24.0))?;
                let r = args.num(3, "r", 12.0)? as f32;
                paint_heal_line(&mut layer.surface, from, to, offset, r, &mut layer.telemetry);
            }
            "clone" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let offset = args.pair_f32(1, "offset", (0.0, -32.0))?;
                let brush = extract_brush_arg(args, 2)?;
                paint_clone(&mut layer.surface, &chains, offset, brush, &mut layer.telemetry);
            }
            "dodge" | "burn" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let r = args.num(1, "r", 20.0)? as f32;
                let range = args.str_val(2, "range", if op == "dodge" { "highlights" } else { "shadows" })?;
                let exp = args.num(3, "exp", 0.3)? as f32;
                paint_dodge_burn(&mut layer.surface, &chains, r, &range, exp, op == "dodge", &mut layer.telemetry);
            }
            "convolve" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let mode = args.str_val(1, "mode", "blur")?;
                let r = args.num(2, "r", 12.0)? as f32;
                let amt = args.num(3, "amt", 0.5)? as f32;
                paint_convolve_or_erase(&mut layer.surface, &chains, r, 0.3, amt, &mode, &mut layer.telemetry);
            }
            "erase" => {
                let chains = extract_path_arg(args, &layer.surface)?;
                let r = args.num(1, "r", 16.0)? as f32;
                let hard = args.num(2, "hard", 0.5)? as f32;
                let amt = args.num(3, "amt", 1.0)? as f32;
                paint_convolve_or_erase(&mut layer.surface, &chains, r, hard, amt, "erase", &mut layer.telemetry);
            }
            other => return Err(format!("Unknown pipe operator '{other}'")),
        }
        if matches!(
            op,
            "fit" | "resize" | "crop" | "rot" | "rotate" | "flip" | "perspective" | "on_path"
                | "chroma_key" | "wand_cut" | "color_cut" | "lineart_fill" | "grow" | "shrink" | "border"
                | "levels" | "curves" | "color_balance" | "hsl" | "temp" | "threshold" | "posterize" | "quantize"
                | "vignette" | "grain" | "noise" | "blur" | "sharpen" | "median" | "offset" | "displace"
                | "shadow" | "stroke_out"
                | "stroke" | "pencil" | "smudge" | "warp" | "heal" | "heal_line" | "clone" | "dodge" | "burn" | "convolve" | "erase"
        ) {
            if let Some(ref mut meta) = layer.psd_meta {
                meta.pattern_fill = None;
                meta.pattern_user_mask = None;
                meta.text_info = None;
            }
        }
        Ok(layer)
    }

    fn resolve_layer_surface_arg(&self, val: &Val, kw: &str) -> Result<TileSurface, String> {
        match val {
            Val::LayerObj(l) => Ok(l.surface.clone()),
            Val::Str(name) => {
                if let Some(Val::LayerObj(l)) = self.locals.get(name) {
                    Ok(l.surface.clone())
                } else if let Some(l) = self.scene.find_layer(name) {
                    Ok(l.surface.clone())
                } else {
                    Err(format!("Layer '{name}' referenced by '{kw}' not found"))
                }
            }
            other => Err(format!("Argument '{kw}' expected layer object or name, got {other:?}")),
        }
    }
}


fn resolve_postscript_font_name(raw_text: &str, requested_font: &str, bold: bool) -> String {
    let trimmed = requested_font.trim();
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("cjk") && !trimmed.eq_ignore_ascii_case("sans") {
        if let Some(stem) = Path::new(trimmed).file_stem().and_then(|s| s.to_str()) {
            if !stem.is_empty() {
                return stem.to_string();
            }
        }
        return trimmed.to_string();
    }
    let has_non_ascii = raw_text.chars().any(|c| !c.is_ascii());
    if has_non_ascii {
        if bold {
            "NotoSansCJKsc-Bold".to_string()
        } else {
            "NotoSansCJKsc-Regular".to_string()
        }
    } else if bold {
        "NotoSans-Bold".to_string()
    } else {
        "NotoSans-Regular".to_string()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_editable_psd_text_layer(
    raw_text: &str,
    font: &str,
    size: f32,
    weight: u16,
    italic: bool,
    color: PremulRgba,
    max_w: Option<f32>,
    line_h: f32,
    align: TextAlign,
) -> Layer {
    let sp = TextSpanSpec {
        text: raw_text.to_string(),
        font_name: font.to_string(),
        px_size: size,
        weight,
        italic,
        underline: false,
        strikethrough: false,
        color,
        letter_spacing: 0.0,
    };
    build_editable_psd_rich_text_layer(&[sp], max_w, line_h, align, false)
}

fn build_editable_psd_rich_text_layer(
    spans: &[TextSpanSpec],
    max_extent: Option<f32>,
    line_h: f32,
    align: TextAlign,
    vertical: bool,
) -> Layer {
    let rendered = render_rich_text_block(spans, max_extent, line_h, align, vertical);
    let full_text: String = spans.iter().map(|s| s.text.as_str()).collect();
    let primary_size = spans.first().map_or(32.0, |s| s.px_size.max(6.0));
    let surf_w = f64::from(rendered.surface.width.max(1));
    let surf_h = f64::from(rendered.surface.height.max(1));
    let ascent = f64::from(primary_size) * 0.82;

    let (box_bounds, tx, ty) = if let Some(ext) = max_extent {
        if vertical {
            let bw = surf_w.max(f64::from(primary_size * line_h));
            let bh = f64::from(ext).max(surf_h);
            (Some([0.0, 0.0, bw, bh]), 0.0, 0.0)
        } else {
            let bw = f64::from(ext).max(surf_w);
            let bh = surf_h.max(f64::from(primary_size * line_h));
            (Some([0.0, 0.0, bw, bh]), 0.0, 0.0)
        }
    } else if vertical {
        (None, 0.0, 0.0)
    } else {
        let tx0 = match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => surf_w * 0.5,
            TextAlign::Right => surf_w,
        };
        (None, tx0, ascent)
    };

    let mut runs = Vec::with_capacity(spans.len().max(1));
    for (idx, sp) in spans.iter().enumerate() {
        let bold = sp.weight >= 600;
        let ps_font = rendered
            .span_psnames
            .get(idx)
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| rendered.resolved_psname.clone().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| resolve_postscript_font_name(&sp.text, &sp.font_name, bold));
        let tracking = if sp.px_size > 1.0 {
            ((sp.letter_spacing / sp.px_size) * 1000.0).round() as i32
        } else {
            0
        };
        runs.push(PsdTextStyleRun {
            char_len: sp.text.chars().count().max(1),
            font_name: ps_font,
            font_size: sp.px_size,
            bold,
            italic: sp.italic,
            underline: sp.underline,
            strikethrough: sp.strikethrough,
            fill_color: sp.color,
            tracking,
        });
    }
    if runs.is_empty() {
        runs.push(PsdTextStyleRun::default());
    }

    let mut lyr = new_layer(
        LayerKind::Text {
            text: full_text.clone(),
            lines: rendered.line_count.max(1),
            font_size: primary_size,
        },
        rendered.surface,
    );
    lyr.telemetry.resolved_font = rendered.resolved_font;
    lyr.telemetry.font_fallback_note = rendered.fallback_note;
    lyr.telemetry.missing_glyphs = rendered.missing_glyphs;
    let mut meta = PsdLayerMeta::default();
    meta.text_info = Some(PsdTextLayerInfo {
        transform: [1.0, 0.0, 0.0, 1.0, tx, ty],
        text: full_text,
        anti_alias: true,
        align,
        box_bounds,
        runs,
        warp_style: Some("warpNone".to_string()),
        warp_value: 0.0,
        line_height_mult: line_h,
        vertical,
    });
    lyr.psd_meta = Some(Box::new(meta));
    lyr
}

fn build_text_on_path_layer(
    spans: &[TextSpanSpec],
    chains: &[Vec<(f32, f32)>],
    align: TextAlign,
    offset: f32,
    baseline_shift: f32,
) -> Layer {
    let full_text: String = spans.iter().map(|s| s.text.as_str()).collect();
    let primary_size = spans.first().map_or(32.0, |s| s.px_size.max(6.0));
    let res = render_text_along_path(spans, chains, align, offset, baseline_shift);
    let mut lyr = new_layer(
        LayerKind::Text {
            text: full_text,
            lines: 1,
            font_size: primary_size,
        },
        res.output.surface,
    );
    lyr.x = res.offset_x;
    lyr.y = res.offset_y;
    lyr.telemetry.resolved_font = res.output.resolved_font;
    lyr.telemetry.font_fallback_note = res.output.fallback_note;
    lyr.telemetry.missing_glyphs = res.output.missing_glyphs;
    lyr
}

fn extract_span_specs(val: &Val, defaults: &TextSpanSpec) -> Result<Vec<TextSpanSpec>, String> {
    match val {
        Val::Str(s) => {
            let mut sp = defaults.clone();
            sp.text = s.clone();
            Ok(vec![sp])
        }
        Val::TextSpan(sp) => Ok(vec![sp.clone()]),
        Val::List(items) | Val::Tuple(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                match it {
                    Val::TextSpan(sp) => out.push(sp.clone()),
                    Val::Str(s) => {
                        let mut sp = defaults.clone();
                        sp.text = s.clone();
                        out.push(sp);
                    }
                    other => {
                        return Err(format!(
                            "Expected `span(...)` or string inside rich text list, got {other:?}"
                        ))
                    }
                }
            }
            Ok(out)
        }
        other => Err(format!("Expected text string or `[span(...), ...]` list, got {other:?}")),
    }
}

fn resolve_path_val(val: &Val, surf: &TileSurface) -> Result<Vec<Vec<(f32, f32)>>, String> {
    match val {
        Val::PathSpec(ps) => Ok(ps.resolve(surf)),
        Val::List(_) => Ok(vec![val_as_pt_list(val)?]),
        other => Err(format!(
            "Expected stroke/curve path (spline/line/bezier/arc/along_alpha), got {other:?}"
        )),
    }
}

fn extract_path_val_at(
    args: &EvalArgs,
    pos: usize,
    kw: &str,
    surf: &TileSurface,
) -> Result<Vec<Vec<(f32, f32)>>, String> {
    let v = args
        .get_pos_or_kw(pos, kw)
        .ok_or_else(|| format!("Missing required path argument '{kw}'"))?;
    resolve_path_val(v, surf)
}

fn extract_dynamics_arg(args: &EvalArgs, pos: usize) -> Result<Option<PaintDynamicsSpec>, String> {
    match args.kw_only("dynamics").or_else(|| {
        match args.get_pos_or_kw(pos, "dynamics") {
            Some(v @ Val::Dynamics(_)) => Some(v),
            _ => None,
        }
    }) {
        None => Ok(None),
        Some(Val::Dynamics(d)) => Ok(Some(d.clone())),
        Some(Val::Str(preset)) => Ok(Some(PaintDynamicsSpec::from_preset(preset)?)),
        Some(other) => Err(format!(
            "Argument 'dynamics' expected dynamics(...) or preset string, got {other:?}"
        )),
    }
}

fn extract_pencil_brush_arg(args: &EvalArgs, pos: usize) -> Result<BrushSpec, String> {
    match args.get_pos_or_kw(pos, "brush") {
        Some(Val::Brush(b)) => Ok(*b),
        Some(Val::Num(r)) => Ok(BrushSpec {
            radius: (*r as f32).max(0.25),
            hardness: 1.0,
            spacing: 0.10,
            ..BrushSpec::default()
        }),
        None => {
            let r = args
                .kw_only("r")
                .map(val_as_f32)
                .transpose()?
                .unwrap_or(0.5)
                .max(0.25);
            Ok(BrushSpec {
                radius: r,
                hardness: 1.0,
                spacing: 0.10,
                ..BrushSpec::default()
            })
        }
        Some(other) => Err(format!("Expected brush(...) or radius for pencil(), got {other:?}")),
    }
}

fn parse_rgb_triplet(opt: Option<&Val>) -> Result<[f32; 3], String> {
    match opt {
        None => Ok([0.0, 0.0, 0.0]),
        Some(Val::Tuple(v) | Val::List(v)) if v.len() == 3 => Ok([
            val_as_f32(&v[0])?.clamp(-1.0, 1.0),
            val_as_f32(&v[1])?.clamp(-1.0, 1.0),
            val_as_f32(&v[2])?.clamp(-1.0, 1.0),
        ]),
        Some(other) => Err(format!("Expected (cyan_red, magenta_green, yellow_blue) triplet, got {other:?}")),
    }
}

fn parse_grad_kind_str(s: &str) -> StyleGradKind {
    match s.trim().to_ascii_lowercase().as_str() {
        "radial" => StyleGradKind::Radial,
        "angle" | "conic" => StyleGradKind::Angle,
        "reflected" => StyleGradKind::Reflected,
        "diamond" => StyleGradKind::Diamond,
        _ => StyleGradKind::Linear,
    }
}

fn parse_color_stops_val(val: &Val) -> Result<Vec<(f32, PremulRgba)>, String> {
    let (Val::List(items) | Val::Tuple(items)) = val else {
        return Err(format!("Expected list of (pos, '#hex') gradient stops, got {val:?}"));
    };
    let mut stops = Vec::with_capacity(items.len());
    for it in items {
        let (Val::Tuple(pair) | Val::List(pair)) = it else {
            return Err(format!("Each gradient stop must be (pos, '#hex'), got {it:?}"));
        };
        if pair.len() != 2 {
            return Err("Each gradient stop must have 2 elements (pos, '#hex')".to_string());
        }
        let t = val_as_f32(&pair[0])?.clamp(0.0, 1.0);
        let c_str = match &pair[1] {
            Val::Str(s) => s,
            other => return Err(format!("Gradient stop color must be '#hex', got {other:?}")),
        };
        stops.push((t, Srgb8::parse(c_str)?.to_premul_linear()));
    }
    if stops.is_empty() {
        return Err("Gradient stops list cannot be empty".to_string());
    }
    Ok(stops)
}

fn parse_vec_path_op(s: &str) -> VectorPathOp {
    match s.trim().to_ascii_lowercase().as_str() {
        "subtract" | "sub" | "minus" => VectorPathOp::Subtract,
        "intersect" | "and" => VectorPathOp::Intersect,
        "exclude" | "xor" => VectorPathOp::Exclude,
        _ => VectorPathOp::Combine,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_rounded_rect_subpath(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    cw: f64,
    ch: f64,
    op: VectorPathOp,
) -> BezierSubpath {
    const K: f64 = 0.552_284_749_830_793_6;
    let pt = |px: f64, py: f64| -> (f64, f64) { (px / cw, py / ch) };
    let knots = if r <= 0.1 {
        vec![
            BezierKnot { in_ctrl: pt(x, y), anchor: pt(x, y), out_ctrl: pt(x, y), linked: false },
            BezierKnot { in_ctrl: pt(x + w, y), anchor: pt(x + w, y), out_ctrl: pt(x + w, y), linked: false },
            BezierKnot { in_ctrl: pt(x + w, y + h), anchor: pt(x + w, y + h), out_ctrl: pt(x + w, y + h), linked: false },
            BezierKnot { in_ctrl: pt(x, y + h), anchor: pt(x, y + h), out_ctrl: pt(x, y + h), linked: false },
        ]
    } else {
        let kr = r * K;
        vec![
            BezierKnot { in_ctrl: pt(x + r - kr, y), anchor: pt(x + r, y), out_ctrl: pt(x + r, y), linked: false },
            BezierKnot { in_ctrl: pt(x + w - r, y), anchor: pt(x + w - r, y), out_ctrl: pt(x + w - r + kr, y), linked: false },
            BezierKnot { in_ctrl: pt(x + w, y + r - kr), anchor: pt(x + w, y + r), out_ctrl: pt(x + w, y + r), linked: false },
            BezierKnot { in_ctrl: pt(x + w, y + h - r), anchor: pt(x + w, y + h - r), out_ctrl: pt(x + w, y + h - r + kr), linked: false },
            BezierKnot { in_ctrl: pt(x + w - r + kr, y + h), anchor: pt(x + w - r, y + h), out_ctrl: pt(x + w - r, y + h), linked: false },
            BezierKnot { in_ctrl: pt(x + r, y + h), anchor: pt(x + r, y + h), out_ctrl: pt(x + r - kr, y + h), linked: false },
            BezierKnot { in_ctrl: pt(x, y + h - r + kr), anchor: pt(x, y + h - r), out_ctrl: pt(x, y + h - r), linked: false },
            BezierKnot { in_ctrl: pt(x, y + r), anchor: pt(x, y + r), out_ctrl: pt(x, y + r - kr), linked: false },
        ]
    };
    BezierSubpath { closed: true, op, knots }
}

fn parse_custom_bezier_subpath(
    val: &Val,
    cw: f64,
    ch: f64,
    closed: bool,
    op: VectorPathOp,
) -> Result<BezierSubpath, String> {
    let (Val::List(items) | Val::Tuple(items)) = val else {
        return Err("vmask_bezier() expects list of knots".to_string());
    };
    let mut knots = Vec::with_capacity(items.len());
    for it in items {
        let (Val::Tuple(el) | Val::List(el)) = it else {
            return Err("Each knot must be (x, y) or ((in_x,in_y), (ax,ay), (out_x,out_y))".to_string());
        };
        if el.len() == 2 && matches!(el[0], Val::Num(_)) {
            let ax = f64::from(val_as_f32(&el[0])?) / cw;
            let ay = f64::from(val_as_f32(&el[1])?) / ch;
            knots.push(BezierKnot {
                in_ctrl: (ax, ay),
                anchor: (ax, ay),
                out_ctrl: (ax, ay),
                linked: false,
            });
        } else if el.len() == 3 {
            let rd_pt = |pv: &Val| -> Result<(f64, f64), String> {
                let (Val::Tuple(p) | Val::List(p)) = pv else {
                    return Err("Control point must be (x, y)".to_string());
                };
                if p.len() != 2 {
                    return Err("Control point must have 2 numbers".to_string());
                }
                Ok((f64::from(val_as_f32(&p[0])?) / cw, f64::from(val_as_f32(&p[1])?) / ch))
            };
            knots.push(BezierKnot {
                in_ctrl: rd_pt(&el[0])?,
                anchor: rd_pt(&el[1])?,
                out_ctrl: rd_pt(&el[2])?,
                linked: true,
            });
        } else {
            return Err("Invalid knot format in vmask_bezier()".to_string());
        }
    }
    if knots.len() < 2 {
        return Err("vmask_bezier() requires at least 2 knots".to_string());
    }
    Ok(BezierSubpath { closed, op, knots })
}

fn new_layer(kind: LayerKind, surface: TileSurface) -> Layer {
    Layer {
        name: String::new(),
        kind,
        surface,
        x: 0,
        y: 0,
        opacity: 1.0,
        fill_opacity: 1.0,
        blend_mode: BlendMode::Normal,
        visible: true,
        is_helper: false,
        clip_to: None,
        vector_mask: None,
        styles: LayerStyles::default(),
        psd_meta: None,
        telemetry: PaintTelemetry::default(),
    }
}

fn extract_path_arg(args: &EvalArgs, surf: &TileSurface) -> Result<Vec<Vec<(f32, f32)>>, String> {
    match args.get_pos_or_kw(0, "path") {
        Some(Val::PathSpec(ps)) => Ok(ps.resolve(surf)),
        Some(v @ Val::List(_)) => Ok(vec![val_as_pt_list(v)?]),
        other => Err(format!("Expected stroke path (spline/line/bezier/along_alpha), got {other:?}")),
    }
}

fn extract_brush_arg(args: &EvalArgs, pos: usize) -> Result<BrushSpec, String> {
    match args.get_pos_or_kw(pos, "brush") {
        Some(Val::Brush(b)) => Ok(*b),
        None => {
            let mut b = BrushSpec::default();
            if let Some(Val::Num(r)) = args.kw_only("r") {
                b.radius = *r as f32;
            }
            if let Some(Val::Num(h)) = args.kw_only("hard") {
                b.hardness = *h as f32;
            }
            Ok(b)
        }
        Some(other) => Err(format!("Expected brush(...) spec, got {other:?}")),
    }
}


/// Fast incremental `Kalque-Pipe` execution on a persistent `EvalSession` without running `audit_scene`
/// (ideal for high-FPS stroke-by-stroke interactive & timelapse rendering).
pub fn eval_session_fast(
    session: &mut EvalSession,
    script: &str,
    base_dir: &Path,
) -> Result<(), String> {
    let mut lexer = Lexer::new(script);
    let toks = lexer.tokenize()?;
    let mut parser = Parser::new(toks);
    let stmts = parser.parse_program()?;
    let mut locals = std::mem::take(&mut session.locals);
    let res = (|| -> Result<(), String> {
        let mut env = EvalEnv {
            scene: &mut session.scene,
            macros: &mut session.macros,
            base_dir: base_dir.to_path_buf(),
            locals: BTreeMap::new(),
            call_depth: 0,
        };
        std::mem::swap(&mut env.locals, &mut locals);
        for st in &stmts {
            let r = env.eval_stmt(st);
            if r.is_err() {
                std::mem::swap(&mut env.locals, &mut locals);
                return r;
            }
        }
        std::mem::swap(&mut env.locals, &mut locals);
        Ok(())
    })();
    session.locals = locals
        .into_iter()
        .filter(|(_, v)| !matches!(v, Val::LayerObj(_)))
        .collect();
    res
}

/// Evaluate transactional `Kalque-Pipe` code with persistent macros (`session`).
pub fn eval_session(
    session: &mut EvalSession,
    script: &str,
    base_dir: &Path,
    strict: bool,
) -> Result<SceneLintReport, String> {
    let saved_scene = session.scene.current.clone();
    let saved_macros = session.macros.clone();
    session.scene.push_undo();

    let run = (|| -> Result<SceneLintReport, String> {
        let mut lexer = Lexer::new(script);
        let toks = lexer.tokenize()?;
        let mut parser = Parser::new(toks);
        let stmts = parser.parse_program()?;
        let mut persisted = session.locals.clone();
        let mut env = EvalEnv {
            scene: &mut session.scene,
            macros: &mut session.macros,
            base_dir: base_dir.to_path_buf(),
            locals: std::mem::take(&mut persisted),
            call_depth: 0,
        };
        for st in &stmts {
            env.eval_stmt(st)?;
        }
        let next_locals: BTreeMap<String, Val> = env
            .locals
            .into_iter()
            .filter(|(_, v)| !matches!(v, Val::LayerObj(_)))
            .collect();
        let rep = audit_scene(env.scene);
        session.locals = next_locals;
        Ok(rep)
    })();

    match run {
        Ok(report) => {
            if strict && report.has_strict_violations() {
                session.scene.current = saved_scene;
                session.macros = saved_macros;
                session.scene.undo_stack.pop();
                return Err(format!(
                    "Strict visual lint rollback: OVF={:.1}% exceeds 2% threshold ({})",
                    report.max_overflow_pct,
                    report.warnings.join("; ")
                ));
            }
            Ok(report)
        }
        Err(e) => {
            session.scene.current = saved_scene;
            session.macros = saved_macros;
            session.scene.undo_stack.pop();
            Err(e)
        }
    }
}

/// Convenience stateless-macro wrapper for one-shot evaluation on `CanvasScene`.
pub fn eval_script(
    scene: &mut CanvasScene,
    script: &str,
    base_dir: &Path,
    strict: bool,
) -> Result<SceneLintReport, String> {
    let mut macros = BTreeMap::new();
    let saved = scene.current.clone();
    scene.push_undo();

    let run = (|| -> Result<SceneLintReport, String> {
        let mut lexer = Lexer::new(script);
        let toks = lexer.tokenize()?;
        let mut parser = Parser::new(toks);
        let stmts = parser.parse_program()?;
        let mut env = EvalEnv {
            scene,
            macros: &mut macros,
            base_dir: base_dir.to_path_buf(),
            locals: BTreeMap::new(),
            call_depth: 0,
        };
        for st in &stmts {
            env.eval_stmt(st)?;
        }
        Ok(audit_scene(env.scene))
    })();

    match run {
        Ok(report) => {
            if strict && report.has_strict_violations() {
                scene.current = saved;
                scene.undo_stack.pop();
                return Err(format!(
                    "Strict visual lint rollback: OVF={:.1}% exceeds 2% threshold ({})",
                    report.max_overflow_pct,
                    report.warnings.join("; ")
                ));
            }
            Ok(report)
        }
        Err(e) => {
            scene.current = saved;
            scene.undo_stack.pop();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn def_macro_comprehension_group_and_clip_to_work() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(800, 400, bg="#0f172a", safe=24)
labels = ["Alpha", "Beta", "Gamma"]
colors = ["#38bdf8", "#a78bfa", "#34d399"]

def make_card(idx, title, tint="#38bdf8") = (
  group([
    rect(210, 140, radius=18, fill="#1e293b", stroke=tint, sw=2),
    badge_pill("0" + str(idx + 1) + " " + title, bg="#0f172acc", fg=tint, size=15, pad=(12, 6)) | place(16, 18)
  ], isolated=true)
  | place(40 + idx * 250, 60)
  | shadow(blur=12, dy=6, color="#00000088")
)

cards = [make_card(i, labels[i], colors[i]) for i in range(3)]

base_pill = rect(300, 70, radius=35, fill="#1e293b") | place(40, 260)
stripe = rect(300, 35, fill="#38bdf8") | place(40, 260) | clip_to(base_pill)
"##;
        let report = eval_script(&mut scene, code, Path::new("."), true).expect("macro/group script failed");
        assert_eq!(report.max_overflow_pct, 0.0);
        // 3 generated cards + base_pill + stripe = 5 visible layers
        assert_eq!(report.visible_layers, 5);
        let flat = scene.flatten();
        // Top-left corner of base_pill at (42, 262) is outside rounded r=35 corner, so clip_to keeps it dark bg!
        assert!(flat.get(42, 262).0[2] < 0.25);
        // Center-top of base_pill at (190, 275) is inside rounded rect and hit by clipped cyan stripe!
        assert!(flat.get(190, 275).to_straight_linear()[2] > 0.6);
    }

    #[test]
    fn kalque_pipe_psd_layer_styles_and_roundtrip_work() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(500, 320, bg="#0b1020", safe=24)
global_light(angle=125, alt=35)

glass_card = rect(260, 150, radius=24, fill="#ffffff")
  | place(at=anchor("center"))
  | fill_opacity(0.08)
  | fx_grad_overlay([(0, "#38bdf844"), (1, "#a855f733")], angle=120, opacity=0.85)
  | fx_inner_glow(blur=14, choke=0.1, color="#ffffff55", blend="screen")
  | fx_bevel(size=6, depth=130, soften=1, style="inner")
  | fx_stroke(size=2, pos="inside", stops=[(0, "#38bdf8"), (1, "#f472b6")], angle=120)
  | fx_shadow(blur=22, dist=14, angle=125, spread=0.1, color="#020617cc", global=true)

neon_title = text("KALQUE FX", size=38, weight=800, color="#f8fafc")
  | place(at=anchor("center"))
  | fx_outer_glow(blur=16, spread=0.2, color="#38bdf8dd", blend="screen")
  | fx_stroke(size=2, color="#0ea5e9", pos="outside")
"##;
        let report = eval_script(&mut scene, code, Path::new("."), true).expect("fx_* script failed");
        assert_eq!(report.visible_layers, 2);
        assert!(report.layers[0].active_styles.iter().any(|s| s == "bevel_emboss"));
        assert!(report.layers[0].active_styles.iter().any(|s| s == "stroke_in"));
        assert!((report.layers[0].fill_opacity - 0.08).abs() < 0.01);

        let psd = kalque_core::encode_psd_bytes(&scene);
        let doc = kalque_core::decode_psd_bytes(&psd, Path::new("fx_pipe.psd")).expect("decode fx_pipe.psd");
        assert_eq!(doc.global_light_angle, 125);
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(doc.layers[0].styles.gradient_overlays.len(), 1);
        assert!(doc.layers[1].styles.outer_glow.is_some());
    }

    #[test]
    fn kalque_pipe_psd_adjustments_and_vmask_roundtrip_work() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(320, 240, bg="#0b1020", safe=20)
ring = layer(320, 240, fill="#ef4444")
  | vmask([
      vmask_ellipse(160, 120, 70, 70, op="combine"),
      vmask_ellipse(160, 120, 32, 32, op="subtract")
    ])
  | fx_stroke(size=2, color="#fbbf24", pos="outside")
shift_green = adj_hsl(reds=(120, 0.2, 0.0)) | clip_to(ring)
grade = adj_curves([(0, 0), (128, 150), (255, 255)])
bal = adj_color_balance(shadows=(-0.2, 0.0, 0.25), highlights=(0.15, 0.05, -0.1))
lvl = adj_levels(black=5, gamma=1.08, white=250)
"##;
        let report = eval_script(&mut scene, code, Path::new("."), true).expect("adj/vmask script failed");
        assert_eq!(report.visible_layers, 5);
        let psd = kalque_core::encode_psd_bytes(&scene);
        let doc = kalque_core::decode_psd_bytes(&psd, Path::new("adj_vmask_pipe.psd")).expect("decode adj_vmask_pipe.psd");
        assert_eq!(doc.layers.len(), 5);
        assert!(doc.layers[0].vector_mask.is_some());
        let flat = doc.composite_surface();
        // Donut center hole at (160, 120) is transparent
        assert!(flat.get(160, 120).0[3] < 0.01);
        // Ring body at (160, 70) was shifted from Red -> Green by clipped `hue2` adjustment!
        let ring_px = flat.get(160, 70).to_perceptual_srgba();
        assert!(ring_px[1] > ring_px[0] + 0.35, "Expected clipped hue2 green ring, got {ring_px:?}");
      }

    #[test]
    fn kalque_pipe_channel_mixer_guides_ppi_and_clbl_roundtrip_work() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(240, 160, bg="#0f172a", safe=16, ppi=300)
guide(120, vertical=true)
guide(80, vertical=false)
base = rect(140, 100, radius=16, fill="#ef4444") | place(50, 30) | clip_group(false) | color_tag(4)
accent = rect(80, 100, fill="#3b82f6") | place(110, 30) | blend("screen") | clip_to(base)
swap_rb = adj_channel_mixer(mono=false, r=(0, 0, 1, 0), g=(0, 1, 0, 0), b=(1, 0, 0, 0))
exp_boost = adj_exposure(exp=0.15, offset=0.0, gamma=1.0)
"##;
        let report = eval_script(&mut scene, code, Path::new("."), true).expect("channel mixer pipe script failed");
        assert_eq!(report.visible_layers, 4);
        assert_eq!(scene.current.guides.len(), 2);
        assert!((scene.current.resolution_ppi.0 - 300.0).abs() < 0.01);

        let psd = kalque_core::encode_psd_bytes(&scene);
        let doc = kalque_core::decode_psd_bytes(&psd, Path::new("mixr_pipe.psd")).expect("decode mixr_pipe.psd");
        assert!((doc.resolution.h_res_ppi - 300.0).abs() < 0.02);
        assert_eq!(doc.guides.len(), 2);
        assert_eq!(doc.layers[0].psd_meta.as_ref().unwrap().color_tag, 4);
        assert!(!doc.layers[0].psd_meta.as_ref().unwrap().blend_clipped_as_group);

        let flat = doc.composite_surface();
        // Left half of `base` (75, 80) was Red `#ef4444`, then `swap_rb` (`mixr`) swapped R<->B -> strong Blue!
        let px_left = flat.get(75, 80).to_perceptual_srgba();
        assert!(px_left[2] > px_left[0] + 0.45, "Expected mixr R<->B swap to turn red into blue, got {px_left:?}");
    }

    #[test]
    fn kalque_pipe_patterns_ptfl_overlay_stroke_and_psb_roundtrip_work() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(240, 180, bg="#0b1020", safe=16, ppi=300)
tile = group([
    layer(16, 16, fill="#1e293b"),
    layer(8, 8, fill="#f43f5e"),
    layer(8, 8, fill="#38bdf8") | move(8, 8)
])
define_pattern("NeonCheck", tile, w=16, h=16, id="a1b2c3d4-e5f6-4789-8abc-def012345678")

bg_pat = pattern_fill("NeonCheck", scale=100, angle=0, phase=(4, 4)) | vmask(vmask_rect(12, 12, 216, 156, radius=20))
badge = rect(120, 72, radius=16, fill="#ffffff") | place(60, 54) | fx_pattern_overlay("NeonCheck", opacity=0.85, blend="normal", scale=150, angle=25) | fx_stroke(size=6, pos="outside", pattern="NeonCheck", pat_scale=100)
"##;
        let report = eval_script(&mut scene, code, Path::new("."), true).expect("pattern pipe script failed");
        assert_eq!(report.visible_layers, 2);
        assert_eq!(scene.current.patterns.len(), 1);
        assert_eq!(scene.current.patterns[0].name, "NeonCheck");

        // Export to 64-bit PSB (`version = 2`) and re-decode!
        let (psb_bytes, _) = kalque_core::encode_scene_by_ext(&scene, "psb", false, 90).expect("export .psb");
        let doc = kalque_core::decode_psd_bytes(&psb_bytes, Path::new("pattern_pipe.psb")).expect("decode pattern_pipe.psb");
        assert_eq!(doc.version, 2);
        assert_eq!(doc.patterns.len(), 1);
        assert_eq!(doc.layers.len(), 2);
        assert!(doc.layers[0].psd_meta.as_ref().unwrap().pattern_fill.is_some());
        assert!(doc.layers[0].vector_mask.is_some());
        assert_eq!(doc.layers[1].styles.pattern_overlays.len(), 1);
        assert!(matches!(doc.layers[1].styles.strokes[0].fill, StyleFill::Pattern(_)));

        // Compare flattened scene vs PSB-reloaded composite!
        let orig_flat = scene.flatten();
        let reload_flat = doc.composite_surface();
        // Inside `bg_pat` at `(20, 20)` (`phase = (4, 4)` -> `(16, 16) mod 16 = (0, 0)` -> `#f43f5e` Rose Red!)
        let p_orig = orig_flat.get(20, 20).to_srgb8_dithered(0, 0).0;
        let p_reload = reload_flat.get(20, 20).to_srgb8_dithered(0, 0).0;
        assert!(p_orig[0] > 220 && p_reload[0] > 220, "orig={p_orig:?}, reload={p_reload:?}");
        assert!((i32::from(p_orig[0]) - i32::from(p_reload[0])).abs() <= 2);
    }

    #[test]
    fn all_120_operators_have_catalog_hint_and_gbnf_coverage() {
        let top_level_fns = [
            "sin", "cos", "sqrt", "abs", "str", "range", "canvas", "guide", "global_light", "del",
            "define_pattern", "pattern_fill", "import_psd", "group", "anchor", "brush", "dynamics",
            "line", "spline", "bezier", "arc", "along_alpha", "open", "brush_tex", "layer",
            "noise_layer", "rect", "ellipse", "gradient", "text", "span", "rich_text", "text_path",
            "adj_levels", "adj_curves", "adj_hsl", "adj_color_balance", "adj_channel_mixer",
            "adj_exposure", "adj_photo_filter", "adj_black_white", "adj_invert", "vmask_ellipse",
            "vmask_rect", "vmask_bezier", "badge_pill",
        ];
        let pipe_ops = [
            "move", "translate", "named", "clip_to", "fit", "resize", "perspective", "on_path",
            "magic_wand", "wand_cut", "select_color", "color_cut", "chroma_key", "lineart_fill",
            "grow", "shrink", "border", "color_balance", "vignette", "grain", "noise", "warp",
            "crop", "flip", "rot", "rotate", "place", "below", "above", "beside", "inside",
            "opacity", "fill_opacity", "fx_shadow", "fx_inner_shadow", "fx_outer_glow",
            "fx_inner_glow", "fx_stroke", "fx_color_overlay", "fx_pattern_overlay",
            "fx_grad_overlay", "fx_bevel", "fx_satin", "bake_styles", "blend", "clip_group",
            "knockout", "color_tag", "vmask", "mask", "levels", "curves", "hsl", "temp",
            "threshold", "posterize", "quantize", "blur", "sharpen", "median", "offset",
            "displace", "shadow", "stroke_out", "stroke", "pencil", "smudge", "heal", "heal_line",
            "clone", "dodge", "burn", "convolve", "erase",
        ];
        assert_eq!(top_level_fns.len(), 46);
        assert_eq!(pipe_ops.len(), 74);
        assert_eq!(top_level_fns.len() + pipe_ops.len(), 120);

        let all_cat = spec_topic("all").expect("topic=all");
        assert!(spec_topic("adj").expect("topic=adj").contains("adj_channel_mixer"));
        assert!(spec_topic("vmask").expect("topic=vmask").contains("vmask_bezier"));
        assert!(spec_topic("io").expect("topic=io").contains("300,000x300,000"));

        for &op in top_level_fns.iter().chain(pipe_ops.iter()) {
            assert!(
                op_usage_hint(op).is_some(),
                "Missing op_usage_hint for '{op}'"
            );
            assert!(
                spec_topic(op).is_ok(),
                "Direct spec_topic('{op}') operator lookup failed"
            );
            assert!(
                all_cat.contains(op),
                "Complete catalog (topic=all) missing operator '{op}'"
            );
        }
        for &pop in &pipe_ops {
            assert!(
                SPEC_PIPE_GBNF.contains(&format!("\"{pop}\"")),
                "GBNF pipe-op rule missing '\"{pop}\"'"
            );
        }
    }

    #[test]
    fn kalque_pipe_exports_editable_tysh_text_and_preserves_color_tagged_groups() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(640, 400, bg="#0b1020", safe=20, ppi=300)
hero_folder = group([
    badge_pill("PURE RUST ENGINE", bg="#0ea5e933", fg="#e0f2fe", stroke="#38bdf8", size=16, pad=(14, 6))
      | place(40, 32)
      | fx_outer_glow(blur=12, color="#38bdf866")
      | named("顶部胶囊徽章"),
    text("KALQUE 可编辑文本测试", font="cjk", size=36, weight=700, color="#f8fafc")
      | move(40, 96)
      | named("主标题"),
    text("支持 Photoshop / Photopea / GIMP 文本工具直接双击修改内容与字号。", font="cjk", size=18, weight=400, color="#cbd5e1", max_w=520, line_h=1.42)
      | move(40, 156)
      | named("多行段落说明")
], isolated=false) | move(12, 8) | color_tag("red")
"##;
        eval_script(&mut scene, code, Path::new("."), true).expect("editable tysh script failed");
        let psd_bytes = kalque_core::encode_psd_bytes(&scene);
        let doc = kalque_core::decode_psd_bytes(&psd_bytes, Path::new("editable_text.psd"))
            .expect("decode editable_text.psd");
        assert_eq!(doc.layers.len(), 1, "Top-level color-tagged group must remain a native lsct Group!");
        let top = &doc.layers[0];
        assert_eq!(top.psd_meta.as_ref().map(|m| m.color_tag), Some(1));
        match &top.kind {
            LayerKind::Group { children, .. } => {
                assert_eq!(children.len(), 3);
                // Child 0: badge_pill sub-group containing [胶囊底框, 胶囊文字 (TySh)]
                match &children[0].kind {
                    LayerKind::Group { children: pill_ch, .. } => {
                        assert_eq!(pill_ch.len(), 2);
                        let badge_ti = pill_ch[1]
                            .psd_meta
                            .as_ref()
                            .and_then(|m| m.text_info.as_ref())
                            .expect("badge_pill text child must carry TySh");
                        assert_eq!(badge_ti.text, "PURE RUST ENGINE");
                        assert!(badge_ti.box_bounds.is_none());
                    }
                    other => panic!("Expected badge_pill to export as 2-layer Group, got {other:?}"),
                }
                // Child 1: Point Text ("主标题") with parent group offset (12, 8) applied -> tx == 52.0
                let title_ti = children[1]
                    .psd_meta
                    .as_ref()
                    .and_then(|m| m.text_info.as_ref())
                    .expect("title layer must carry TySh");
                assert_eq!(title_ti.text, "KALQUE 可编辑文本测试");
                assert!(title_ti.box_bounds.is_none());
                assert!((title_ti.transform[4] - 52.0).abs() < 1e-3);
                // Child 2: Paragraph Box Text ("多行段落说明") with BoxBounds & custom line_h
                let body_ti = children[2]
                    .psd_meta
                    .as_ref()
                    .and_then(|m| m.text_info.as_ref())
                    .expect("paragraph layer must carry TySh");
                assert!(body_ti.box_bounds.is_some());
                assert!((body_ti.transform[4] - 52.0).abs() < 1e-3);
                assert!((body_ti.transform[5] - 164.0).abs() < 1e-3);
                assert!((body_ti.line_height_mult - 1.42).abs() < 0.02);
            }
            other => panic!("Expected unbaked Group, got {other:?}"),
        }
    }

    #[test]
    fn gimp_font_factory_resolves_aliases_per_glyph_fallback_and_warns_on_unknown_font() {
        let fonts_doc = spec_topic("fonts").expect("spec_topic('fonts')");
        assert!(fonts_doc.contains("Semantic Aliases"));

        let mut scene = CanvasScene::new();
        let code = r##"
canvas(520, 220, bg="#0b1020", safe=16)
latin_cjk = text("GIMP FontFactory 混排回退", font="sans", size=28, weight=700, italic=true, color="#f8fafc") | place(24, 24) | named("混排层")
missing_req = text("未知字体告警测试", font="NonExistentQuantumFont999", size=22, weight=400, color="#38bdf8") | place(24, 96) | named("回退层")
"##;
        let report = eval_script(&mut scene, code, Path::new("."), false).expect("font test script");
        assert_eq!(report.visible_layers, 2);
        assert!(
            report.layers[0].font.is_some(),
            "Expected resolved font name on LayerAudit"
        );
        // If host has at least one system font indexed, unknown font must emit `font_fallback(...)` warning!
        if !kalque_core::text::get_available_fonts().is_empty() {
            assert!(
                report.warnings.iter().any(|w| w.contains("font_fallback(回退层:")),
                "Expected font_fallback warning for NonExistentQuantumFont999, got {:?}",
                report.warnings
            );
            assert!(
                !report.warnings.iter().any(|w| w.contains("missing_glyphs(混排层")),
                "Expected zero missing_glyphs on per-glyph CJK fallback, got {:?}",
                report.warnings
            );
        }
    }

    #[test]
    fn kalque_pipe_rich_text_vertical_text_path_paint_and_gegl_filters_work() {
        let mut scene = CanvasScene::new();
        let code = r##"
canvas(480, 360, bg="#0b1020", safe=16)

# 1. Procedural noise + GEGL displace + offset + median + posterize + threshold
_disp_map = noise_layer(w=480, h=360, kind="perlin", scale=36, octaves=3, seed=9, tileable=true)
tex_bg = rect(200, 140, radius=16, fill="#38bdf8")
  | place(24, 24)
  | noise(amount=0.18, kind="simplex", scale=20, seed=3)
  | displace(_disp_map, amount_x=6, amount_y=6, mode="cartesian", edge="clamp")
  | median(r=1, percentile=0.5)
  | posterize(levels=5)
  | offset(4, 4, wrap=true)

# 2. Pixel-art 1px pencil + gap-closing lineart_fill + palette quantize
_ink = layer(120, 120)
  | pencil([(20, 20), (54, 20)], r=0.5, color="#ffffff", pixel_perfect=true)
  | pencil([(64, 20), (100, 20), (100, 100), (20, 100), (20, 20)], r=0.5, color="#ffffff")
sprite = layer(120, 120)
  | lineart_fill((60, 60), color="#f43f5e", max_gap=16, grow=1, ref=_ink)
  | stroke(line((25, 60), (95, 60)), brush=brush(r=6), dynamics=dynamics("calligraphy", color_stops=[(0,"#fbbf24"),(1,"#38bdf8")]))
  | quantize(colors=8, dither="bayer4", palette="pico8")
  | place(24, 200)

# 3. Rich inline spans + vertical CJK + curved text_path
rich_hdr = rich_text([
    span("KALQUE ", size=26, weight=800, color="#38bdf8", letter_spacing=3),
    span("v1.0 富文本", size=24, weight=600, color="#f8fafc", underline=true)
], max_w=220) | place(240, 28)

vert_poem = text("竖排排版（标点）\n无缝往返。", size=22, color="#e2e8f0", letter_spacing=3, vertical=true)
  | place(380, 110)

arch_lbl = text_path("GIMP 3 PARITY", arc((260, 250), 72, -150, -30), size=18, color="#fbbf24", letter_spacing=2, align="center")
"##;
        let report = eval_script(&mut scene, code, Path::new("."), false).expect("v10 pipe script");
        assert_eq!(report.visible_layers, 5);

        let psd = kalque_core::encode_psd_bytes(&scene);
        let doc = kalque_core::decode_psd_bytes(&psd, Path::new("v10_all.psd")).expect("decode v10_all.psd");
        let rich_ti = doc
            .find_layer_by_path("rich_hdr")
            .unwrap()
            .psd_meta
            .as_ref()
            .unwrap()
            .text_info
            .as_ref()
            .unwrap();
        assert_eq!(rich_ti.runs.len(), 2);
        assert!(rich_ti.runs[0].tracking > 50);
        assert!(rich_ti.runs[1].underline);

        let vert_ti = doc
            .find_layer_by_path("vert_poem")
            .unwrap()
            .psd_meta
            .as_ref()
            .unwrap()
            .text_info
            .as_ref()
            .unwrap();
        assert!(vert_ti.vertical);
    }
}
