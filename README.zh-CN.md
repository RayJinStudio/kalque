# Kalque

<p align="center">
  <a href="README.md">English</a> | <strong>简体中文</strong>
</p>

<p align="center">
  <strong>面向 AI Agent 与程序化图形工作流的纯 Rust 无头 2D 图层合成引擎</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust-dea584?logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/Footprint-~2%20MB%20Headless-f59e0b" alt="~2 MB Headless" />
  <img src="https://img.shields.io/badge/Runtime-Native%20%7C%20WebAssembly-654ff0?logo=webassembly" alt="WASM" />
  <img src="https://img.shields.io/badge/Protocol-MCP%20%26%20Agent%20Skill-0ea5e9" alt="MCP" />
  <img src="https://img.shields.io/badge/Formats-PSD%20%7C%2064--bit%20PSB%20%7C%20PNG%20%7C%20WebP%20%7C%20JPG%20%7C%20SVG%20%7C%20GBR-10b981" alt="Formats" />
  <img src="https://img.shields.io/badge/License-GPL--3.0-blue" alt="GPL-3.0 License" />
</p>

---

## 名称由来：为什么叫「Kalque」？

**Kalque** 源自法语版 Adobe Photoshop 与 GIMP 中表示 **「图层（Layer）」** 的官方术语 ***Calque***。在视觉艺术与语言学中，*Calque* 同时兼具双重意涵：

1. **半透明描摹（Tracing Overlay）**：原指画师使用的半透明描图纸，寓意在不破坏底层画面的前提下，通过层层叠加与笔触描摹进行精细创作。
2. **1:1 结构对译与复刻（Loan Translation）**：在语言学中指按源结构的脉络进行 1:1 的精准映射与复刻。

将首字母 *C* 改写为 ***K*** 代表 **Kernel（内核）**——象征这是一个在代码组织与数学模型上 **1:1 对齐 GNOME GIMP 核心架构**、以纯 Rust 编写的轻量级图形合成与绘画**内核**，专为 AI Agent 与确定性视觉创作打造。

---

## 软件概述

传统的端到端 AI 生图模型往往只能输出扁平、不可编辑的「死像素」位图——一旦出现文字拼写瑕疵、排版遮挡或局部细节偏差，只能反复抽卡重绘；而临时拼凑的常规图像处理脚本又缺乏专业线性色彩空间、真实湿画笔混色物理以及可编辑的 Adobe `.psd` / `.psb` 分层工程交付能力。

**Kalque** 打通了 AI Agent 自动化生成与人类设计师后期精修之间的断层：

- **极致轻量（仅约 2 MB）、纯 Rust 无头运行**：100% 采用安全 Rust 编写，完全无头（Headless）运行——零 C/C++ 系统图形库依赖、无需 GUI / X11 显示服务或 GPU 环境，也无需臃肿的无头浏览器。完整引擎体积**仅约 2 MB**（无论编译为独立原生二进制还是零依赖 `npx` WebAssembly 包），以毫秒级冷启动替代数百 MB 的桌面软件或繁重的 Python/Chromium 方案，轻松嵌入 AI Agent 沙箱、Serverless 函数、CI/CD 与浏览器端。
- **交付可编辑的分层源文件**：通过声明式管道语言 `Kalque-Pipe`（`.kq`），AI Agent 能够直接构建并导出包含完整图层树的 `.psd` / `.psb` 分层源文件（最高支持 `300,000 × 300,000` 像素），方便在 Photoshop、Photopea 或 GIMP 中无缝手工微调。
- **1:1 对齐 GIMP 的纯 Rust 实现**：在源码目录结构与核心图形能力（图层混合、画笔绘制、涂抹混色、瑕疵修图与滤镜变换等）上与 GNOME GIMP 保持 1:1 对齐，全部采用纯 Rust 重新实现。
- **Agent 原生视觉质检与试错护栏**：专为 AI Agent 闭环创作设计——内置 6 项自动化视觉质检（检测画面越界 `OVF`、文字对比度 `WCAG`、主体遮挡 `OCC`、高光过曝 `CLIP`、液化撕裂 `TEAR` 与修图接缝 `SEAM`），配合严格模式违规自动回滚、场景快照撤销（`checkpoint` / `rollback` / `undo`）、视觉标注调试图以及 GBNF 语法约束，让 Agent 能够安全试错、自我修正。

