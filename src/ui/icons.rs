//! Icons: the bundled Phosphor glyphs (`icon_codes.rs`, used inside ordinary text such as
//! `format!("{} Refresh", icons::ARROWS_CLOCKWISE)`) and VS Code Material Icon Theme–inspired
//! custom vector file & color-coded folder icons painted crisply in the file tree, editor tabs,
//! autocomplete pickers, and chat attachments.

use eframe::egui::{self, Align2, Color32, CornerRadius, Pos2, Rect, Stroke, pos2, vec2};

pub use super::icon_codes::*;
use super::style::{self, Palette};

/// Custom vector file artwork painted at 14px with crisp Material Icon Theme aesthetics.
#[derive(Clone, Copy)]
enum VectorFileIcon {
    Rust,
    Html,
    Css,
    Scss,
    React,
    Python,
    Vue,
    Svelte,
    Git,
    Cargo,
    NodePkg,
    Lock,
    Markdown,
    Shell,
    Image,
    Svg,
    Docker,
    Database,
    Toml,
    Yaml,
    Env,
    Font,
    License,
    DefaultDoc,
}

/// Optional tiny Material-style badge painted at the bottom-right corner of semantic folders.
#[derive(Clone, Copy)]
enum FolderEmblem {
    None,
    Code,
    Image,
    Font,
    Crate,
    Docs,
    Test,
    Script,
    Web,
    Design,
    Build,
    Git,
    Config,
    Cloud,
    Db,
}

