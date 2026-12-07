//! 1:1 port of GIMP `app/text/gimpfontfactory.c` & `pdb/groups/fonts.pdb`:
//! Recursive system + user font directory scanner, standard generic aliases (`Sans-serif`, `Serif`, `Monospace`, `CJK-*`),
//! WASM host manifest bridge, weighted font resolver (`resolve_font_query`), and compact categorized catalog formatter.

use super::gimpfont::{
    is_sfnt_extension, parse_sfnt_bytes_faces, parse_sfnt_file_faces, FontCategory, FontScript,
    FontSlant, GimpFont,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Outcome of resolving a `font=` or PSD `FontSet` request against the available font catalog.
#[derive(Debug, Clone)]
pub struct ResolvedFontChoice {
    pub font: GimpFont,
    /// `true` if `requested` was empty, a semantic alias, or matched an installed/staged font;
    /// `false` when an explicit unknown font name had to fall back to the default font.
    pub matched_requested: bool,
}

thread_local! {
    /// Optional host-supplied font catalog for `wasm32-unknown-unknown` (`kalque_font_catalog_put`).
    static VIRTUAL_FONT_CATALOG: RefCell<Option<Vec<GimpFont>>> = const { RefCell::new(None) };
}

static NATIVE_FONT_CATALOG: OnceLock<Vec<GimpFont>> = OnceLock::new();

/// Inject or replace the in-memory font catalog (used by Node/WASM host or isolated unit tests).
pub fn vfs_set_font_catalog(fonts: Vec<GimpFont>) {
    VIRTUAL_FONT_CATALOG.with(|cell| {
        *cell.borrow_mut() = Some(fonts);
    });
}

/// Clear any virtual font catalog override.
pub fn vfs_clear_font_catalog() {
    VIRTUAL_FONT_CATALOG.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

/// Register a single in-memory `.ttf`/`.otf`/`.ttc` byte buffer's faces into the virtual catalog if needed.
pub fn parse_font_bytes_into_descriptors(bytes: &[u8], virtual_path: &str) -> Vec<GimpFont> {
    let mut counter = 90000_usize;
    parse_sfnt_bytes_faces(bytes, virtual_path, &mut counter)
}

/// Access all discovered fonts on the current machine (or injected WASM host manifest).
pub fn get_available_fonts() -> Vec<GimpFont> {
    if let Some(v) = VIRTUAL_FONT_CATALOG.with(|cell| cell.borrow().clone()) {
        if !v.is_empty() {
            return v;
        }
    }
    NATIVE_FONT_CATALOG
        .get_or_init(scan_system_font_catalog)
        .clone()
}

/// Collect standard platform system + user font directories + `KALQUE_FONT_PATH` (mirrors GIMP `font-path`).
pub fn platform_font_directories() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !dirs.contains(&p) {
            dirs.push(p);
        }
    };

    // 1. Custom `KALQUE_FONT_PATH` (`;` on Windows, `:` on Unix)
    if let Ok(custom) = std::env::var("KALQUE_FONT_PATH") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        for part in custom.split(sep).map(str::trim).filter(|s| !s.is_empty()) {
            push_unique(PathBuf::from(part));
        }
    }

    // 2. Windows system & per-user `AppData\Local\Microsoft\Windows\Fonts`
    if let Ok(windir) = std::env::var("SystemRoot").or_else(|_| std::env::var("WINDIR")) {
        push_unique(PathBuf::from(&windir).join("Fonts"));
    }
    push_unique(PathBuf::from("C:/Windows/Fonts"));
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        push_unique(
            PathBuf::from(local_app)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }

    // 3. macOS system, supplemental, library & user `~/Library/Fonts`
    push_unique(PathBuf::from("/System/Library/Fonts"));
    push_unique(PathBuf::from("/System/Library/Fonts/Supplemental"));
    push_unique(PathBuf::from("/Library/Fonts"));
    if let Ok(home) = std::env::var("HOME") {
        let hp = PathBuf::from(&home);
        push_unique(hp.join("Library/Fonts"));
        push_unique(hp.join(".local/share/fonts"));
        push_unique(hp.join(".fonts"));
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        push_unique(PathBuf::from(xdg).join("fonts"));
    }

    // 4. Linux / BSD / Nix / Termux standard font roots
    push_unique(PathBuf::from("/usr/share/fonts"));
    push_unique(PathBuf::from("/usr/local/share/fonts"));

    dirs
}