---

## 演示案例（Demos）

### Demo 1：油画风格笔刷 1:1 绘画复刻

> **提示词（Prompt）：** `使用Kalque用画笔等工具绘制这个图片。不使用其他语言等工具，模仿人类绘画流程进行绘制，尽可能一比一还原，可以自定义一些笔刷。`

接入 Kalque MCP 服务后，AI Agent 对原图构图、色块与线条进行分析，调用画笔等算子在画布上一笔一画地进行 1:1 描摹复刻——从底色铺陈、肌理笔触、五官轮廓勾勒到湿画笔边缘过渡，完整重现原画神态并赋予细腻的油画质感。

| 原始参考图 (`doc/chiikawa_orign.jpg`) | Kalque 油画笔刷复刻 (`doc/chiikawa_draw.png`) |
| :---: | :---: |
| <img src="doc/chiikawa_orign.jpg" alt="Chiikawa 原始参考图" width="420" /> | <img src="doc/chiikawa_draw.png" alt="Kalque 油画风格复刻结果" width="420" /> |

<p align="center">
  <img src="doc/chiikawa_timelapse.gif" alt="Chiikawa 逐笔绘制延时动图" width="720" />
  <br />
  🎬 <a href="doc/chiikawa_timelapse.mp4"><strong>点击观看逐笔绘制延时视频（MP4）</strong></a>
</p>

---

### Demo 2：结构化可手工微调的软件宣传海报设计

> **提示词（Prompt）：** `使用Kalque设计一张Kalque软件的宣传海报，图层设计要合理方便手工微调`

使用 Kalque 从零构建整张产品宣传海报：按视觉模块合理划分嵌套图层组（`lsct`）与颜色标签，所有中英文标题与正文均导出为原生可编辑的 Adobe `TySh` 文本层，卡片高光、斜面浮雕、内外发光、渐变描边与投影均采用非破坏性 `lfx2` 图层样式配合 `vmsk` 矢量蒙版及 `PtFl` 图案填充生成。设计师直接打开导出的源文件即可自由改字、移动组件或微调光影参数。

<p align="center">
  <img src="doc/poster.png" alt="Kalque 软件宣传海报设计" width="760" />
</p>

<p align="center">
  <img src="doc/poster_timelapse.gif" alt="Kalque 海报分层构建延时动图" width="720" />
  <br />
  🎬 <a href="doc/poster_timelapse.mp4"><strong>点击观看海报分层构建延时视频（MP4）</strong></a>
</p>

---

## 具体功能与技术特性

### 1. 全保真无损 PSD 与 64 位 PSB 分层工程引擎
- **双向 `.psd` / `.psb` 读写**：支持多通道 `.psd` 与最高 `300,000 × 300,000` 像素的 64 位 `.psb` 大型文档导入导出（画布超过 `30,000` 像素自动升级为 `.psb`），支持流式 PackBits RLE 编码及 RGB、CMYK、Lab、灰度、索引色、多通道与 1/8/16/32 位色深解析。
- **原生可编辑文本层（`TySh` / `Txt2`）**：内置中英文 TrueType/OpenType 字形排版渲染，并在导出 `.psd`/`.psb` 时生成完整的 Adobe ATE `EngineData` 描述符，点文本、段落文本框与胶囊徽章均可在主流设计软件中直接双击编辑文字与字号。
- **非破坏性图层样式（`lfx2` / `lrFX`）**：基于精确二维欧氏距离变换（2D EDT）实时渲染并双向序列化投影、内阴影、外发光、内发光、颜色/渐变/图案叠加、内/中/外描边、斜面与浮雕、光泽（Satin）以及 `iOpa` 填充不透明度（支持多重叠加 `*Multi` 样式）。
- **无损调整层、贝塞尔矢量蒙版与图案引擎**：完整支持 9 类 PSD 无损调整层（色阶 `levl`、曲线 `curv`、色相/饱和度 `hue2`、色彩平衡 `blnc`、通道混合器 `mixr`、曝光度 `expA`、照片滤镜 `phfl`、黑白 `blwh`、反相 `nvrt`）、8× 超采样抗锯齿三次贝塞尔矢量蒙版 `vmsk`（支持合并/减去/交叉/排除布尔运算）、`Patt`/`Pat2`/`Pat3` 图案库与 `PtFl` 无损图案填充层，以及 `SoLd`/`lnk2` 智能对象。