/// How one file entry's icon is painted.
enum FileVisual {
    /// Custom vector artwork in Material Icon Theme style.
    Vector(VectorFileIcon, Color32),
    /// Solid Material rounded tile (`JS`, `TS`, `GO`, `KT`, `RB`, …) with crisp contrast ink.
    SolidTile(&'static str, Color32, Color32),
    /// A bundled Phosphor glyph with Material accent color.
    Glyph(&'static str, Color32),
    /// A crisp monospace symbol (`{}` for JSON).
    Symbol(&'static str, Color32),
}

fn is_dark(p: &Palette) -> bool {
    p.is_dark()
}

/// Picks a rich Material color balanced for Obsidian Dark vs Warm Paper Light backgrounds.
const fn tone(dark: bool, d: u32, l: u32) -> Color32 {
    let v = if dark { d } else { l };
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Resolves VS Code Material Icon Theme semantic folder color + optional mini emblem.
fn folder_style(name: &str, dark: bool) -> (Color32, FolderEmblem) {
    let low = name.to_ascii_lowercase();
    match low.as_str() {
        "src" | "source" | "sources" | "core" | "cmd" | "internal" => {
            (tone(dark, 0x4CAF50, 0x2E7D32), FolderEmblem::Code)
        }
        "assets" | "static" | "media" | "res" | "resources" => {
            (tone(dark, 0xFFCA28, 0xD49B00), FolderEmblem::Image)
        }
        "img" | "imgs" | "image" | "images" | "icons" | "icon" | "svg" | "graphics" | "screenshots" => {
            (tone(dark, 0x26A69A, 0x00897B), FolderEmblem::Image)
        }
        "fonts" | "font" | "typography" => {
            (tone(dark, 0xEF5350, 0xD32F2F), FolderEmblem::Font)
        }
        "crates" | "packages" | "pkg" | "libs" | "lib" | "modules" | "plugins" => {
            (tone(dark, 0xFF7043, 0xD84315), FolderEmblem::Crate)
        }
        "docs" | "doc" | "documentation" | "guides" | "wiki" => {
            (tone(dark, 0x42A5F5, 0x1976D2), FolderEmblem::Docs)
        }
        "tests" | "test" | "__tests__" | "spec" | "specs" | "e2e" | "fixtures" | "benches" => {
            (tone(dark, 0x00BFA5, 0x00897B), FolderEmblem::Test)
        }
        "scripts" | "bin" | "tools" | "hack" | "cli" => {
            (tone(dark, 0x29B6F6, 0x0288D1), FolderEmblem::Script)
        }
        "site" | "web" | "www" | "public" | "pages" | "app" | "apps" | "frontend" | "client" => {
            (tone(dark, 0x26C6DA, 0x0097A7), FolderEmblem::Web)
        }
        "design" | "ui" | "components" | "views" | "layouts" | "styles" | "css" | "themes" => {
            (tone(dark, 0xAB47BC, 0x7B1FA2), FolderEmblem::Design)
        }
        "packaging" | "deploy" | "infra" | "docker" | "k8s" | "helm" | "terraform" | "ops" | "cloud" => {
            (tone(dark, 0x2196F3, 0x1565C0), FolderEmblem::Cloud)
        }
        "relay" | "server" | "api" | "backend" | "services" | "handlers" | "routes" => {
            (tone(dark, 0xFFA726, 0xE65100), FolderEmblem::Cloud)
        }
        "dist" | "build" | "out" | "target" | ".next" | ".nuxt" | ".output" | "release" | "coverage" | ".cache" => {
            (tone(dark, 0xC98643, 0xA86924), FolderEmblem::Build)
        }
        ".github" | ".gitlab" | ".circleci" | ".husky" => {
            (tone(dark, 0x607D8B, 0x455A64), FolderEmblem::Git)
        }
        ".git" => (tone(dark, 0xF05032, 0xD84315), FolderEmblem::Git),
        ".cargo" | ".rustup" => (tone(dark, 0xE66A3E, 0xC64B21), FolderEmblem::Crate),
        ".claude" | ".anthropic" => (tone(dark, 0xD97757, 0xBF5A3A), FolderEmblem::Config),
        ".codex" | ".openai" => (tone(dark, 0x4DB6AC, 0x00897B), FolderEmblem::Config),
        ".vscode" | ".idea" | ".cursor" | ".config" | "config" | "configs" | "settings" => {
            (tone(dark, 0x5C6BC0, 0x3949AB), FolderEmblem::Config)
        }
        "node_modules" | "vendor" => (tone(dark, 0x8BC34A, 0x689F38), FolderEmblem::Crate),
        "db" | "database" | "migrations" | "prisma" | "sql" => {
            (tone(dark, 0xFFB300, 0xE68A00), FolderEmblem::Db)
        }
        "hooks" | "utils" | "helpers" | "common" | "shared" | "types" | "models" => {
            (tone(dark, 0x5C85D6, 0x3F62B5), FolderEmblem::None)
        }
        _ => (tone(dark, 0x90A4AE, 0x6E808A), FolderEmblem::None),
    }
}

/// Resolves the Material Icon Theme color for a folder name.
fn folder_color(name: &str, dark: bool) -> Color32 {
    folder_style(name, dark).0
}

/// Resolves the Material Icon Theme visual for a file name (filename rules first, then extension).
fn resolve_file_visual(name: &str, is_link: bool, p: &Palette) -> FileVisual {
    let dark = is_dark(p);
    let rust = tone(dark, 0xFF7043, 0xD84315);
    let orange = tone(dark, 0xF57C00, 0xD86000);
    let html_orange = tone(dark, 0xE44D26, 0xD13A17);
    let blue = tone(dark, 0x42A5F5, 0x1976D2);
    let ts_blue = tone(dark, 0x3178C6, 0x2563A8);
    let react_cyan = tone(dark, 0x4DD0E1, 0x0097A7);
    let go_cyan = tone(dark, 0x00ADD8, 0x0089AD);
    let js_yellow = tone(dark, 0xF7DF1E, 0xE2C400);
    let gold = tone(dark, 0xFBC02D, 0xC68B00);
    let green = tone(dark, 0x66BB6A, 0x2E7D32);
    let teal = tone(dark, 0x26A69A, 0x00897B);
    let git_red = tone(dark, 0xF05032, 0xD84315);
    let coral = tone(dark, 0xEF5350, 0xD32F2F);
    let pink = tone(dark, 0xEC407A, 0xC2185B);
    let violet = tone(dark, 0xAB47BC, 0x7B1FA2);
    let slate = tone(dark, 0x90A4AE, 0x607D8B);
    let dark_ink = Color32::from_rgb(0x18, 0x1A, 0x1E);
    let light_ink = Color32::WHITE;

    if is_link {
        return FileVisual::Glyph(LINK_SIMPLE, react_cyan);
    }
    let low = name.to_ascii_lowercase();

    // Special filenames (matched before generic extension rules).
    match low.as_str() {
        ".ternarycode.toml" => return FileVisual::Glyph(LIGHTNING, blue),
        "cargo.toml" => return FileVisual::Vector(VectorFileIcon::Cargo, orange),
        "cargo.lock" => return FileVisual::Vector(VectorFileIcon::Lock, gold),
        "package.json" => return FileVisual::Vector(VectorFileIcon::NodePkg, green),
        "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "bun.lock" | "bun.lockb"
        | "poetry.lock" | "gemfile.lock" | "composer.lock" | "flake.lock" => {
            return FileVisual::Vector(VectorFileIcon::Lock, slate);
        }
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" => {
            return FileVisual::Vector(VectorFileIcon::Git, git_red);
        }
        "license" | "license.md" | "license.txt" | "copying" | "notice" => {
            return FileVisual::Vector(VectorFileIcon::License, gold);
        }
        "dockerfile" | ".dockerignore" | "compose.yml" | "compose.yaml" => {
            return FileVisual::Vector(VectorFileIcon::Docker, tone(dark, 0x2496ED, 0x1577C4));
        }
        "makefile" | "cmakelists.txt" | "justfile" | "rakefile" | "procfile" => {
            return FileVisual::Glyph(WRENCH, orange);
        }
        ".env" => return FileVisual::Vector(VectorFileIcon::Env, gold),
        _ => {}
    }
    if low.starts_with("readme") {
        return FileVisual::Vector(VectorFileIcon::Markdown, blue);
    }
    if low.starts_with("docker-compose") || low.starts_with("dockerfile.") {
        return FileVisual::Vector(VectorFileIcon::Docker, tone(dark, 0x2496ED, 0x1577C4));
    }
    if low.starts_with(".env.") {
        return FileVisual::Vector(VectorFileIcon::Env, gold);
    }
    if low.starts_with("tsconfig") || low.starts_with("jsconfig") {
        return FileVisual::Glyph(GEAR_SIX, ts_blue);
    }

    let ext = low.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "rs" => FileVisual::Vector(VectorFileIcon::Rust, rust),
        "ts" | "mts" | "cts" => FileVisual::SolidTile("TS", ts_blue, light_ink),
        "tsx" | "jsx" => FileVisual::Vector(VectorFileIcon::React, react_cyan),
        "js" | "mjs" | "cjs" => FileVisual::SolidTile("JS", js_yellow, dark_ink),
        "py" | "pyi" => FileVisual::Vector(VectorFileIcon::Python, ts_blue),
        "go" => FileVisual::SolidTile("GO", go_cyan, light_ink),
        "swift" => FileVisual::SolidTile("SW", git_red, light_ink),
        "dart" => FileVisual::SolidTile("DT", teal, light_ink),
        "vue" => FileVisual::Vector(VectorFileIcon::Vue, tone(dark, 0x41B883, 0x2E8F64)),
        "svelte" => FileVisual::Vector(VectorFileIcon::Svelte, html_orange),
        "java" => FileVisual::SolidTile("JV", orange, light_ink),
        "kt" | "kts" => FileVisual::SolidTile("KT", violet, light_ink),
        "c" | "h" => FileVisual::SolidTile("C", tone(dark, 0x5C6BC0, 0x3949AB), light_ink),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => {
            FileVisual::SolidTile("C+", tone(dark, 0x0288D1, 0x01579B), light_ink)
        }
        "cs" => FileVisual::SolidTile("C#", violet, light_ink),
        "php" => FileVisual::SolidTile("PH", tone(dark, 0x7E57C2, 0x5E35B1), light_ink),
        "rb" => FileVisual::SolidTile("RB", coral, light_ink),
        "lua" => FileVisual::SolidTile("LU", ts_blue, light_ink),
        "zig" => FileVisual::SolidTile("ZG", gold, dark_ink),
        "json" | "jsonc" | "json5" => FileVisual::Symbol("{}", gold),
        "html" | "htm" => FileVisual::Vector(VectorFileIcon::Html, html_orange),
        "css" => FileVisual::Vector(VectorFileIcon::Css, blue),
        "scss" | "sass" | "less" => FileVisual::Vector(VectorFileIcon::Scss, pink),
        "md" | "mdx" | "markdown" => FileVisual::Vector(VectorFileIcon::Markdown, blue),
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => {
            FileVisual::Vector(VectorFileIcon::Shell, green)
        }
        "toml" => FileVisual::Vector(VectorFileIcon::Toml, slate),
        "ini" | "cfg" | "conf" | "properties" => FileVisual::Glyph(GEAR_SIX, slate),
        "env" => FileVisual::Vector(VectorFileIcon::Env, gold),
        "yml" | "yaml" => FileVisual::Vector(VectorFileIcon::Yaml, coral),
        "xml" | "plist" | "xaml" => FileVisual::Glyph(CODE, orange),
        "sql" | "sqlite" | "sqlite3" | "db" => FileVisual::Vector(VectorFileIcon::Database, gold),
        "lock" => FileVisual::Vector(VectorFileIcon::Lock, slate),
        "svg" => FileVisual::Vector(VectorFileIcon::Svg, gold),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" | "tiff" | "heic" | "avif" => {
            FileVisual::Vector(VectorFileIcon::Image, teal)
        }
        "pdf" => FileVisual::Glyph(FILE_PDF, coral),
        "docx" | "docm" | "dotx" | "doc" | "odt" | "rtf" => FileVisual::Glyph(FILE_DOC, blue),
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => FileVisual::Glyph(FILE_XLS, green),
        "csv" | "tsv" => FileVisual::Glyph(FILE_CSV, green),
        "pptx" | "pptm" | "ppsx" | "ppt" | "odp" | "key" => FileVisual::Glyph(FILE_PPT, rust),
        "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "tar" | "7z" | "rar" | "deb" | "rpm"
        | "jar" | "war" | "dmg" | "pkg" => FileVisual::Glyph(FILE_ZIP, orange),
        "txt" | "log" | "rst" | "out" => FileVisual::Glyph(FILE_TEXT, slate),
        "ttf" | "otf" | "woff" | "woff2" => FileVisual::Vector(VectorFileIcon::Font, coral),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => FileVisual::Glyph(VIDEO_CAMERA, violet),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => FileVisual::Glyph(SPEAKER_HIGH, pink),
        _ => FileVisual::Vector(VectorFileIcon::DefaultDoc, p.text_faint),
    }
}

/// Paints a VS Code Material Icon Theme–style filled folder (closed or open) with optional
/// semantic bottom-right mini badge emblem.
fn paint_material_folder(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    color: Color32,
    emblem: FolderEmblem,
    open: bool,
    dark: bool,
) {
    let w = (size * 1.02).round();
    let h = (size * 0.78).round();
    let r = Rect::from_center_size(center + vec2(0.0, 0.7), vec2(w, h));
    let tab_w = (w * 0.45).round();
    let tab_h = (h * 0.27).max(2.5);
    let tab = Rect::from_min_size(pos2(r.left(), r.top() - tab_h * 0.58), vec2(tab_w, tab_h + 2.0));
    let back_col = if open {
        style::over(color, Color32::BLACK, if dark { 0.30 } else { 0.16 })
    } else {
        color
    };
    painter.rect_filled(tab, CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, back_col);
    painter.rect_filled(r, CornerRadius::same(2), back_col);

    if open {
        // Slightly raised inner sheet accent + slanted bright Material front flap.
        let sheet = Rect::from_min_max(pos2(r.left() + 2.0, r.top() + 1.0), pos2(r.right() - 2.0, r.top() + h * 0.42));
        painter.rect_filled(sheet, CornerRadius::same(1), style::soft(Color32::WHITE, if dark { 0.22 } else { 0.55 }));
        let front_col = style::over(color, Color32::WHITE, if dark { 0.10 } else { 0.06 });
        let pts = vec![
            pos2(r.left() + 0.8, r.top() + h * 0.30),
            pos2(r.right() - 0.8, r.top() + h * 0.30),
            pos2(r.right(), r.bottom()),
            pos2(r.left(), r.bottom()),
        ];
        painter.add(egui::Shape::convex_polygon(pts, front_col, Stroke::NONE));
        painter.hline(
            (r.left() + 1.2)..=(r.right() - 1.2),
            r.top() + h * 0.30 + 0.4,
            Stroke::new(0.75, style::soft(Color32::WHITE, if dark { 0.22 } else { 0.32 })),
        );
    } else {
        let shadow_bot = style::over(color, Color32::BLACK, if dark { 0.22 } else { 0.12 });
        painter.hline(
            (r.left() + 1.0)..=(r.right() - 1.0),
            r.bottom() - 0.5,
            Stroke::new(0.9, shadow_bot),
        );
        painter.hline(
            (r.left() + 1.0)..=(r.right() - 1.0),
            r.top() + 0.8,
            Stroke::new(0.75, style::soft(Color32::WHITE, if dark { 0.16 } else { 0.26 })),
        );
    }

    // Crisp Material bottom-right micro-emblem (differentiates src/docs/tests/img/crates/.github at a glance).
    if !matches!(emblem, FolderEmblem::None) {
        let bc = pos2(r.right() - 2.2, r.bottom() - 1.6);
        let badge_bg = if dark {
            Color32::from_rgb(0x16, 0x18, 0x1D)
        } else {
            Color32::from_rgb(0xF8, 0xF9, 0xFA)
        };
        let accent = style::over(color, Color32::WHITE, if dark { 0.42 } else { 0.0 });
        let ink = if dark { accent } else { style::over(color, Color32::BLACK, 0.22) };
        painter.circle_filled(bc, 3.3, badge_bg);
        match emblem {
            FolderEmblem::Code => {
                painter.line_segment([pos2(bc.x - 1.6, bc.y), pos2(bc.x - 0.5, bc.y - 1.2)], Stroke::new(0.9, ink));
                painter.line_segment([pos2(bc.x - 1.6, bc.y), pos2(bc.x - 0.5, bc.y + 1.2)], Stroke::new(0.9, ink));
                painter.line_segment([pos2(bc.x + 1.6, bc.y), pos2(bc.x + 0.5, bc.y - 1.2)], Stroke::new(0.9, ink));
                painter.line_segment([pos2(bc.x + 1.6, bc.y), pos2(bc.x + 0.5, bc.y + 1.2)], Stroke::new(0.9, ink));
            }
            FolderEmblem::Image => {
                let pts = vec![pos2(bc.x - 1.8, bc.y + 1.2), pos2(bc.x - 0.3, bc.y - 1.2), pos2(bc.x + 1.8, bc.y + 1.2)];
                painter.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
            }
            FolderEmblem::Font => {
                painter.text(bc + vec2(0.0, 0.2), Align2::CENTER_CENTER, "A", style::semibold(5.8), ink);
            }
            FolderEmblem::Crate => {
                painter.rect_filled(Rect::from_center_size(bc, vec2(3.4, 3.4)), CornerRadius::same(1), ink);
                painter.hline((bc.x - 1.7)..=(bc.x + 1.7), bc.y, Stroke::new(0.7, badge_bg));
            }
            FolderEmblem::Docs => {
                painter.hline((bc.x - 1.5)..=(bc.x + 1.5), bc.y - 1.0, Stroke::new(0.9, ink));
                painter.hline((bc.x - 1.5)..=(bc.x + 1.5), bc.y + 0.1, Stroke::new(0.9, ink));
                painter.hline((bc.x - 1.5)..=(bc.x + 0.6), bc.y + 1.2, Stroke::new(0.9, ink));
            }
            FolderEmblem::Test => {
                painter.line_segment([pos2(bc.x - 1.5, bc.y + 0.1), pos2(bc.x - 0.3, bc.y + 1.3)], Stroke::new(1.0, ink));
                painter.line_segment([pos2(bc.x - 0.3, bc.y + 1.3), pos2(bc.x + 1.6, bc.y - 1.2)], Stroke::new(1.0, ink));
            }
            FolderEmblem::Script => {
                painter.line_segment([pos2(bc.x - 1.4, bc.y - 1.0), pos2(bc.x, bc.y)], Stroke::new(0.95, ink));
                painter.line_segment([pos2(bc.x - 1.4, bc.y + 1.0), pos2(bc.x, bc.y)], Stroke::new(0.95, ink));
                painter.hline((bc.x + 0.3)..=(bc.x + 1.6), bc.y + 1.1, Stroke::new(0.9, ink));
            }
            FolderEmblem::Web => {
                painter.circle_stroke(bc, 1.8, Stroke::new(0.85, ink));
                painter.hline((bc.x - 1.6)..=(bc.x + 1.6), bc.y, Stroke::new(0.7, ink));
            }
            FolderEmblem::Design => {
                let pts = vec![
                    pos2(bc.x, bc.y - 1.9),
                    pos2(bc.x + 1.9, bc.y),
                    pos2(bc.x, bc.y + 1.9),
                    pos2(bc.x - 1.9, bc.y),
                ];
                painter.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
            }
            FolderEmblem::Build => {
                painter.circle_stroke(bc, 1.5, Stroke::new(1.1, ink));
            }
            FolderEmblem::Git => {
                painter.circle_filled(pos2(bc.x - 1.0, bc.y - 0.8), 0.9, ink);
                painter.circle_filled(pos2(bc.x + 1.1, bc.y + 0.8), 0.9, ink);
                painter.line_segment([pos2(bc.x - 1.0, bc.y - 0.8), pos2(bc.x + 1.1, bc.y + 0.8)], Stroke::new(0.8, ink));
            }
            FolderEmblem::Config => {
                painter.circle_stroke(bc, 1.4, Stroke::new(1.0, ink));
                painter.circle_filled(bc, 0.6, ink);
            }
            FolderEmblem::Cloud => {
                painter.circle_filled(pos2(bc.x - 0.8, bc.y + 0.3), 1.2, ink);
                painter.circle_filled(pos2(bc.x + 0.8, bc.y + 0.3), 1.1, ink);
                painter.circle_filled(pos2(bc.x, bc.y - 0.5), 1.2, ink);
            }
            FolderEmblem::Db => {
                painter.rect_filled(Rect::from_center_size(pos2(bc.x, bc.y - 1.0), vec2(3.2, 1.0)), CornerRadius::same(1), ink);
                painter.rect_filled(Rect::from_center_size(pos2(bc.x, bc.y + 0.9), vec2(3.2, 1.0)), CornerRadius::same(1), ink);
            }
            FolderEmblem::None => {}
        }
    }
}

/// Paints a crisp custom Material Icon Theme vector file icon centered at `center`.
fn paint_vector_file_icon(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    kind: VectorFileIcon,
    col: Color32,
    dark: bool,
) {
    let cx = center.x;
    let cy = center.y;
    let r = size * 0.44;
    let white = Color32::WHITE;
    let bg_cut = if dark {
        Color32::from_rgb(0x16, 0x18, 0x1D)
    } else {
        Color32::from_rgb(0xF7, 0xF8, 0xFA)
    };

    match kind {
        VectorFileIcon::Rust => {
            // Iconic Rust toothed gear wheel + center hub
            let outer_r = r * 0.96;
            let ring_r = r * 0.72;
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let tip = pos2(cx + ang.cos() * outer_r, cy + ang.sin() * outer_r);
                painter.circle_filled(tip, (size * 0.095).max(1.15), col);
            }
            painter.circle_stroke(center, ring_r, Stroke::new((size * 0.17).max(2.1), col));
            painter.text(center + vec2(0.1, 0.3), Align2::CENTER_CENTER, "R", style::semibold((size * 0.48).max(6.2)), col);
        }
        VectorFileIcon::Html | VectorFileIcon::Css => {
            // Iconic HTML5 / CSS3 Material shield silhouette + crisp digit
            let hw = r * 0.88;
            let top_y = cy - r * 0.96;
            let mid_y = cy + r * 0.56;
            let bot_y = cy + r * 0.98;
            let pts = vec![
                pos2(cx - hw, top_y),
                pos2(cx + hw, top_y),
                pos2(cx + hw * 0.82, mid_y),
                pos2(cx, bot_y),
                pos2(cx - hw * 0.82, mid_y),
            ];
            painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
            let glyph = if matches!(kind, VectorFileIcon::Html) { "5" } else { "3" };
            painter.text(pos2(cx, cy - 0.1), Align2::CENTER_CENTER, glyph, style::semibold((size * 0.62).max(8.0)), white);
        }
        VectorFileIcon::Scss => {
            let rect = Rect::from_center_size(center, vec2(size * 0.90, size * 0.90));
            painter.rect_filled(rect, CornerRadius::same(3), style::soft(col, if dark { 0.22 } else { 0.16 }));
            painter.rect_stroke(rect, CornerRadius::same(3), Stroke::new(0.9, style::soft(col, 0.6)), egui::StrokeKind::Inside);
            painter.text(center + vec2(0.0, 0.3), Align2::CENTER_CENTER, "S", style::semibold((size * 0.66).max(8.5)), col);
        }
        VectorFileIcon::React => {
            // Iconic React cyan nucleus + 3 rotated orbital ellipses
            painter.circle_filled(center, (size * 0.12).max(1.5), col);
            let rx = r * 1.02;
            let ry = r * 0.40;
            let stroke = Stroke::new(1.0, col);
            for deg in [0.0_f32, 60.0, 120.0] {
                let rad = deg.to_radians();
                let (sa, ca) = rad.sin_cos();
                let segs = 16;
                let pts: Vec<Pos2> = (0..=segs)
                    .map(|k| {
                        let t = (k as f32 / segs as f32) * std::f32::consts::TAU;
                        let ex = t.cos() * rx;
                        let ey = t.sin() * ry;
                        pos2(cx + ex * ca - ey * sa, cy + ex * sa + ey * ca)
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, stroke));
            }
        }
        VectorFileIcon::Python => {
            // Iconic interlocking blue + yellow Python blocks
            let py_blue = tone(dark, 0x3776AB, 0x2B6090);
            let py_gold = tone(dark, 0xFFD43B, 0xD9A700);
            let top = Rect::from_min_max(pos2(cx - r * 0.55, cy - r * 0.92), pos2(cx + r * 0.42, cy + r * 0.15));
            let bot = Rect::from_min_max(pos2(cx - r * 0.42, cy - r * 0.15), pos2(cx + r * 0.55, cy + r * 0.92));
            painter.rect_filled(top, CornerRadius::same(3), py_blue);
            painter.rect_filled(bot, CornerRadius::same(3), py_gold);
            painter.circle_filled(pos2(cx - r * 0.22, cy - r * 0.56), 1.0, white);
            painter.circle_filled(pos2(cx + r * 0.22, cy + r * 0.56), 1.0, bg_cut);
        }
        VectorFileIcon::Vue => {
            let outer = vec![
                pos2(cx - r * 0.98, cy - r * 0.78),
                pos2(cx + r * 0.98, cy - r * 0.78),
                pos2(cx, cy + r * 0.92),
            ];
            let inner = vec![
                pos2(cx - r * 0.56, cy - r * 0.78),
                pos2(cx + r * 0.56, cy - r * 0.78),
                pos2(cx, cy + r * 0.28),
            ];
            painter.add(egui::Shape::convex_polygon(outer, col, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(inner, tone(dark, 0x35495E, 0x2C3E50), Stroke::NONE));
        }
        VectorFileIcon::Svelte => {
            let rect = Rect::from_center_size(center, vec2(size * 0.86, size * 0.94));
            painter.rect_filled(rect, CornerRadius::same(4), col);
            painter.text(center + vec2(0.0, 0.2), Align2::CENTER_CENTER, "S", style::semibold((size * 0.64).max(8.2)), white);
        }
        VectorFileIcon::Git => {
            // Authentic Git rotated orange-red diamond with branch line & nodes
            let d = r * 1.02;
            let pts = vec![
                pos2(cx, cy - d),
                pos2(cx + d, cy),
                pos2(cx, cy + d),
                pos2(cx - d, cy),
            ];
            painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
            let s = Stroke::new(1.15, white);
            painter.line_segment([pos2(cx - 1.2, cy - 2.6), pos2(cx - 1.2, cy + 2.4)], s);
            painter.line_segment([pos2(cx - 1.2, cy - 0.8), pos2(cx + 1.8, cy + 1.0)], s);
            painter.circle_filled(pos2(cx - 1.2, cy - 2.2), 1.1, white);
            painter.circle_filled(pos2(cx - 1.2, cy + 2.2), 1.1, white);
            painter.circle_filled(pos2(cx + 1.8, cy + 1.0), 1.1, white);
        }
        VectorFileIcon::Cargo | VectorFileIcon::NodePkg => {
            // Material isometric crate/cube (amber for Cargo.toml, green for package.json)
            let w = r * 0.94;
            let h = r * 0.96;
            let top = vec![
                pos2(cx, cy - h),
                pos2(cx + w, cy - h * 0.42),
                pos2(cx, cy + h * 0.10),
                pos2(cx - w, cy - h * 0.42),
            ];
            let left = vec![
                pos2(cx - w, cy - h * 0.42),
                pos2(cx, cy + h * 0.10),
                pos2(cx, cy + h),
                pos2(cx - w, cy + h * 0.46),
            ];
            let right = vec![
                pos2(cx + w, cy - h * 0.42),
                pos2(cx + w, cy + h * 0.46),
                pos2(cx, cy + h),
                pos2(cx, cy + h * 0.10),
            ];
            painter.add(egui::Shape::convex_polygon(top, style::over(col, white, 0.24), Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(left, col, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(right, style::over(col, Color32::BLACK, 0.24), Stroke::NONE));
        }
        VectorFileIcon::Lock => {
            let body = Rect::from_min_max(pos2(cx - r * 0.78, cy - r * 0.12), pos2(cx + r * 0.78, cy + r * 0.94));
            let shackle_r = r * 0.46;
            let shackle_c = pos2(cx, cy - r * 0.16);
            let pts: Vec<Pos2> = (0..=10)
                .map(|k| {
                    let a = std::f32::consts::PI + (k as f32 / 10.0) * std::f32::consts::PI;
                    pos2(shackle_c.x + a.cos() * shackle_r, shackle_c.y + a.sin() * shackle_r)
                })
                .collect();
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, col)));
            painter.rect_filled(body, CornerRadius::same(2), col);
            painter.circle_filled(pos2(cx, body.center().y), 1.3, bg_cut);
        }
        VectorFileIcon::Markdown => {
            let rect = Rect::from_center_size(center, vec2(size * 1.0, size * 0.76));
            painter.rect_stroke(rect, CornerRadius::same(2), Stroke::new(1.15, col), egui::StrokeKind::Inside);
            painter.text(pos2(cx - 1.4, cy + 0.2), Align2::CENTER_CENTER, "M", style::semibold((size * 0.50).max(6.8)), col);
            let ax = cx + 3.2;
            painter.line_segment([pos2(ax, cy - 2.3), pos2(ax, cy + 2.2)], Stroke::new(1.1, col));
            painter.line_segment([pos2(ax - 1.5, cy + 0.8), pos2(ax, cy + 2.3)], Stroke::new(1.0, col));
            painter.line_segment([pos2(ax + 1.5, cy + 0.8), pos2(ax, cy + 2.3)], Stroke::new(1.0, col));
        }
        VectorFileIcon::Shell => {
            let rect = Rect::from_center_size(center, vec2(size * 0.96, size * 0.82));
            let fill = if dark { Color32::from_rgb(0x23, 0x2A, 0x30) } else { Color32::from_rgb(0x2D, 0x37, 0x42) };
            painter.rect_filled(rect, CornerRadius::same(2), fill);
            painter.rect_stroke(rect, CornerRadius::same(2), Stroke::new(0.85, style::soft(col, 0.65)), egui::StrokeKind::Inside);
            let s = Stroke::new(1.2, col);
            painter.line_segment([pos2(cx - 3.6, cy - 2.0), pos2(cx - 1.2, cy)], s);
            painter.line_segment([pos2(cx - 3.6, cy + 2.0), pos2(cx - 1.2, cy)], s);
            painter.hline((cx + 0.2)..=(cx + 3.4), cy + 2.0, s);
        }
        VectorFileIcon::Image => {
            let rect = Rect::from_center_size(center, vec2(size * 0.94, size * 0.82));
            painter.rect_filled(rect, CornerRadius::same(2), style::soft(col, if dark { 0.24 } else { 0.16 }));
            painter.rect_stroke(rect, CornerRadius::same(2), Stroke::new(1.0, col), egui::StrokeKind::Inside);
            let m1 = vec![
                pos2(rect.left() + 1.4, rect.bottom() - 1.4),
                pos2(rect.left() + rect.width() * 0.42, rect.top() + rect.height() * 0.36),
                pos2(rect.left() + rect.width() * 0.72, rect.bottom() - 1.4),
            ];
            let m2 = vec![
                pos2(rect.left() + rect.width() * 0.48, rect.bottom() - 1.4),
                pos2(rect.left() + rect.width() * 0.72, rect.top() + rect.height() * 0.50),
                pos2(rect.right() - 1.4, rect.bottom() - 1.4),
            ];
            painter.add(egui::Shape::convex_polygon(m1, col, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(m2, style::over(col, white, 0.25), Stroke::NONE));
            painter.circle_filled(pos2(rect.right() - 3.4, rect.top() + 3.0), 1.2, tone(dark, 0xFFD54F, 0xF57F17));
        }
        VectorFileIcon::Svg => {
            let d = r * 0.86;
            let pts = vec![
                pos2(cx, cy - d),
                pos2(cx + d, cy),
                pos2(cx, cy + d),
                pos2(cx - d, cy),
            ];
            painter.add(egui::Shape::convex_polygon(pts, style::soft(col, 0.24), Stroke::new(1.1, col)));
            painter.circle_filled(pos2(cx, cy - d), 1.3, col);
            painter.circle_filled(pos2(cx + d, cy), 1.3, col);
            painter.circle_filled(pos2(cx, cy + d), 1.3, col);
            painter.circle_filled(pos2(cx - d, cy), 1.3, col);
        }
        VectorFileIcon::Docker => {
            let b = 2.6;
            for (dx, dy) in [(-3.0, -1.6), (0.0, -1.6), (-3.0, 1.4), (0.0, 1.4), (3.0, 1.4)] {
                painter.rect_filled(Rect::from_center_size(pos2(cx + dx, cy + dy), vec2(b, b)), CornerRadius::same(1), col);
            }
            painter.hline((cx - 5.2)..=(cx + 5.2), cy + 4.1, Stroke::new(1.3, col));
        }
        VectorFileIcon::Database => {
            for dy in [-3.4, 0.0, 3.4] {
                let band = Rect::from_center_size(pos2(cx, cy + dy), vec2(size * 0.78, 2.4));
                painter.rect_filled(band, CornerRadius::same(2), col);
            }
        }
        VectorFileIcon::Toml => {
            let accent = tone(dark, 0x42A5F5, 0x1976D2);
            let s = Stroke::new(1.2, col);
            // Left `[` and right `]` brackets with bold blue `T`
            painter.line_segment([pos2(cx - 4.8, cy - 4.2), pos2(cx - 4.8, cy + 4.2)], s);
            painter.hline((cx - 4.8)..=(cx - 3.2), cy - 4.2, s);
            painter.hline((cx - 4.8)..=(cx - 3.2), cy + 4.2, s);
            painter.line_segment([pos2(cx + 4.8, cy - 4.2), pos2(cx + 4.8, cy + 4.2)], s);
            painter.hline((cx + 3.2)..=(cx + 4.8), cy - 4.2, s);
            painter.hline((cx + 3.2)..=(cx + 4.8), cy + 4.2, s);
            painter.text(pos2(cx, cy + 0.3), Align2::CENTER_CENTER, "T", style::mono_semibold((size * 0.56).max(7.4)), accent);
        }
        VectorFileIcon::Yaml => {
            let s = Stroke::new(1.35, col);
            painter.hline((cx - 4.4)..=(cx - 0.6), cy - 3.2, s);
            painter.hline((cx + 0.8)..=(cx + 4.4), cy - 3.2, Stroke::new(1.35, style::soft(col, 0.55)));
            painter.hline((cx - 3.2)..=(cx + 0.4), cy, s);
            painter.hline((cx + 1.6)..=(cx + 4.4), cy, Stroke::new(1.35, style::soft(col, 0.55)));
            painter.hline((cx - 3.2)..=(cx + 1.2), cy + 3.2, s);
        }
        VectorFileIcon::Env => {
            let rect = Rect::from_center_size(center, vec2(size * 0.90, size * 0.86));
            painter.rect_filled(rect, CornerRadius::same(3), style::soft(col, if dark { 0.22 } else { 0.16 }));
            painter.rect_stroke(rect, CornerRadius::same(3), Stroke::new(0.95, col), egui::StrokeKind::Inside);
            painter.text(center + vec2(0.0, 0.2), Align2::CENTER_CENTER, KEY, style::icon_font((size * 0.64).max(8.5)), col);
        }
        VectorFileIcon::Font => {
            painter.text(center + vec2(0.0, 0.3), Align2::CENTER_CENTER, "Aa", style::semibold((size * 0.68).max(8.8)), col);
        }
        VectorFileIcon::License => {
            painter.circle_filled(pos2(cx, cy - 1.2), r * 0.68, col);
            painter.circle_filled(pos2(cx, cy - 1.2), r * 0.30, bg_cut);
            painter.line_segment([pos2(cx - 2.0, cy + 1.8), pos2(cx - 2.6, cy + 5.2)], Stroke::new(1.5, col));
            painter.line_segment([pos2(cx + 2.0, cy + 1.8), pos2(cx + 2.6, cy + 5.2)], Stroke::new(1.5, col));
        }
        VectorFileIcon::DefaultDoc => {
            let hw = r * 0.74;
            let hh = r * 0.92;
            let fold = r * 0.46;
            let doc = Rect::from_min_max(pos2(cx - hw, cy - hh), pos2(cx + hw, cy + hh));
            painter.rect_stroke(doc, CornerRadius::same(2), Stroke::new(1.1, col), egui::StrokeKind::Inside);
            painter.line_segment([pos2(doc.right() - fold, doc.top()), pos2(doc.right(), doc.top() + fold)], Stroke::new(1.0, col));
            painter.hline((doc.left() + 2.2)..=(doc.right() - 2.6), cy + 0.2, Stroke::new(0.9, style::soft(col, 0.7)));
            painter.hline((doc.left() + 2.2)..=(doc.right() - 4.0), cy + 2.8, Stroke::new(0.9, style::soft(col, 0.7)));
        }
    }
}

/// Paints a Material Icon Theme file or folder icon centered at `center` (`size` typically 13–14 px).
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
    let fade = |c: Color32| if dimmed { style::soft(c, 0.50) } else { c };
    if is_dir {
        let (col, emblem) = folder_style(name, dark);
        paint_material_folder(painter, center, size, fade(col), emblem, open, dark);
        return;
    }
    match resolve_file_visual(name, is_link, p) {
        FileVisual::Vector(kind, col) => {
            paint_vector_file_icon(painter, center, size, kind, fade(col), dark);
        }
        FileVisual::SolidTile(label, bg, fg) => {
            let side = (size * 0.94).max(12.5);
            let rect = Rect::from_center_size(center, vec2(side, side));
            painter.rect_filled(rect, CornerRadius::same(2), fade(bg));
            let font_sz = if label.len() == 1 {
                (size * 0.64).max(8.5)
            } else {
                (size * 0.52).max(7.0)
            };
            painter.text(
                rect.center() + vec2(0.4, 0.6),
                Align2::CENTER_CENTER,
                label,
                style::mono_semibold(font_sz),
                fade(fg),
            );
        }
        FileVisual::Glyph(glyph, col) => {
            painter.text(center, Align2::CENTER_CENTER, glyph, style::icon_font(size), fade(col));
        }
        FileVisual::Symbol(sym, col) => {
            painter.text(
                center,
                Align2::CENTER_CENTER,
                sym,
                style::mono_semibold((size * 0.78).max(9.5)),
                fade(col),
            );
        }
    }
}

