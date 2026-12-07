//! Icons: the bundled Phosphor glyphs (`icon_codes.rs`, used inside ordinary text such as
//! `format!("{} Refresh", icons::ARROWS_CLOCKWISE)`) and refined, understated file & folder
//! icons painted crisply in the file tree and open editor tabs.

use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Stroke, pos2, vec2};

pub use super::icon_codes::*;
use super::style::{self, Palette};

/// How one file entry's icon is painted.
enum FileVisual {
    /// A bundled Phosphor glyph in a calm, desaturated accent tone.
    Glyph(&'static str, Color32),
    /// A restrained tinted language pill (`RS`, `TS`, `JS`, `PY`, `GO`, …) — subtle tint fill
    /// with crisp ink, never harsh solid neon blocks.
    Badge(&'static str, Color32),
    /// A clean monospace symbol (`{}` for JSON).
    Symbol(&'static str, Color32),
}

fn is_dark(p: &Palette) -> bool {
    p.chrome.r() < 0x80
}

/// Picks a calm, desaturated color tuned for Obsidian Dark vs Warm Paper Light backgrounds.
const fn tone(dark: bool, d: u32, l: u32) -> Color32 {
    let v = if dark { d } else { l };
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Folders use ONE cohesive, understated neutral slate tone (no rainbow clutter), with
/// build/generated directories subtly recessed.
fn folder_color(name: &str, dark: bool) -> Color32 {
    let low = name.to_ascii_lowercase();
    match low.as_str() {
        "dist" | "build" | "out" | "target" | "node_modules" | ".git" | ".next" | ".cache" | "vendor" => {
            tone(dark, 0x5B626E, 0x9197A2)
        }
        _ => tone(dark, 0x7E8899, 0x6F7888),
    }
}

/// Resolves the refined icon & muted ecosystem tint for a file name (filename rules first, then extension).
fn resolve_file_visual(name: &str, is_link: bool, p: &Palette) -> FileVisual {
    let dark = is_dark(p);
    // Restrained, editorial palette — recognizable per language without screaming neon colors.
    let rust = tone(dark, 0xD98A6C, 0xA84C2C);
    let blue = tone(dark, 0x7BA6E0, 0x2B5EA3);
    let cyan = tone(dark, 0x6EB8C9, 0x1F6F82);
    let gold = tone(dark, 0xD4B86A, 0x8F6B14);
    let sage = tone(dark, 0x79BA91, 0x2B7349);
    let coral = tone(dark, 0xD48070, 0xA64234);
    let violet = tone(dark, 0xA994D6, 0x674B9E);
    let rose = tone(dark, 0xCF849B, 0x9C3E5B);
    let slate = tone(dark, 0x8E95A3, 0x68707D);

    if is_link {
        return FileVisual::Glyph(LINK_SIMPLE, cyan);
    }
    let low = name.to_ascii_lowercase();

    // Special filenames (matched before generic extension rules).
    match low.as_str() {
        ".ternarycode.toml" => return FileVisual::Glyph(LIGHTNING, blue),
        "cargo.toml" => return FileVisual::Glyph(PACKAGE, rust),
        "cargo.lock" => return FileVisual::Glyph(LOCK_SIMPLE, slate),
        "package.json" => return FileVisual::Glyph(PACKAGE, sage),
        "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "bun.lock" | "bun.lockb" | "poetry.lock"
        | "gemfile.lock" | "composer.lock" | "flake.lock" => {
            return FileVisual::Glyph(LOCK_SIMPLE, slate);
        }
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" => {
            return FileVisual::Glyph(GIT_BRANCH, coral);
        }
        "license" | "license.md" | "license.txt" | "copying" | "notice" => {
            return FileVisual::Glyph(SHIELD_CHECK, gold);
        }
        "dockerfile" | ".dockerignore" | "compose.yml" | "compose.yaml" => {
            return FileVisual::Glyph(PACKAGE, blue);
        }
        "makefile" | "cmakelists.txt" | "justfile" | "rakefile" | "procfile" => {
            return FileVisual::Glyph(WRENCH, slate);
        }
        ".env" => return FileVisual::Glyph(KEY, gold),
        _ => {}
    }
    if low.starts_with("readme") {
        return FileVisual::Glyph(BOOK_OPEN, blue);
    }
    if low.starts_with("docker-compose") || low.starts_with("dockerfile.") {
        return FileVisual::Glyph(PACKAGE, blue);
    }
    if low.starts_with(".env.") {
        return FileVisual::Glyph(KEY, gold);
    }
    if low.starts_with("tsconfig") || low.starts_with("jsconfig") {
        return FileVisual::Glyph(GEAR_SIX, blue);
    }

    let ext = low.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "rs" => FileVisual::Badge("RS", rust),
        "ts" | "mts" | "cts" => FileVisual::Badge("TS", blue),
        "tsx" => FileVisual::Badge("TX", cyan),
        "js" | "mjs" | "cjs" => FileVisual::Badge("JS", gold),
        "jsx" => FileVisual::Badge("JX", cyan),
        "py" | "pyi" => FileVisual::Badge("PY", blue),
        "go" => FileVisual::Badge("GO", cyan),
        "swift" => FileVisual::Badge("SW", coral),
        "dart" => FileVisual::Badge("DT", cyan),
        "vue" => FileVisual::Badge("VU", sage),
        "svelte" => FileVisual::Badge("SV", coral),
        "java" => FileVisual::Badge("JV", rust),
        "kt" | "kts" => FileVisual::Badge("KT", violet),
        "c" | "h" => FileVisual::Badge("C", blue),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => FileVisual::Badge("C+", blue),
        "cs" => FileVisual::Badge("C#", violet),
        "php" => FileVisual::Badge("PH", violet),
        "rb" => FileVisual::Badge("RB", rose),
        "lua" => FileVisual::Badge("LU", blue),
        "zig" => FileVisual::Badge("ZG", gold),
        "json" | "jsonc" | "json5" => FileVisual::Symbol("{}", gold),
        "html" | "htm" => FileVisual::Glyph(CODE, coral),
        "css" => FileVisual::Glyph(FILE_CSS, blue),
        "scss" | "sass" | "less" => FileVisual::Glyph(FILE_CSS, rose),
        "md" | "mdx" | "markdown" => FileVisual::Glyph(FILE_MD, blue),
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => FileVisual::Glyph(TERMINAL, sage),
        "toml" | "ini" | "cfg" | "conf" | "properties" | "env" => FileVisual::Glyph(GEAR_SIX, slate),
        "yml" | "yaml" => FileVisual::Glyph(LIST, coral),
        "xml" | "plist" | "xaml" => FileVisual::Glyph(CODE, gold),
        "sql" | "sqlite" | "sqlite3" | "db" => FileVisual::Glyph(TABLE, gold),
        "lock" => FileVisual::Glyph(LOCK_SIMPLE, slate),
        "svg" => FileVisual::Glyph(PALETTE, gold),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" | "tiff" | "heic" | "avif" => {
            FileVisual::Glyph(IMAGE, cyan)
        }
        "pdf" => FileVisual::Glyph(FILE_PDF, coral),
        "docx" | "docm" | "dotx" | "doc" | "odt" | "rtf" => FileVisual::Glyph(FILE_DOC, blue),
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => FileVisual::Glyph(FILE_XLS, sage),
        "csv" | "tsv" => FileVisual::Glyph(FILE_CSV, sage),
        "pptx" | "pptm" | "ppsx" | "ppt" | "odp" | "key" => FileVisual::Glyph(FILE_PPT, rust),
        "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "tar" | "7z" | "rar" | "deb" | "rpm"
        | "jar" | "war" | "dmg" | "pkg" => FileVisual::Glyph(FILE_ZIP, slate),
        "txt" | "log" | "rst" | "out" => FileVisual::Glyph(FILE_TEXT, slate),
        "ttf" | "otf" | "woff" | "woff2" => FileVisual::Glyph(TEXT_AA, slate),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => FileVisual::Glyph(VIDEO_CAMERA, violet),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => FileVisual::Glyph(SPEAKER_HIGH, rose),
        _ => FileVisual::Glyph(FILE, p.text_faint),
    }
}

/// Paints a refined filled folder silhouette (closed or open) centered at `center`.
fn paint_material_folder(painter: &egui::Painter, center: Pos2, size: f32, color: Color32, open: bool, dark: bool) {
    let w = (size * 1.0).round();
    let h = (size * 0.76).round();
    let r = Rect::from_center_size(center + vec2(0.0, 0.5), vec2(w, h));
    let tab_w = (w * 0.44).round();
    let tab_h = (h * 0.26).max(2.5);
    let tab = Rect::from_min_size(pos2(r.left(), r.top() - tab_h * 0.55), vec2(tab_w, tab_h + 2.0));
    let back_col = if open {
        style::over(color, Color32::BLACK, if dark { 0.26 } else { 0.14 })
    } else {
        color
    };
    painter.rect_filled(tab, CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, back_col);
    painter.rect_filled(r, CornerRadius::same(2), back_col);
    if open {
        let flap = Rect::from_min_max(pos2(r.left() + 0.5, r.top() + h * 0.28), pos2(r.right() - 0.5, r.bottom()));
        let front_col = style::over(color, Color32::WHITE, if dark { 0.12 } else { 0.08 });
        painter.rect_filled(flap, CornerRadius::same(2), front_col);
        painter.hline(
            (flap.left() + 1.0)..=(flap.right() - 1.0),
            flap.top() + 0.5,
            Stroke::new(0.75, style::soft(Color32::WHITE, if dark { 0.18 } else { 0.28 })),
        );
    } else {
        painter.hline(
            (r.left() + 1.0)..=(r.right() - 1.0),
            r.top() + 1.0,
            Stroke::new(0.75, style::soft(Color32::WHITE, if dark { 0.12 } else { 0.22 })),
        );
    }
}

/// Paints a refined file or folder icon centered at `center` (`size` typically 13–14 px).
#[allow(clippy::too_many_arguments)]
pub fn paint_entry_icon(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    name: &str,
    is_dir: bool,
    open: bool,
    is_link: bool,
    dimmed: bool,
    p: &Palette,
) {
    let dark = is_dark(p);
    let fade = |c: Color32| if dimmed { style::soft(c, 0.52) } else { c };
    if is_dir {
        let col = fade(folder_color(name, dark));
        paint_material_folder(painter, center, size, col, open, dark);
        return;
    }
    match resolve_file_visual(name, is_link, p) {
        FileVisual::Glyph(glyph, col) => {
            painter.text(center, Align2::CENTER_CENTER, glyph, style::icon_font(size), fade(col));
        }
        FileVisual::Symbol(sym, col) => {
            painter.text(center, Align2::CENTER_CENTER, sym, style::mono_semibold((size * 0.78).max(9.5)), fade(col));
        }
        FileVisual::Badge(label, col) => {
            let side = (size - 0.5).max(12.5);
            let rect = Rect::from_center_size(center, vec2(side, side));
            let fill = style::soft(col, if dark { 0.16 } else { 0.13 });
            let border = style::soft(col, if dark { 0.32 } else { 0.26 });
            painter.rect(rect, CornerRadius::same(3), fade(fill), Stroke::new(0.8, fade(border)), egui::StrokeKind::Inside);
            let font_sz = if label.len() == 1 { (size * 0.66).max(8.5) } else { (size * 0.52).max(7.0) };
            painter.text(rect.center() + vec2(0.0, 0.25), Align2::CENTER_CENTER, label, style::mono_semibold(font_sz), fade(col));
        }
    }
}

/// The Phosphor icon and understated color for an entry of a file list (for text-based callers).
pub fn file_icon(name: &str, is_dir: bool, is_link: bool, p: &Palette) -> (&'static str, Color32) {
    let dark = is_dark(p);
    if is_dir {
        return (FOLDER, folder_color(name, dark));
    }
    match resolve_file_visual(name, is_link, p) {
        FileVisual::Glyph(g, c) => (g, c),
        FileVisual::Badge(_, c) => (FILE_CODE, c),
        FileVisual::Symbol(_, c) => (FILE_CODE, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refined_file_and_folder_icons_differentiate_types() {
        let dark = style::palette(true);
        let light = style::palette(false);
        // Normal folders share one calm neutral tone; build artifacts are subtly recessed.
        assert_eq!(folder_color("src", true), folder_color("docs", true));
        assert_ne!(folder_color("src", true), folder_color("target", true));
        assert_ne!(file_icon("main.rs", false, false, &dark).1, file_icon("app.ts", false, false, &dark).1);
        assert_eq!(file_icon(".gitignore", false, false, &dark).0, GIT_BRANCH);
        assert_eq!(file_icon("Cargo.lock", false, false, &dark).0, LOCK_SIMPLE);
        assert_eq!(file_icon("Cargo.toml", false, false, &dark).0, PACKAGE);
        assert_eq!(file_icon("README.md", false, false, &light).0, BOOK_OPEN);
        assert_eq!(file_icon("LICENSE", false, false, &light).0, SHIELD_CHECK);
        assert_eq!(file_icon(".ternarycode.toml", false, false, &dark).0, LIGHTNING);
    }
}