### 2. 程序化绘画、修图、抠图合成与透视液化
- **画笔与纹理印章引擎**：支持 Catmull-Rom 样条、三次贝塞尔、圆弧及 Alpha 轮廓路径弧长重采样；内置高斯硬度参数画笔与沿切线自动旋转的 `.gbr` / SVG / PNG / WebP 纹理画笔，支持笔锋渐隐（Taper）与镜像/万花筒曼陀罗对称绘画。
- **真实湿画笔混色与无缝瑕疵修复**：在线性直通 RGBA 空间实现带拾色缓冲区的湿画笔涂抹（`smudge`），内置 500 次自适应超松弛迭代（SOR）泊松拉普拉斯无缝修复（`heal` / `heal_line`）、仿制图章（`clone`）、减淡/加深（`dodge`/`burn`）与局部卷积模糊/锐化。
- **抠图、三维透视贴合与印刷预检**：内置带溢色抑制的 YCbCr 色度键绿幕抠图（`chroma_key`）、连续魔棒（`magic_wand` / `wand_cut`）、全局色彩选择与形态学扩边/缩边去白边（`grow`/`shrink`/`border`）、8 自由度单应性四点透视变换（`perspective`）、无折叠逆位移场液化（`warp`），并附带 `kalque-print` 印刷预检工具（审计 CMYK 总墨量 TIC、超色域比例、300 DPI 物理尺寸与出血边缘透明度）。

### 3. 极致轻量无头运行时与 Agent 原生护栏
- **约 2 MB 零依赖无头（Headless）体积**：从底层色彩混色到图像/PSD 编解码全部由纯 Rust 实现，不依赖 Cairo、GEGL、ImageMagick 或图形界面环境；单文件原生程序与 `.wasm` 模块体积均仅约 **2 MB**，跨 Linux、macOS、Windows、Node.js、Deno、Bun 与浏览器即开即用。
- **6 项自动化视觉质检与违规回滚**：每次执行自动审计安全区/画布越界率（`OVF`）、文本可读性对比度（`WCAG`）、主体遮挡率（`OCC`）、高光过曝率（`CLIP`）、液化网格撕裂（`TEAR`）与修复接缝连续性（`SEAM`）；开启 `strict=true` 时一旦违规即自动回滚画布并返回诊断提示，同时支持随时保存检查点与多步撤销。
- **可视化调试标注、语法约束与低上下文自省**：支持导出叠加安全区、图层包围盒与画笔轨迹的诊断标注图（`annotate=true`）；提供标准 GBNF 语法文件（[`grammar/kalque_pipe.gbnf`](grammar/kalque_pipe.gbnf)）供 `llama.cpp` / `vLLM` / `XGrammar` 约束解码消除语法错误，并通过 4 个精简 MCP 工具按需查询算子签名以节省上下文开销。

<details>
<summary><strong>查看与 GNOME GIMP 源码树的 1:1 模块映射关系（<code>crates/kalque-core/src/</code>）</strong></summary>

<br />

为了让熟悉图形学与 GNOME GIMP 的开发者能够直观阅读和扩展代码，`kalque-core` 的目录与模块严格按照 GIMP 的 C 源码树进行 1:1 拆解：