/// Recursively scan platform font directories and extract SFNT headers (`gimp_font_factory_load_names`).
pub fn scan_system_font_catalog() -> Vec<GimpFont> {
    let mut fonts: Vec<GimpFont> = Vec::new();
    let mut seen_files: BTreeSet<String> = BTreeSet::new();
    let mut counter = 0_usize;

    for root in platform_font_directories() {
        scan_dir_recursive(&root, 0, &mut seen_files, &mut fonts, &mut counter);
    }

    // Sort deterministically by family, weight, slant, index
    fonts.sort_by(|a, b| {
        a.family
            .cmp(&b.family)
            .then_with(|| a.weight.cmp(&b.weight))
            .then_with(|| (a.slant as u8).cmp(&(b.slant as u8)))
            .then_with(|| a.index.cmp(&b.index))
    });
    fonts
}

fn scan_dir_recursive(
    dir: &Path,
    depth: u32,
    seen_files: &mut BTreeSet<String>,
    out: &mut Vec<GimpFont>,
    counter: &mut usize,
) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let fname_os = entry.file_name();
        let fname = fname_os.to_string_lossy();
        if fname.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            scan_dir_recursive(&path, depth + 1, seen_files, out, counter);
        } else if (ft.is_file() || ft.is_symlink()) && is_sfnt_extension(&path) {
            let norm_key = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
            if seen_files.insert(norm_key) {
                let parsed = parse_sfnt_file_faces(&path, counter);
                out.extend(parsed);
            }
        }
    }
}

/// Check if `query` is an empty/default token or one of the built-in semantic aliases (`Sans-serif`, `Serif`, `Monospace`, `cjk`, `cjk-serif`, `cjk-kai`).
pub fn is_semantic_font_alias(query: &str) -> bool {
    let k = GimpFont::normalize_key(query);
    matches!(
        k.as_str(),
        ""
            | "default"
            | "auto"
            | "system"
            | "cjk"
            | "cjksans"
            | "cjkserif"
            | "cjkkai"
            | "cjkscript"
            | "sans"
            | "sansserif"
            | "serif"
            | "mono"
            | "monospace"
            | "code"
            | "song"
            | "songti"
            | "ming"
            | "kai"
            | "kaiti"
    )
}

/// Preferred well-known UI font priority rank (higher is preferred when picking generic aliases).
fn preferred_alias_rank(f: &GimpFont, want_cjk: bool) -> i32 {
    let low = f.family.to_ascii_lowercase();
    // Deprioritize ` UI` condensed metrics variants slightly behind main display face unless exact
    let ui_penalty = if low.ends_with(" ui") && want_cjk { -2 } else { 0 };
    let base = if want_cjk {
        if low.contains("source han") || low.contains("noto sans cjk") || low.contains("noto serif cjk") {
            if low.contains(" sc") { 50 } else { 42 }
        } else if low == "pingfang sc" || low == "microsoft yahei" {
            48
        } else if low.contains("harmonyos") || low.contains("misans") || low.contains("alibaba") {
            46
        } else if matches!(low.as_str(), "simhei" | "dengxian" | "heiti sc" | "simsun" | "songti sc") {
            40
        } else if matches!(low.as_str(), "kaiti" | "kaiti sc" | "stkaiti") {
            42
        } else if low.contains("droid sans fallback") || low.contains("wenquanyi") {
            34
        } else if f.primary_script == FontScript::Hani {
            28
        } else if f.covers_cjk {
            18
        } else {
            0
        }
    } else if matches!(
        low.as_str(),
        "inter" | "segoe ui" | "sf pro text" | "sf pro display" | "helvetica neue"
    ) {
        48
    } else if matches!(
        low.as_str(),
        "noto sans"
            | "roboto"
            | "arial"
            | "dejavu sans"
            | "liberation sans"
            | "times new roman"
            | "georgia"
            | "noto serif"
            | "dejavu serif"
    ) {
        44
    } else if low == "jetbrains mono" || low == "cascadia mono" || low == "cascadia code" || low == "fira code" || low == "sf mono" || low == "consolas" || low == "menlo" || low == "dejavu sans mono" {
        46
    } else {
        15
    };
    base + ui_penalty
}