/// The Phosphor icon and Material accent color for an entry of a file list (for text-based callers).
pub fn file_icon(name: &str, is_dir: bool, is_link: bool, p: &Palette) -> (&'static str, Color32) {
    let dark = is_dark(p);
    if is_dir {
        return (FOLDER, folder_color(name, dark));
    }
    match resolve_file_visual(name, is_link, p) {
        FileVisual::Glyph(g, c) => (g, c),
        FileVisual::SolidTile(_, c, _) => (FILE_CODE, c),
        FileVisual::Symbol(_, c) => (FILE_CODE, c),
        FileVisual::Vector(kind, c) => {
            let g = match kind {
                VectorFileIcon::Git => GIT_BRANCH,
                VectorFileIcon::Cargo | VectorFileIcon::NodePkg | VectorFileIcon::Docker => PACKAGE,
                VectorFileIcon::Lock => LOCK_SIMPLE,
                VectorFileIcon::Markdown => BOOK_OPEN,
                VectorFileIcon::License => SHIELD_CHECK,
                VectorFileIcon::Shell => TERMINAL,
                VectorFileIcon::Image => IMAGE,
                VectorFileIcon::Svg => PALETTE,
                VectorFileIcon::Database => TABLE,
                VectorFileIcon::Env => KEY,
                VectorFileIcon::Font => TEXT_AA,
                VectorFileIcon::Toml => GEAR_SIX,
                VectorFileIcon::Yaml => LIST,
                VectorFileIcon::Css | VectorFileIcon::Scss => FILE_CSS,
                VectorFileIcon::DefaultDoc => FILE,
                _ => FILE_CODE,
            };
            (g, c)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refined_file_and_folder_icons_differentiate_types() {
        let dark = style::palette(true);
        let light = style::palette(false);
        // Material Icon Theme folders differentiate semantic directories cleanly.
        assert_ne!(folder_color("src", true), folder_color("docs", true));
        assert_ne!(folder_color("src", true), folder_color("target", true));
        assert_ne!(folder_color("assets", true), folder_color("tests", true));
        assert_ne!(file_icon("main.rs", false, false, &dark).1, file_icon("app.ts", false, false, &dark).1);
        assert_eq!(file_icon(".gitignore", false, false, &dark).0, GIT_BRANCH);
        assert_eq!(file_icon("Cargo.lock", false, false, &dark).0, LOCK_SIMPLE);
        assert_eq!(file_icon("Cargo.toml", false, false, &dark).0, PACKAGE);
        assert_eq!(file_icon("README.md", false, false, &light).0, BOOK_OPEN);
        assert_eq!(file_icon("LICENSE", false, false, &light).0, SHIELD_CHECK);
        assert_eq!(file_icon(".ternarycode.toml", false, false, &dark).0, LIGHTNING);
    }
}