| GIMP C 源码路径 (`gimp/`) | `kalque-core/src/` 对应模块 | 核心职责 |
| :--- | :--- | :--- |
| `app/core/gimpbuffer.c` | `app/core/gimpbuffer.rs` | `64×64` 写时复制（`Arc<Tile64>`）`TileSurface` 瓦片缓冲 |
| `app/core/gimpimage*.c` | `app/core/gimpimage.rs`, `gimpimage_audit.rs` | `CanvasScene` 画布状态、PPI 分辨率、参考线、图案表、CoW 撤销与 6 项视觉质检 |
| `app/core/gimplayer.c` | `app/core/gimplayer.rs` | `Layer`、`LayerKind`（栅格、形状、文本、图层组、调整层）与样式烘焙 |
| `app/core/gimpprojection.c`, `gimpgrouplayer.c` | `app/core/gimpprojection.rs` | 穿透组（`pass`）与隔离组（`norm`）、`clbl` 剪贴蒙版链、`knko` 挖空合成 |
| `app/core/gimpbezierdesc.c`, `gimpscanconvert.c` | `app/core/gimpbezierdesc.rs` | 三次贝塞尔子路径、Pathfinder 布尔运算与 8× 亚像素抗锯齿扫描线光栅化 |
| `app/core/gimpbrush*.c` | `app/core/gimpbrush.rs` | GIMP `.gbr` 灰度与 RGBA 画笔编解码器 |
| `app/core/gimppattern.c` | `app/core/gimppattern.rs` | `PatternBitmap`、`PsdPattern`、`PsdPatternFillSpec` 与周期双线性/箱式抗混叠采样 |
| `app/core/gimpchannel-select.c`, `gimplineart.c` | `app/core/gimpchannel_select.rs`, `gimplineart.rs` | 魔棒工具、按颜色选择、YCbCr 绿幕色度键、手绘线稿自动闭合填色与形态学扩边/缩边 |
| `app/core/gimpdynamics*.c`, `gimpimage-convert-indexed.c` | `app/core/gimpdynamics.rs`, `gimpimage_convert_indexed.rs` | 笔刷动力学映射矩阵、CIE Lab 中位切分索引色调色板与 Floyd-Steinberg/Bayer 抖动量化 |
| `app/core/gimpdrawable-*.c` | `app/core/gimpdrawable_fill.rs`, `_transform.rs`, `_filters.rs` | 解析 SDF 圆角矩形/椭圆、多色标渐变、四点透视、液化变形、Lanczos-3 缩放与空间滤镜 |
| `app/core/gimpimagefile.c` | `app/core/gimpimagefile.rs` | WASM 内存虚拟文件系统 + 自适应 PNG / JPEG / WebP / SVG / GBR / PSD / PSB 加载器 |
| `app/operations/layer-modes/*.c` | `app/operations/layer_modes/*.rs` | `RGB_LINEAR`、`RGB_PERCEPTUAL` 与 `CIE LAB` 混合色彩空间及 Porter-Duff 混合核 |
| `app/operations/gimpoperation*.c` | `app/operations/gimpoperation*.rs` | 色阶、曲线、色相饱和度、色彩平衡、通道混合器、曝光度、阈值、色调分离、环绕偏移、置换贴图、程序化噪点、中值滤波与二维距离变换 |
| `app/paint/*.c` | `app/paint/*.rs` | 笔迹重采样、平铺/曼陀罗对称绘画、硬边像素铅笔、纹理笔刷、湿涂抹、SOR 泊松无缝修复、图章与减淡加深 |
| `app/text/*.c` | `app/text/gimptextlayout.rs`, `gimptextlayer.rs`, `gimptext_path.rs` | 中英文排版渲染、同层多样式 `span`、字间距、中日韩竖排、文字沿路径排布与 `TySh` 富文本 |
| `plug-ins/common/file-*.c` | `plug_ins/common/file_png_jpg_webp_svg.rs` | 无损 PNG / WebP、JPEG、SVG 布局蓝图及按扩展名路由导出 |
| `plug-ins/file-psd/*.c` | `plug_ins/file_psd/*.rs` | 完整 Section 1–5 PSD 与 64 位 PSB 解析器、`lfx2`/`TySh`/`vmsk`/`Patt`/`SoLd` 编解码与流式导出 |