fn style_closeness_bonus(f: &GimpFont, target_weight: u16, target_italic: bool) -> i32 {
    let w_diff = (i32::from(f.weight) - i32::from(target_weight)).abs();
    let w_score = (30 - (w_diff / 25)).max(0);
    let i_score = if f.slant.is_italic() == target_italic { 15 } else { 0 };
    w_score + i_score
}

/// Pick the best generic fallback font from `catalog` for a semantic alias or CJK/Latin fallback.
pub fn pick_semantic_font(
    catalog: &[GimpFont],
    alias: &str,
    target_weight: u16,
    target_italic: bool,
    needs_cjk: bool,
) -> Option<GimpFont> {
    if catalog.is_empty() {
        return None;
    }
    let key = GimpFont::normalize_key(alias);
    let want_mono = matches!(key.as_str(), "mono" | "monospace" | "code");
    let want_kai = matches!(key.as_str(), "cjkkai" | "cjkscript" | "kai" | "kaiti");
    let want_serif = matches!(key.as_str(), "serif" | "cjkserif" | "song" | "songti" | "ming");
    let want_cjk = needs_cjk
        || matches!(
            key.as_str(),
            "cjk" | "cjksans" | "cjkserif" | "cjkkai" | "cjkscript" | "song" | "songti" | "ming" | "kai" | "kaiti"
        );

    let best = catalog.iter().max_by_key(|f| {
        let mut score = 0_i32;
        if want_cjk {
            if f.covers_cjk {
                score += 200;
            }
            if f.primary_script == FontScript::Hani {
                score += 40;
            }
        }
        if want_mono && f.is_monospace {
            score += 150;
        } else if !want_mono && f.is_monospace {
            score -= 40;
        }
        if want_kai && f.is_script_kai {
            score += 160;
        } else if want_serif && f.is_serif {
            score += 140;
        } else if !want_serif && !want_kai && !f.is_serif && !f.is_script_kai {
            score += 60;
        }
        score += preferred_alias_rank(f, want_cjk);
        score += style_closeness_bonus(f, target_weight, target_italic);
        score
    })?;

    Some(best.clone())
}

/// Resolve a font query (`"Microsoft YaHei"`, `"微软雅黑"`, `"SimHei"`, `"Arial"`, PSD PostScript `"NotoSansCJKsc-Bold"`, or semantic alias `"cjk-serif"`)
/// using GIMP's `match_font` + `gimp_font_find_font` scoring algorithm!
pub fn resolve_font_query(
    requested: &str,
    target_weight: u16,
    target_italic: bool,
    needs_cjk: bool,
) -> Option<ResolvedFontChoice> {
    let catalog = get_available_fonts();
    resolve_font_query_in(&catalog, requested, target_weight, target_italic, needs_cjk)
}