</details>

---

## `Kalque-Pipe`（`.kq`）算子简介

`Kalque-Pipe` 是一套简洁、确定性的声明式图形管道语言，支持持久化图层变量、`def` 参数化宏函数、`[expr for i in range(n)]` 列表推导式、相对锚点排版（`below` / `above` / `beside` / `inside`）以及从左至右的 `|` 管道链式变换：

```python
canvas(1200, 630, bg="#0b1020", safe=48, ppi=300)
global_light(angle=125, alt=35)

玻璃卡片 = rect(480, 320, radius=24, fill="#ffffff")
  | place(at=anchor("right_safe"))
  | fill_opacity(0.08)
  | fx_grad_overlay([(0, "#38bdf844"), (1, "#a855f733")], angle=120)
  | fx_stroke(size=2, pos="inside", stops=[(0, "#38bdf8"), (1, "#f472b6")])
  | fx_shadow(blur=24, dist=14, color="#020617cc")
  | named("右侧玻璃卡片")

顶部标签 = badge_pill("EDITABLE PSD", bg="#0ea5e933", fg="#7dd3fc", stroke="#38bdf8", size=16)
  | place(at=anchor("top_left_safe"), dy=32)

主标题 = text("面向 AI Agent 的\n可编辑分层图形引擎", size=52, weight=700, color="#f8fafc", max_w=540)
  | below(顶部标签, gap=24)
  | fx_outer_glow(blur=16, color="#38bdf866")
  | named("主标题_可编辑文本")
```

### 内置算子分类总览（共 120 个内置算子 = 46 个顶层函数 + 74 个 `|` 管道算子）

| 算子类别 | 代表算子 | 功能说明 |
| :--- | :--- | :--- |
| **1. 画布、文档与数学辅助** | `canvas`, `global_light`, `guide`, `define_pattern`, `import_psd`, `del`, `range`, `sin`, `cos`, `sqrt`, `abs`, `str` | 初始化画布尺寸/安全边距/PPI、设置全局光源与参考线、注册图案、导入 `.psd`/`.psb` 及几何三角计算 |
| **2. 图层源、噪点、形状、富文本与动力学路径** | `open`, `layer`, `noise_layer`, `pattern_fill`, `group`, `rect`, `ellipse`, `gradient`, `text`, `span`, `rich_text`, `text_path`, `badge_pill`, `anchor`, `brush`, `brush_tex`, `dynamics`, `line`, `spline`, `bezier`, `arc`, `along_alpha` | 加载素材、生成程序化噪点层、多样式行内富文本/竖排/沿路径文字、笔刷动力学映射与画笔轨迹构建 |
| **3. PSD 无损调整层与矢量蒙版** | `adj_levels`, `adj_curves`, `adj_hsl`, `adj_color_balance`, `adj_channel_mixer`, `adj_exposure`, `adj_photo_filter`, `adj_black_white`, `adj_invert`, `vmask_ellipse`, `vmask_rect`, `vmask_bezier` | 创建可在 Photoshop 中二次调节的非破坏性调色层，以及支持布尔运算的贝塞尔矢量蒙版子路径 |
| **4. 相对排版、几何变换与混合（`\|`）** | `move`/`translate`, `place`, `below`, `above`, `beside`, `inside`, `fit`, `resize`, `crop`, `flip`, `rot`/`rotate`, `perspective`, `on_path`, `warp`, `named`, `opacity`, `fill_opacity`, `blend`, `clip_to`, `clip_group`, `knockout`, `color_tag` | 免手算坐标的相对排版、四点透视贴合、沿曲线变形排布、液化变形、混合模式、剪贴蒙版与挖空 |
| **5. 选区、线稿闭合填色、抠图与蒙版（`\|`）** | `lineart_fill`, `chroma_key`, `magic_wand`, `wand_cut`, `select_color`, `color_cut`, `grow`, `shrink`, `border`, `mask`, `vmask` | 手绘线稿自动缺口闭合填色、绿幕抠图去溢色、魔棒及按色抠图、选区扩缩去白边与矢量蒙版 |
| **6. PSD 非破坏性图层样式 `lfx2`（`\|`）** | `fx_shadow`, `fx_inner_shadow`, `fx_outer_glow`, `fx_inner_glow`, `fx_stroke`, `fx_color_overlay`, `fx_grad_overlay`, `fx_pattern_overlay`, `fx_bevel`, `fx_satin`, `bake_styles` | 为图层挂载可随时修改的投影、发光、渐变/图案描边、斜面浮雕等 Photoshop 图层样式（或用 `bake_styles()` 栅格化） |
| **7. 像素调色、GEGL 滤镜与绘画内核（`\|`）** | `levels`, `curves`, `color_balance`, `hsl`, `temp`, `threshold`, `posterize`, `quantize`, `vignette`, `grain`, `noise`, `blur`, `sharpen`, `median`, `offset`, `displace`, `shadow`, `stroke_out`, `stroke`, `pencil`, `smudge`, `heal`, `heal_line`, `clone`, `dodge`, `burn`, `convolve`, `erase` | 像素调色、索引色抖动量化、环绕偏移/置换贴图/噪点/中值滤波、硬边像素铅笔、动力学笔刷、湿涂抹与泊松无缝修图 |

> 可随时通过命令行 `npx kalque spec --topic all` 或 MCP 的 `inspect(op="<算子名>")` 查询全部 120 个算子的精确参数签名。

---

## 安装与使用方式

### 1. 通过 `npx` / npm 免编译运行（WebAssembly）

在任何安装了 Node.js 的跨平台环境中，无需安装 Rust 工具链或任何系统图形依赖库即可直接运行：

```bash
# 执行 .kq 脚本，开启严格视觉质检并同时导出 PNG 预览图与可编辑分层 PSD
npx kalque eval examples/hero_poster.kq --strict --out poster.png --out poster.psd

# 对脚本进行 6 项视觉质检审计（OVF、WCAG、OCC、CLIP、TEAR、SEAM）并输出 JSON 报告
npx kalque lint --json examples/hero_poster.kq

# 查看算子目录、指定领域说明（如 paint / psd / fx）或导出 GBNF 约束语法
npx kalque spec --topic all
npx kalque spec --topic paint
npx kalque spec --gbnf
```

也可以全局安装命令行工具：

```bash
npm install -g kalque
kalque eval script.kq --strict --out output.png --out output.psb
```

### 2. 配置 MCP Server（接入 Claude Desktop、Cursor、Windsurf、Cline 等 AI Agent）

在支持 MCP（Model Context Protocol）的客户端配置文件中添加以下配置，即可让 AI Agent 直接调用 Kalque 进行绘画创作、分层排版、自检回滚与源文件导出：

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

*（如果通过源码编译了原生版本，也可将 `"command"` 直接指向原生 `kalque-mcp` 可执行文件以获得极致的本地吞吐性能。）*

MCP 服务共提供 4 个精简工具：
- **`eval`**：在持久化画布会话中执行 `Kalque-Pipe` 代码（默认 `strict=true` 违规自动回滚；传入 `out` 可直接导出 `.png`/`.jpg`/`.webp`/`.psd`/`.psb`/`.svg` 并向多模态模型内联返回预览图）。
- **`inspect`**：只读查询完整算子目录（`topic="all"`）、分主题文档（`paint`、`psd`、`fx`、`adj`、`vmask` 等）、单个算子精确签名（如 `op="smudge"`）或当前场景/图层的质检报告。
- **`tx`**：画布会话状态与事务快照管理（支持 `checkpoint` 保存快照、`rollback` 回滚、`undo` 撤销、`reset` 重置），方便 Agent 分阶段安全试错。
- **`export`**：将当前画布导出为一种或多种目标格式，支持开启 `annotate=true` 叠加安全区、图层包围盒与画笔轨迹标注图层以便视觉调试。