pub fn resolve_font_query_in(
    catalog: &[GimpFont],
    requested: &str,
    target_weight: u16,
    target_italic: bool,
    needs_cjk: bool,
) -> Option<ResolvedFontChoice> {
    if catalog.is_empty() {
        return None;
    }
    let trimmed = requested.trim();
    if is_semantic_font_alias(trimmed) {
        let font = pick_semantic_font(catalog, trimmed, target_weight, target_italic, needs_cjk)?;
        return Some(ResolvedFontChoice {
            font,
            matched_requested: true,
        });
    }

    let target_slant = if target_italic {
        FontSlant::Italic
    } else {
        FontSlant::Normal
    };

    // 1. Exact lookup_name (`gimpfont0`) or PostScript name (`psd-load.c` `gimp_font_get_by_postscript_name`)
    if let Some(exact_ps) = catalog
        .iter()
        .find(|f| f.match_by_postscript_name(trimmed) || f.match_by_lookup_name(trimmed))
    {
        return Some(ResolvedFontChoice {
            font: exact_ps.clone(),
            matched_requested: true,
        });
    }

    // 2. GIMP 10-attribute weighted similarity (`gimp_font_find_font` across family / localized_family / fullname / psname)
    let mut best_sim = 0_i32;
    let mut best_face: Option<&GimpFont> = None;
    for f in catalog {
        let sim = f.similarity_score(
            Some(trimmed),
            Some(trimmed),
            None,
            Some(trimmed),
            None,
            target_weight,
            target_slant,
            5,
        );
        if sim > 0 {
            let total = sim * 10 + style_closeness_bonus(f, target_weight, target_italic);
            if total > best_sim {
                best_sim = total;
                best_face = Some(f);
            }
        }
    }
    if let Some(found) = best_face {
        return Some(ResolvedFontChoice {
            font: found.clone(),
            matched_requested: true,
        });
    }

    // 3. File stem or substring match (`psd-load.c` `gimp_fonts_get_list(font_name)` fallback!)
    let norm_q = GimpFont::normalize_key(trimmed);
    if norm_q.len() >= 2 {
        let mut sub_candidates: Vec<&GimpFont> = catalog
            .iter()
            .filter(|f| {
                let stem = Path::new(&f.file_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(GimpFont::normalize_key)
                    .unwrap_or_default();
                stem == norm_q
                    || GimpFont::normalize_key(&f.family).contains(&norm_q)
                    || GimpFont::normalize_key(&f.psname).contains(&norm_q)
                    || f.localized_family
                        .as_deref()
                        .is_some_and(|lf| GimpFont::normalize_key(lf).contains(&norm_q))
            })
            .collect();
        if !sub_candidates.is_empty() {
            sub_candidates.sort_by_key(|f| {
                std::cmp::Reverse(
                    (if needs_cjk && f.covers_cjk { 50 } else { 0 })
                        + preferred_alias_rank(f, needs_cjk)
                        + style_closeness_bonus(f, target_weight, target_italic),
                )
            });
            return Some(ResolvedFontChoice {
                font: sub_candidates[0].clone(),
                matched_requested: true,
            });
        }
    }

    // 4. Unmatched font -> fall back to best semantic system font and flag `matched_requested = false`!
    let fallback = pick_semantic_font(catalog, "sans", target_weight, target_italic, needs_cjk)?;
    Some(ResolvedFontChoice {
        font: fallback,
        matched_requested: false,
    })
}

/// Filter available fonts by case-insensitive substring or `|`-alternation pattern (`gimp_fonts_get_list(filter)`).
pub fn fonts_get_list(filter: Option<&str>) -> Vec<GimpFont> {
    let all = get_available_fonts();
    let Some(raw_f) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return all;
    };
    let terms: Vec<String> = raw_f
        .split('|')
        .map(GimpFont::normalize_key)
        .filter(|s| !s.is_empty())
        .collect();
    if terms.is_empty() {
        return all;
    }

    all.into_iter()
        .filter(|f| {
            let hay = format!(
                "{} {} {} {} {} {}",
                GimpFont::normalize_key(&f.family),
                GimpFont::normalize_key(f.localized_family.as_deref().unwrap_or("")),
                GimpFont::normalize_key(&f.psname),
                GimpFont::normalize_key(f.category().label()),
                f.primary_script.code(),
                if f.covers_cjk { "cjk" } else { "" }
            );
            terms.iter().any(|t| hay.contains(t))
        })
        .collect()
}