Agent 技能规范文档详见 [`SKILL.md`](SKILL.md) 与 [`llms.txt`](llms.txt)。

### 3. 作为 JavaScript / TypeScript WebAssembly SDK 调用

零第三方 npm 依赖，可直接集成于 Node.js、Deno、Bun 或浏览器前端应用中：

```javascript
import { writeFileSync } from "node:fs";
import { loadKalque } from "kalque";

const kalque = await loadKalque();
const session = kalque.createSession();

const report = session.eval(`
  canvas(800, 450, bg="#0f172a", safe=32)
  标题 = text("你好，Kalque", size=48, weight=700, color="#f8fafc")
    | place(at=anchor("center"))
    | fx_outer_glow(blur=14, color="#38bdf8aa")
`);
console.log(report);

writeFileSync("hello.png", session.exportBytes("png"));
writeFileSync("hello.psd", session.exportBytes("psd"));
session.dispose();
```

### 4. 从 Rust 源码编译原生二进制文件

从源码编译可生成零外部动态库依赖的高性能原生可执行文件（`kalque`、`kalque-mcp` 以及印刷预检工具 `kalque-print`）：

```bash
# 1. 运行工作区全部单元测试与 PSD/PSB 往返集成测试
cargo test --workspace --all-targets

# 2. 编译优化后的原生可执行程序（产物位于 target/static-release/）
cargo build --profile static-release --workspace

# 3. 运行印刷预检审计工具（检查 CMYK 总墨量、超色域比例、300 DPI 尺寸与出血区覆盖率）
./target/static-release/kalque-print examples/hero_poster.kq

# 4. （可选）重新编译 WebAssembly 模块并运行 Node/MCP 端到端冒烟测试
npm run build:wasm
npm test
```

---

## 支持的文件格式

| 格式 | 导入 (`open` / `import_psd`) | 导出 (`--out` / `export`) | 特性说明 |
| :--- | :---: | :---: | :--- |
| **Adobe PSD (`.psd`)** | ✅ | ✅ | 多通道、嵌套图层组、`TySh` 可编辑文本、`lfx2` 样式、无损调整层、`vmsk`、`Patt`/`PtFl`、`SoLd` 智能对象 |
| **Adobe PSB (`.psb`)** | ✅ | ✅ | 64 位超大型文档格式，最高支持 `300,000 × 300,000` 像素与流式 RLE 编码 |
| **PNG (`.png`)** | ✅ | ✅ | 无损 RGBA8，导出时从线性浮点执行有序抖动防色带量化 |
| **WebP (`.webp`)** | ✅ | ✅ | 支持透明通道的无损 WebP 编解码 |
| **JPEG (`.jpg`, `.jpeg`)** | ✅ | ✅ | 支持 `1..100` 质量参数调节与 PSD 内嵌 JFIF 缩略图解析 |
| **SVG (`.svg`)** | ✅ | ✅ | 导入基于 `resvg` 矢量光栅化；导出支持生成结构化布局蓝图 |
| **GIMP 画笔 (`.gbr`)** | ✅ | ✅ | 支持灰度掩码与 RGBA 彩色印章笔尖导入导出 |

---

## 开源协议（License）

本项目基于 [GNU General Public License v3.0（或更高版本）](LICENSE)（`GPL-3.0-or-later`）协议开源。

`kalque-core` 中的核心图层合成、画笔涂抹修图与 PSD/PSB 解析导出子系统基于 [GNOME GIMP](https://www.gimp.org/)（`GPL-3.0-or-later`）以纯 Rust 移植与扩展，特此致谢上游开源社区。