/// Suggest up to 3 available font family names matching the target script for actionable agent feedback.
pub fn suggest_similar_families(needs_cjk: bool) -> Vec<String> {
    let catalog = get_available_fonts();
    let mut picks: Vec<&GimpFont> = catalog
        .iter()
        .filter(|f| if needs_cjk { f.covers_cjk } else { true })
        .collect();
    picks.sort_by_key(|f| std::cmp::Reverse(preferred_alias_rank(f, needs_cjk)));
    let mut names = Vec::new();
    for f in picks {
        let disp = if let Some(ref loc) = f.localized_family {
            format!("{} ({loc})", f.family)
        } else {
            f.family.clone()
        };
        if !names.iter().any(|existing: &String| existing.starts_with(&f.family)) {
            names.push(disp);
            if names.len() >= 3 {
                break;
            }
        }
    }
    names
}

/// Format a compact, token-efficient grouped font catalog for AI agents (`inspect(topic="fonts", filter=...)`).
pub fn format_font_catalog_for_agent(filter: Option<&str>) -> String {
    let matched = fonts_get_list(filter);
    let mut out = String::from(
        "Available System Fonts (GIMP GimpFontFactory parity; pass family, localized name, PostScript name, path, or semantic alias to `text(..., font=...)`):\n\
         Semantic Aliases: \"cjk\" / \"cjk-sans\" | \"cjk-serif\" (Song/Ming) | \"cjk-kai\" (Kai/Script) | \"sans\" | \"serif\" | \"mono\"\n",
    );

    if matched.is_empty() {
        if let Some(flt) = filter.filter(|s| !s.trim().is_empty()) {
            out.push_str(&format!("No system fonts matched filter '{flt}'.\n"));
        } else {
            out.push_str("No host system fonts indexed (WASM fallback or custom `.ttf` via `putAsset` active).\n");
        }
        return out;
    }

    #[derive(Default)]
    struct FamilyAgg {
        localized: Option<String>,
        weights: BTreeSet<u16>,
        has_italic: bool,
        rank: i32,
    }

    let mut buckets: BTreeMap<FontCategory, BTreeMap<String, FamilyAgg>> = BTreeMap::new();
    for f in &matched {
        let cat = f.category();
        let fam_map = buckets.entry(cat).or_default();
        let agg = fam_map.entry(f.family.clone()).or_default();
        if agg.localized.is_none() && f.localized_family.is_some() {
            agg.localized.clone_from(&f.localized_family);
        }
        agg.weights.insert(f.weight);
        if f.slant.is_italic() {
            agg.has_italic = true;
        }
        let r = preferred_alias_rank(f, f.covers_cjk);
        if r > agg.rank {
            agg.rank = r;
        }
    }

    let total_families: usize = buckets.values().map(BTreeMap::len).sum();
    out.push_str(&format!(
        "Indexed: {} faces across {} families{}\n",
        matched.len(),
        total_families,
        filter
            .filter(|s| !s.trim().is_empty())
            .map(|q| format!(" (filter=\"{q}\")"))
            .unwrap_or_default()
    ));

    let max_per_cat = if filter.is_some_and(|s| !s.trim().is_empty()) {
        60_usize
    } else {
        18_usize
    };

    for (cat, fam_map) in buckets {
        let mut entries: Vec<(String, FamilyAgg)> = fam_map.into_iter().collect();
        entries.sort_by(|a, b| b.1.rank.cmp(&a.1.rank).then_with(|| a.0.cmp(&b.0)));

        let total_in_cat = entries.len();
        let shown: Vec<String> = entries
            .into_iter()
            .take(max_per_cat)
            .map(|(fam, agg)| {
                let w_list: Vec<String> = agg.weights.iter().map(u16::to_string).collect();
                let mut meta = w_list.join(",");
                if agg.has_italic {
                    meta.push_str(",i");
                }
                if let Some(loc) = agg.localized {
                    format!("{fam} ({loc}) [{meta}]")
                } else {
                    format!("{fam} [{meta}]")
                }
            })
            .collect();

        let overflow_note = if total_in_cat > max_per_cat {
            format!(" | +{} more (pass filter=... to narrow)", total_in_cat - max_per_cat)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "[{}] {}{}\n",
            cat.label(),
            shown.join(" | "),
            overflow_note
        ));
    }

    out
}
