//! Design tokens (colors, type, spacing) and the egui style built from them. Shared components
//! (buttons, tabs, empty states) are in `kit.rs`, the dialogs' parts in `dialogs.rs`.
//!
//! Every screen draws with these tokens: [`Palette`] for colors (light and dark), [`medium`],
//! [`semibold`] and [`icon_font`] for type. The accent is the blue of the app icon.

use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, Theme,
    ThemePreference, Ui, vec2,
};

use tc_term::fonts;
use tc_core::model::{AccentColor, BackdropMode, Settings, ThemeMode, UiTheme, parse_hex_rgb};

/// Colors of one theme.
///
/// Two layers carry the window: the **base** (`chrome`: the window itself, under the sidebar,
/// the top bar and the status bar) and the **sheets** (`canvas`: panes, drawers, panels, Grid
/// tiles, where the work is; the terminal's background). What is raised above a sheet (the
/// selected row, the tab in front, a card, a dialog, a menu) has its own colour. Lines and
/// hover fills are translucent, so they work over any layer.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// The sheets: panes, drawers, panels, tiles (the terminal's background).
    pub canvas: Color32,
    /// The base: the window under the sidebar, the top bar, the status bar and between sheets.
    pub chrome: Color32,
    /// Raised over a sheet or the base: the selected row, the tab in front, cards, fields'
    /// buttons.
    pub surface: Color32,
    /// Dialogs and the palette.
    pub overlay: Color32,
    /// Menus, tooltips, toasts.
    pub menu: Color32,
    /// Tracks: segmented controls, switches, text fields.
    pub inset: Color32,
    /// Hovered rows and quiet button fills (translucent).
    pub hover: Color32,
    /// Pressed state and subtle fills (translucent).
    pub subtle: Color32,
    /// Hairlines (translucent).
    pub border: Color32,
    /// Lines of controls (translucent).
    pub border_strong: Color32,
    /// The strongest line: a switch's track when off, tree guides (translucent).
    pub border_heavy: Color32,
    /// The 1 px light along the top edge of raised things (translucent).
    pub highlight: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    /// The quietest text: counts beside a title, line numbers, separators.
    pub text_ghost: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// Text on an accent fill.
    pub on_accent: Color32,
    /// Background of selected rows and "on" toggles (neutral).
    pub accent_soft: Color32,
    /// The accent, faint: the chosen row of a list in a dialog, a scope token.
    pub accent_tint: Color32,
    /// Accent-colored text (readable on both the canvas and `accent_soft`).
    pub accent_text: Color32,
    /// The ring around what has the keyboard.
    pub ring: Color32,
    /// Done, added.
    pub ok: Color32,
    /// Needs input.
    pub warn: Color32,
    /// Failed, removed.
    pub err: Color32,
    /// Running.
    pub info: Color32,
    /// Account rate-limited / quota exhausted.
    pub rate_limited: Color32,
    /// Account cooling down before retry.
    pub cooldown: Color32,
    /// Idle.
    pub idle: Color32,
    /// Folder icons in file lists and the sidebar.
    pub folder: Color32,
}

/// White at `a`/255 opacity (premultiplied).
const fn white(a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(a, a, a, a)
}
/// `rgb` at `a`/255 opacity.
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    const fn m(c: u8, a: u8) -> u8 {
        ((c as u16 * a as u16 + 127) / 255) as u8
    }
    Color32::from_rgba_premultiplied(m(r, a), m(g, a), m(b, a), a)
}

// Unified Ternary v4 ("Obsidian" dark & "Warm Paper" light): calibrated micro-zinc dark
// neutrals, eye-friendly warm stone/paper light surfaces (zero harsh #FFFFFF glare),
// translucent hairlines, WCAG 2.0 AA verified text/status, and TernaryCode's Cobalt Blue accent.
const LIGHT: Palette = Palette {
    // Warm muted paper (#F3F2ED) matching "TernaryCode Light" terminal background so panes blend seamlessly.
    canvas: Color32::from_rgb(0xf3, 0xf2, 0xed),
    chrome: Color32::from_rgb(0xe5, 0xe4, 0xdf),
    surface: Color32::from_rgb(0xfa, 0xf9, 0xf5),
    overlay: Color32::from_rgb(0xf8, 0xf7, 0xf2),
    menu: Color32::from_rgb(0xfa, 0xf9, 0xf5),
    inset: Color32::from_rgb(0xe9, 0xe8, 0xe2),
    hover: rgba(0x1f, 0x20, 0x24, 13),
    subtle: rgba(0x1f, 0x20, 0x24, 22),
    border: rgba(0x1f, 0x20, 0x24, 26),
    border_strong: rgba(0x1f, 0x20, 0x24, 44),
    border_heavy: rgba(0x1f, 0x20, 0x24, 64),
    highlight: white(0),
    text: Color32::from_rgb(0x1f, 0x20, 0x24),
    text_muted: Color32::from_rgb(0x50, 0x52, 0x5c),
    text_faint: Color32::from_rgb(0x71, 0x73, 0x7e),
    text_ghost: Color32::from_rgb(0x9a, 0x9c, 0xa6),
    accent: Color32::from_rgb(0x1d, 0x5c, 0xbd),
    accent_hover: Color32::from_rgb(0x18, 0x4f, 0xa6),
    on_accent: Color32::from_rgb(0xfa, 0xf9, 0xf5),
    accent_soft: rgba(0x1f, 0x20, 0x24, 18),
    accent_tint: rgba(0x1d, 0x5c, 0xbd, 30),
    accent_text: Color32::from_rgb(0x18, 0x4f, 0xa8),
    ring: rgba(0x1d, 0x5c, 0xbd, 115),
    ok: Color32::from_rgb(0x15, 0x6f, 0x43),
    warn: Color32::from_rgb(0x91, 0x53, 0x05),
    err: Color32::from_rgb(0xb8, 0x29, 0x25),
    info: Color32::from_rgb(0x1d, 0x5c, 0xbd),
    rate_limited: Color32::from_rgb(0xa3, 0x45, 0x06),
    cooldown: Color32::from_rgb(0x0d, 0x6d, 0x80),
    idle: Color32::from_rgb(0x71, 0x73, 0x7e),
    folder: Color32::from_rgb(0x60, 0x6c, 0x82),
};

const DARK: Palette = Palette {
    // The sheet is the "TernaryCode Dark" terminal's background (#151517).
    canvas: Color32::from_rgb(0x15, 0x15, 0x17),
    chrome: Color32::from_rgb(0x0d, 0x0d, 0x0f),
    surface: Color32::from_rgb(0x1d, 0x1d, 0x20),
    overlay: Color32::from_rgb(0x19, 0x19, 0x1c),
    menu: Color32::from_rgb(0x23, 0x23, 0x27),
    inset: Color32::from_rgb(0x10, 0x10, 0x12),
    hover: white(11),
    subtle: white(20),
    border: white(20),
    border_strong: white(36),
    border_heavy: white(56),
    highlight: white(0),
    text: Color32::from_rgb(0xed, 0xed, 0xf0),
    text_muted: Color32::from_rgb(0xa1, 0xa1, 0xaa),
    text_faint: Color32::from_rgb(0x75, 0x75, 0x7e),
    text_ghost: Color32::from_rgb(0x4b, 0x4b, 0x53),
    accent: Color32::from_rgb(0x2e, 0x6b, 0xe6),
    accent_hover: Color32::from_rgb(0x3a, 0x78, 0xf0),
    on_accent: Color32::WHITE,
    accent_soft: white(19),
    accent_tint: rgba(0x2e, 0x6b, 0xe6, 41),
    accent_text: Color32::from_rgb(0x85, 0xaf, 0xff),
    ring: rgba(0x85, 0xaf, 0xff, 115),
    ok: Color32::from_rgb(0x4d, 0xc4, 0x8c),
    warn: Color32::from_rgb(0xf0, 0xad, 0x42),
    err: Color32::from_rgb(0xf0, 0x65, 0x60),
    info: Color32::from_rgb(0x6a, 0xa5, 0xff),
    rate_limited: Color32::from_rgb(0xf0, 0x89, 0x4a),
    cooldown: Color32::from_rgb(0x62, 0xcc, 0xd8),
    idle: Color32::from_rgb(0x75, 0x75, 0x7e),
    folder: Color32::from_rgb(0x8f, 0x99, 0xa8),
};

impl Palette {
    /// Whether this palette is a dark theme (independent of translucent chrome alpha).
    pub fn is_dark(&self) -> bool {
        self.text.r() > 0x80
    }

    /// Barely visible fill for hovered list rows.
    pub fn faint_row(&self) -> Color32 {
        self.hover
    }

    /// The same colours, quieter: a row shown only for what is under it (a project in the
    /// search's results for one of its worktrees).
    pub fn dimmed(&self) -> Palette {
        let mut d = *self;
        for c in [&mut d.text, &mut d.text_muted, &mut d.text_faint, &mut d.ok, &mut d.warn, &mut d.err, &mut d.info, &mut d.accent_text] {
            *c = c.gamma_multiply(0.55);
        }
        d
    }

    /// The tint of a status colour behind its own text: a pill, a waiting row, a tile's foot.
    pub fn tinted(&self, c: Color32, dark: bool) -> Color32 {
        tint(c, dark)
    }
}

/// Active theme customization packed into a single lock-free `AtomicU64` so every `style::pal(ui)`
/// call resolves the user's chosen UI theme, accent, and backdrop opacity in ~1 ns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeConfig {
    pub ui_theme: UiTheme,
    pub accent: AccentColor,
    pub custom_accent: Option<[u8; 3]>,
    pub backdrop: BackdropMode,
    /// Quantized `0..=255` representation of `backdrop_opacity` (`0.55..=0.98`).
    pub opacity_u8: u8,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            ui_theme: UiTheme::Default,
            accent: AccentColor::Cobalt,
            custom_accent: None,
            backdrop: BackdropMode::Solid,
            opacity_u8: 209, // ~0.82
        }
    }
}

impl ThemeConfig {
    pub fn from_settings(s: &Settings) -> Self {
        let opacity = if s.backdrop_opacity.is_finite() {
            s.backdrop_opacity.clamp(0.55, 0.98)
        } else {
            0.82
        };
        Self {
            ui_theme: s.ui_theme,
            accent: s.accent,
            custom_accent: s.custom_accent.as_deref().and_then(parse_hex_rgb),
            backdrop: s.backdrop,
            opacity_u8: (opacity * 255.0).round() as u8,
        }
    }

    pub fn opacity(self) -> f32 {
        (f32::from(self.opacity_u8) / 255.0).clamp(0.55, 0.98)
    }

    /// Alpha for the outer chrome (`sidebar`, `top_bar`, `status_bar`, `CentralPanel` base).
    pub fn chrome_alpha(self) -> f32 {
        if self.backdrop == BackdropMode::Solid {
            1.0
        } else {
            (self.opacity() * 0.78).clamp(0.28, 0.92)
        }
    }

    /// Alpha for sheets (`canvas` / terminal / editor) drawn over `chrome`, calibrated so the
    /// combined alpha `sheet_a + chrome_a * (1 - sheet_a)` equals the user's target `opacity`.
    pub fn sheet_alpha(self) -> f32 {
        if self.backdrop == BackdropMode::Solid {
            1.0
        } else {
            let eff = self.opacity();
            let c = self.chrome_alpha();
            ((eff - c) / (1.0 - c).max(0.05)).clamp(0.20, 0.96)
        }
    }

    fn pack(self) -> u64 {
        let t = match self.ui_theme {
            UiTheme::Default => 0u64,
            UiTheme::Obsidian => 1,
            UiTheme::TokyoNight => 2,
            UiTheme::Catppuccin => 3,
            UiTheme::Nord => 4,
            UiTheme::RosePine => 5,
        };
        let a = match self.accent {
            AccentColor::Cobalt => 0u64,
            AccentColor::Emerald => 1,
            AccentColor::Violet => 2,
            AccentColor::Amber => 3,
            AccentColor::Rose => 4,
            AccentColor::Graphite => 5,
        };
        let b = match self.backdrop {
            BackdropMode::Solid => 0u64,
            BackdropMode::Glass => 1,
            BackdropMode::Image => 2,
        };
        let (has_c, rgb) = match self.custom_accent {
            Some([r, g, b]) => (1u64, ((r as u64) << 16) | ((g as u64) << 8) | (b as u64)),
            None => (0u64, 0u64),
        };
        t | (a << 4) | (b << 8) | ((self.opacity_u8 as u64) << 10) | (has_c << 18) | (rgb << 19)
    }

    fn unpack(v: u64) -> Self {
        let ui_theme = match v & 0xf {
            1 => UiTheme::Obsidian,
            2 => UiTheme::TokyoNight,
            3 => UiTheme::Catppuccin,
            4 => UiTheme::Nord,
            5 => UiTheme::RosePine,
            _ => UiTheme::Default,
        };
        let accent = match (v >> 4) & 0xf {
            1 => AccentColor::Emerald,
            2 => AccentColor::Violet,
            3 => AccentColor::Amber,
            4 => AccentColor::Rose,
            5 => AccentColor::Graphite,
            _ => AccentColor::Cobalt,
        };
        let backdrop = match (v >> 8) & 0x3 {
            1 => BackdropMode::Glass,
            2 => BackdropMode::Image,
            _ => BackdropMode::Solid,
        };
        let opacity_u8 = ((v >> 10) & 0xff) as u8;
        let custom_accent = if ((v >> 18) & 1) != 0 {
            let rgb = v >> 19;
            Some([((rgb >> 16) & 0xff) as u8, ((rgb >> 8) & 0xff) as u8, (rgb & 0xff) as u8])
        } else {
            None
        };
        Self {
            ui_theme,
            accent,
            custom_accent,
            backdrop,
            opacity_u8: if opacity_u8 == 0 { 209 } else { opacity_u8 },
        }
    }
}

static ACTIVE_THEME: AtomicU64 = AtomicU64::new(0);

/// Returns the active theme configuration.
pub fn theme_config() -> ThemeConfig {
    let raw = ACTIVE_THEME.load(Ordering::Relaxed);
    if raw == 0 {
        ThemeConfig::default()
    } else {
        ThemeConfig::unpack(raw)
    }
}

/// Updates the active theme configuration (called on startup and whenever Appearance settings change).
pub fn set_theme_config(cfg: ThemeConfig) {
    ACTIVE_THEME.store(cfg.pack(), Ordering::Relaxed);
}

/// Applies all appearance settings (theme mode, UI preset, accent, backdrop opacity) to egui.
pub fn sync_settings(ctx: &egui::Context, settings: &Settings) {
    set_theme_config(ThemeConfig::from_settings(settings));
    apply(ctx, settings.theme);
}

/// Whether the window surfaces are currently translucent (`Glass` or `Image` backdrop).
pub fn is_translucent() -> bool {
    theme_config().backdrop != BackdropMode::Solid
}

/// Effective sheet alpha for terminals/editors (`1.0` when Solid).
pub fn sheet_alpha() -> f32 {
    theme_config().sheet_alpha()
}

/// Returns `c` tinted with `alpha` (`0.0..=1.0`, premultiplied for egui).
pub fn with_alpha(c: Color32, alpha: f32) -> Color32 {
    let a = alpha.clamp(0.0, 1.0);
    if a >= 0.999 {
        return c;
    }
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    rgba(r, g, b, (a * 255.0).round() as u8)
}

/// Builds the opaque base palette for a `(UiTheme, dark)` pair (without translucency).
pub fn base_palette_for(ui_theme: UiTheme, dark: bool) -> Palette {
    let mut p = if dark { DARK } else { LIGHT };
    match (ui_theme, dark) {
        (UiTheme::Default, _) => {}
        (UiTheme::Obsidian, true) => {
            p.chrome = Color32::from_rgb(0x07, 0x07, 0x09);
            p.canvas = Color32::from_rgb(0x0e, 0x0e, 0x11);
            p.surface = Color32::from_rgb(0x17, 0x17, 0x1b);
            p.overlay = Color32::from_rgb(0x13, 0x13, 0x17);
            p.menu = Color32::from_rgb(0x1c, 0x1c, 0x21);
            p.inset = Color32::from_rgb(0x0a, 0x0a, 0x0d);
            p.text = Color32::from_rgb(0xf2, 0xf2, 0xf5);
        }
        (UiTheme::Obsidian, false) => {
            p.chrome = Color32::from_rgb(0xe2, 0xe4, 0xe8);
            p.canvas = Color32::from_rgb(0xef, 0xf1, 0xf4);
            p.surface = Color32::from_rgb(0xf8, 0xf9, 0xfb);
            p.overlay = Color32::from_rgb(0xf5, 0xf6, 0xf9);
            p.menu = Color32::from_rgb(0xf8, 0xf9, 0xfb);
            p.inset = Color32::from_rgb(0xe6, 0xe8, 0xed);
            p.text = Color32::from_rgb(0x18, 0x1a, 0x1f);
        }
        (UiTheme::TokyoNight, true) => {
            p.chrome = Color32::from_rgb(0x13, 0x14, 0x1c);
            p.canvas = Color32::from_rgb(0x1a, 0x1b, 0x26);
            p.surface = Color32::from_rgb(0x24, 0x28, 0x3b);
            p.overlay = Color32::from_rgb(0x1e, 0x20, 0x2f);
            p.menu = Color32::from_rgb(0x26, 0x2a, 0x3f);
            p.inset = Color32::from_rgb(0x15, 0x16, 0x20);
            p.text = Color32::from_rgb(0xd5, 0xdc, 0xf8);
            p.text_muted = Color32::from_rgb(0x9a, 0xa5, 0xce);
            p.text_faint = Color32::from_rgb(0x6e, 0x76, 0x99);
            p.text_ghost = Color32::from_rgb(0x4b, 0x52, 0x70);
            p.folder = Color32::from_rgb(0x7c, 0x8a, 0xb8);
        }
        (UiTheme::TokyoNight, false) => {
            p.chrome = Color32::from_rgb(0xd9, 0xdc, 0xe6);
            p.canvas = Color32::from_rgb(0xe6, 0xe7, 0xed);
            p.surface = Color32::from_rgb(0xf1, 0xf2, 0xf6);
            p.overlay = Color32::from_rgb(0xee, 0xef, 0xf4);
            p.menu = Color32::from_rgb(0xf4, 0xf5, 0xf8);
            p.inset = Color32::from_rgb(0xdd, 0xdf, 0xe9);
            p.text = Color32::from_rgb(0x22, 0x28, 0x42);
            p.text_muted = Color32::from_rgb(0x4f, 0x56, 0x72);
            p.text_faint = Color32::from_rgb(0x6e, 0x75, 0x8f);
            p.folder = Color32::from_rgb(0x5a, 0x67, 0x8c);
        }
        (UiTheme::Catppuccin, true) => {
            p.chrome = Color32::from_rgb(0x16, 0x16, 0x22);
            p.canvas = Color32::from_rgb(0x1e, 0x1e, 0x2e);
            p.surface = Color32::from_rgb(0x29, 0x2a, 0x3d);
            p.overlay = Color32::from_rgb(0x23, 0x24, 0x36);
            p.menu = Color32::from_rgb(0x2c, 0x2d, 0x42);
            p.inset = Color32::from_rgb(0x18, 0x18, 0x25);
            p.text = Color32::from_rgb(0xd8, 0xdf, 0xf8);
            p.text_muted = Color32::from_rgb(0xa6, 0xad, 0xc8);
            p.text_faint = Color32::from_rgb(0x78, 0x7f, 0x99);
            p.text_ghost = Color32::from_rgb(0x52, 0x56, 0x6e);
            p.folder = Color32::from_rgb(0x8d, 0x97, 0xb8);
        }
        (UiTheme::Catppuccin, false) => {
            p.chrome = Color32::from_rgb(0xe1, 0xe4, 0xec);
            p.canvas = Color32::from_rgb(0xef, 0xf1, 0xf5);
            p.surface = Color32::from_rgb(0xf7, 0xf8, 0xfb);
            p.overlay = Color32::from_rgb(0xf4, 0xf5, 0xf9);
            p.menu = Color32::from_rgb(0xf8, 0xf9, 0xfc);
            p.inset = Color32::from_rgb(0xe5, 0xe8, 0xf0);
            p.text = Color32::from_rgb(0x2b, 0x2e, 0x45);
            p.text_muted = Color32::from_rgb(0x57, 0x5b, 0x73);
            p.text_faint = Color32::from_rgb(0x75, 0x79, 0x90);
            p.folder = Color32::from_rgb(0x63, 0x6c, 0x87);
        }
        (UiTheme::Nord, true) => {
            p.chrome = Color32::from_rgb(0x24, 0x29, 0x33);
            p.canvas = Color32::from_rgb(0x2e, 0x34, 0x40);
            p.surface = Color32::from_rgb(0x3b, 0x42, 0x52);
            p.overlay = Color32::from_rgb(0x32, 0x39, 0x47);
            p.menu = Color32::from_rgb(0x3d, 0x45, 0x56);
            p.inset = Color32::from_rgb(0x27, 0x2d, 0x38);
            p.text = Color32::from_rgb(0xec, 0xef, 0xf4);
            p.text_muted = Color32::from_rgb(0xb8, 0xc2, 0xd4);
            p.text_faint = Color32::from_rgb(0x88, 0x94, 0xa8);
            p.text_ghost = Color32::from_rgb(0x60, 0x6b, 0x7e);
            p.folder = Color32::from_rgb(0x8c, 0xa0, 0xba);
        }
        (UiTheme::Nord, false) => {
            p.chrome = Color32::from_rgb(0xdd, 0xe2, 0xec);
            p.canvas = Color32::from_rgb(0xec, 0xef, 0xf4);
            p.surface = Color32::from_rgb(0xf6, 0xf8, 0xfb);
            p.overlay = Color32::from_rgb(0xf2, 0xf4, 0xf8);
            p.menu = Color32::from_rgb(0xf6, 0xf8, 0xfb);
            p.inset = Color32::from_rgb(0xe2, 0xe7, 0xf0);
            p.text = Color32::from_rgb(0x22, 0x27, 0x33);
            p.text_muted = Color32::from_rgb(0x4c, 0x56, 0x6a);
            p.text_faint = Color32::from_rgb(0x6d, 0x77, 0x8b);
            p.folder = Color32::from_rgb(0x5b, 0x6e, 0x87);
        }
        (UiTheme::RosePine, true) => {
            p.chrome = Color32::from_rgb(0x13, 0x11, 0x1c);
            p.canvas = Color32::from_rgb(0x19, 0x17, 0x24);
            p.surface = Color32::from_rgb(0x26, 0x23, 0x3a);
            p.overlay = Color32::from_rgb(0x1f, 0x1d, 0x2e);
            p.menu = Color32::from_rgb(0x29, 0x26, 0x3f);
            p.inset = Color32::from_rgb(0x16, 0x14, 0x20);
            p.text = Color32::from_rgb(0xe8, 0xe6, 0xf7);
            p.text_muted = Color32::from_rgb(0xa8, 0xa3, 0xc2);
            p.text_faint = Color32::from_rgb(0x7c, 0x77, 0x94);
            p.text_ghost = Color32::from_rgb(0x56, 0x52, 0x6e);
            p.folder = Color32::from_rgb(0x9a, 0x8f, 0xb0);
        }
        (UiTheme::RosePine, false) => {
            p.chrome = Color32::from_rgb(0xeb, 0xe3, 0xda);
            p.canvas = Color32::from_rgb(0xfa, 0xf4, 0xed);
            p.surface = Color32::from_rgb(0xff, 0xfa, 0xf3);
            p.overlay = Color32::from_rgb(0xfc, 0xf7, 0xf0);
            p.menu = Color32::from_rgb(0xff, 0xfa, 0xf3);
            p.inset = Color32::from_rgb(0xf0, 0xe9, 0xe0);
            p.text = Color32::from_rgb(0x36, 0x32, 0x52);
            p.text_muted = Color32::from_rgb(0x63, 0x5e, 0x7d);
            p.text_faint = Color32::from_rgb(0x83, 0x7e, 0x99);
            p.folder = Color32::from_rgb(0x7e, 0x72, 0x8f);
        }
    }
    p
}

/// Swatch colour for an [`AccentColor`] preset.
pub fn accent_swatch(accent: AccentColor, dark: bool) -> Color32 {
    match (accent, dark) {
        (AccentColor::Cobalt, true) => Color32::from_rgb(0x2e, 0x6b, 0xe6),
        (AccentColor::Cobalt, false) => Color32::from_rgb(0x1d, 0x5c, 0xbd),
        (AccentColor::Emerald, true) => Color32::from_rgb(0x1e, 0x8e, 0x62),
        (AccentColor::Emerald, false) => Color32::from_rgb(0x15, 0x75, 0x4f),
        (AccentColor::Violet, true) => Color32::from_rgb(0x74, 0x56, 0xe0),
        (AccentColor::Violet, false) => Color32::from_rgb(0x60, 0x42, 0xc7),
        (AccentColor::Amber, true) => Color32::from_rgb(0xc9, 0x7b, 0x18),
        (AccentColor::Amber, false) => Color32::from_rgb(0xa8, 0x62, 0x0b),
        (AccentColor::Rose, true) => Color32::from_rgb(0xcc, 0x49, 0x6b),
        (AccentColor::Rose, false) => Color32::from_rgb(0xb5, 0x33, 0x56),
        (AccentColor::Graphite, true) => Color32::from_rgb(0x5a, 0x5e, 0x6b),
        (AccentColor::Graphite, false) => Color32::from_rgb(0x3e, 0x42, 0x4d),
    }
}

fn shift_rgb(r: u8, g: u8, b: u8, delta: f32) -> Color32 {
    let mix = |c: u8| {
        if delta >= 0.0 {
            (c as f32 + (255.0 - c as f32) * delta).round().clamp(0.0, 255.0) as u8
        } else {
            (c as f32 * (1.0 + delta)).round().clamp(0.0, 255.0) as u8
        }
    };
    Color32::from_rgb(mix(r), mix(g), mix(b))
}

fn rel_luminance(c: Color32) -> f32 {
    let lin = |ch: u8| {
        let s = f32::from(ch) / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

fn apply_accent(p: &mut Palette, dark: bool, accent: AccentColor, custom: Option<[u8; 3]>) {
    if let Some([r, g, b]) = custom {
        let base = Color32::from_rgb(r, g, b);
        let lum = rel_luminance(base);
        p.accent = base;
        p.accent_hover = shift_rgb(r, g, b, if dark { 0.12 } else { -0.12 });
        p.on_accent = if lum > 0.36 {
            Color32::from_rgb(0x14, 0x15, 0x18)
        } else {
            Color32::WHITE
        };
        p.accent_tint = rgba(r, g, b, if dark { 42 } else { 30 });
        p.accent_text = if dark {
            if lum < 0.28 { shift_rgb(r, g, b, 0.42) } else { base }
        } else if lum > 0.24 {
            shift_rgb(r, g, b, -0.32)
        } else {
            base
        };
        p.ring = rgba(p.accent_text.r(), p.accent_text.g(), p.accent_text.b(), 115);
        return;
    }
    let (acc, hover, txt) = match (accent, dark) {
        (AccentColor::Cobalt, true) => (
            Color32::from_rgb(0x2e, 0x6b, 0xe6),
            Color32::from_rgb(0x3a, 0x78, 0xf0),
            Color32::from_rgb(0x85, 0xaf, 0xff),
        ),
        (AccentColor::Cobalt, false) => (
            Color32::from_rgb(0x1d, 0x5c, 0xbd),
            Color32::from_rgb(0x18, 0x4f, 0xa6),
            Color32::from_rgb(0x18, 0x4f, 0xa8),
        ),
        (AccentColor::Emerald, true) => (
            Color32::from_rgb(0x1e, 0x8e, 0x62),
            Color32::from_rgb(0x26, 0xa0, 0x70),
            Color32::from_rgb(0x5c, 0xd6, 0xa3),
        ),
        (AccentColor::Emerald, false) => (
            Color32::from_rgb(0x15, 0x75, 0x4f),
            Color32::from_rgb(0x11, 0x63, 0x42),
            Color32::from_rgb(0x10, 0x63, 0x42),
        ),
        (AccentColor::Violet, true) => (
            Color32::from_rgb(0x74, 0x56, 0xe0),
            Color32::from_rgb(0x83, 0x66, 0xeb),
            Color32::from_rgb(0xb4, 0x9e, 0xff),
        ),
        (AccentColor::Violet, false) => (
            Color32::from_rgb(0x60, 0x42, 0xc7),
            Color32::from_rgb(0x51, 0x35, 0xb0),
            Color32::from_rgb(0x50, 0x34, 0xb0),
        ),
        (AccentColor::Amber, true) => (
            Color32::from_rgb(0xc9, 0x7b, 0x18),
            Color32::from_rgb(0xda, 0x89, 0x22),
            Color32::from_rgb(0xf2, 0xb3, 0x55),
        ),
        (AccentColor::Amber, false) => (
            Color32::from_rgb(0xa8, 0x62, 0x0b),
            Color32::from_rgb(0x91, 0x53, 0x06),
            Color32::from_rgb(0x8c, 0x50, 0x06),
        ),
        (AccentColor::Rose, true) => (
            Color32::from_rgb(0xcc, 0x49, 0x6b),
            Color32::from_rgb(0xdb, 0x58, 0x7a),
            Color32::from_rgb(0xf5, 0x8e, 0xa8),
        ),
        (AccentColor::Rose, false) => (
            Color32::from_rgb(0xb5, 0x33, 0x56),
            Color32::from_rgb(0x9e, 0x28, 0x48),
            Color32::from_rgb(0x9c, 0x26, 0x46),
        ),
        (AccentColor::Graphite, true) => (
            Color32::from_rgb(0x5a, 0x5e, 0x6b),
            Color32::from_rgb(0x69, 0x6e, 0x7d),
            Color32::from_rgb(0xc8, 0xcc, 0xd6),
        ),
        (AccentColor::Graphite, false) => (
            Color32::from_rgb(0x3e, 0x42, 0x4d),
            Color32::from_rgb(0x2f, 0x33, 0x3d),
            Color32::from_rgb(0x2c, 0x30, 0x3a),
        ),
    };
    p.accent = acc;
    p.accent_hover = hover;
    p.on_accent = if dark { Color32::WHITE } else { Color32::from_rgb(0xfa, 0xf9, 0xf5) };
    p.accent_tint = rgba(acc.r(), acc.g(), acc.b(), if dark { 41 } else { 30 });
    p.accent_text = txt;
    p.ring = rgba(txt.r(), txt.g(), txt.b(), 115);
}

/// Opaque palette for `dark` with the active UI theme & accent (for solid surfaces, window backing,
/// and contrast calculations).
pub fn opaque_palette(dark: bool) -> Palette {
    let cfg = theme_config();
    preview_palette(cfg.ui_theme, cfg.accent, cfg.custom_accent, dark)
}

/// Opaque palette for any explicit `(ui_theme, accent, custom_accent, dark)` combination (used for
/// live Settings swatch previews).
pub fn preview_palette(ui_theme: UiTheme, accent: AccentColor, custom: Option<[u8; 3]>, dark: bool) -> Palette {
    let mut p = base_palette_for(ui_theme, dark);
    apply_accent(&mut p, dark, accent, custom);
    p
}

/// Names in the file tree: a little softer than body text, so changed files stand out.
pub fn tree_text(p: &Palette) -> Color32 {
    soft(p.text, 0.84)
}

pub fn palette(dark: bool) -> Palette {
    let cfg = theme_config();
    let mut p = preview_palette(cfg.ui_theme, cfg.accent, cfg.custom_accent, dark);
    if cfg.backdrop != BackdropMode::Solid {
        let chrome_a = cfg.chrome_alpha();
        let sheet_a = cfg.sheet_alpha();
        let eff = cfg.opacity();
        let surface_a = (eff + 0.08).clamp(0.64, 0.96);
        let inset_a = (eff * 0.86).clamp(0.50, 0.94);
        p.chrome = with_alpha(p.chrome, chrome_a);
        p.canvas = with_alpha(p.canvas, sheet_a);
        p.surface = with_alpha(p.surface, surface_a);
        p.inset = with_alpha(p.inset, inset_a);
        // Slightly crisper borders over glass/wallpaper so panes keep clear structure.
        if dark {
            p.border = white(28);
            p.border_strong = white(48);
        } else {
            p.border = rgba(0x1f, 0x20, 0x24, 34);
            p.border_strong = rgba(0x1f, 0x20, 0x24, 54);
        }
    }
    p
}

/// The palette of the theme `ui` is drawn with.
pub fn pal(ui: &Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}

/// A color at `alpha` (0–1) opacity, for soft fills behind colored text and icons. A colour
/// that is already translucent (a line, a hover fill) gets `alpha` of its own opacity.
pub fn soft(c: Color32, alpha: f32) -> Color32 {
    if c.a() < 255 {
        return c.gamma_multiply(alpha.clamp(0.0, 1.0));
    }
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (alpha.clamp(0.0, 1.0) * 255.0) as u8)
}

/// The soft fill behind status-coloured text (pills, notices, icon tiles): 12% in the dark
/// theme, 9% in the light one (the `status/*-tint` tokens).
pub fn tint(c: Color32, dark: bool) -> Color32 {
    soft(c, if dark { 0.12 } else { 0.09 })
}

/// Composites `c` at `alpha` over `base`, preserving translucency when `base` is semi-transparent.
pub fn over(base: Color32, c: Color32, alpha: f32) -> Color32 {
    let alpha = alpha.clamp(0.0, 1.0);
    let [cr, cg, cb, ca] = c.to_srgba_unmultiplied();
    let eff_a = alpha * (ca as f32 / 255.0);
    let [br, bg, bb, ba] = base.to_srgba_unmultiplied();
    if ba == 0 {
        return Color32::from_rgba_unmultiplied(cr, cg, cb, (eff_a * 255.0).round() as u8);
    }
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * eff_a).round() as u8;
    if ba == 255 {
        return Color32::from_rgb(mix(br, cr), mix(bg, cg), mix(bb, cb));
    }
    let ba_f = ba as f32 / 255.0;
    let out_a = ((ba_f + eff_a * (1.0 - ba_f)) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(mix(br, cr), mix(bg, cg), mix(bb, cb), out_a)
}

// ---------------------------------------------------------------------------------------------
// Type
// ---------------------------------------------------------------------------------------------

/// Body text size of the UI (Body / Body Strong, 13/18).
pub const BODY: f32 = 13.0;
/// Small text: details, notes (Small / Small Strong, 12/16).
pub const SMALL: f32 = 12.0;
/// Labels: a group's title (Label, medium 11/14).
pub const LABEL: f32 = 11.0;
/// Data in the UI's monospace (Mono Small 11/14: branches, times, sizes, shortcuts).
pub const DATA: f32 = 11.0;
/// Mono 12/16: paths and commands in rows.
pub const MONO: f32 = 12.0;
/// Heading: semibold 14/20.
pub const HEADING: f32 = 14.0;
/// Title: semibold 17/24 (dialogs, page heads).
pub const TITLE: f32 = 17.0;
/// Display: semibold 24/30 (settings pages, onboarding).
pub const DISPLAY: f32 = 24.0;

/// Inter Medium: labels that need a little weight (tabs, buttons, row titles).
pub fn medium(size: f32) -> FontId {
    // Made once: a family's name is an `Arc<str>`, cloned here instead of allocated per call.
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::MEDIUM.into()));
    FontId::new(size, FAMILY.clone())
}

/// Inter SemiBold: titles and headings.
pub fn semibold(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::SEMIBOLD.into()));
    FontId::new(size, FAMILY.clone())
}

/// JetBrains Mono, whatever the terminal's font: the UI's data (branches, times, sizes,
/// addresses, shortcuts). Its figures line up, where Inter's (without `tnum`) don't.
pub fn mono(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::MONO.into()));
    FontId::new(size, FAMILY.clone())
}

/// JetBrains Mono Medium: key caps.
pub fn mono_medium(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::MONO_MEDIUM.into()));
    FontId::new(size, FAMILY.clone())
}

/// JetBrains Mono SemiBold: a project's letters, counts in badges.
pub fn mono_semibold(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::MONO_SEMIBOLD.into()));
    FontId::new(size, FAMILY.clone())
}

/// The filled icons (status glyphs: Needs input, Done, Failed).
pub fn icon_fill(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::ICONS_FILL.into()));
    FontId::new(size, FAMILY.clone())
}

/// The icon font alone (icons also render inside ordinary text).
pub fn icon_font(size: f32) -> FontId {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(fonts::ICONS.into()));
    FontId::new(size, FAMILY.clone())
}

// ---------------------------------------------------------------------------------------------
// Style
// ---------------------------------------------------------------------------------------------

/// Buttons, fields, rows (radius/sm 6).
pub const RADIUS: u8 = 6;
/// Sheets (panes, panels, tiles) (radius/lg 12).
pub const RADIUS_LG: u8 = 12;
/// Rows of a list: sidebar places, palette and inbox rows, cards (7–8).
pub const RADIUS_ROW: u8 = 7;
/// Dialogs, the palette, settings (radius/xl 16).
pub const RADIUS_DIALOG: u8 = 16;
/// Cards and grouped settings (radius/md 8–10).
pub const RADIUS_CARD: u8 = 10;
/// The gap between sheets, and between the window's edge and the sheets.
pub const GAP: f32 = 6.0;
/// The window's edge beside the sheets (right and, with the sidebar hidden, left).
pub const EDGE: f32 = 8.0;

pub fn apply(ctx: &egui::Context, mode: ThemeMode) {
    ctx.set_theme(match mode {
        ThemeMode::System => ThemePreference::System,
        ThemeMode::Light => ThemePreference::Light,
        ThemeMode::Dark => ThemePreference::Dark,
    });
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            let dark = theme == Theme::Dark;
            let p = palette(dark);
            let s = &mut style.spacing;
            s.item_spacing = vec2(8.0, 6.0);
            s.button_padding = vec2(10.0, 4.0);
            s.interact_size = vec2(24.0, 26.0);
            s.window_margin = Margin::same(20);
            s.menu_margin = Margin::same(6);
            s.indent = 16.0;
            s.icon_width = 15.0;
            s.icon_width_inner = 9.0;
            s.icon_spacing = 6.0;
            s.combo_height = 320.0;
            s.tooltip_width = 360.0;
            s.menu_width = 232.0;
            s.scroll = egui::style::ScrollStyle::floating();
            s.scroll.bar_width = 8.0;
            s.scroll.floating_width = 3.0;
            s.scroll.floating_allocated_width = 0.0;
            // Selectable labels sense clicks and drags and would steal them from the rows,
            // buttons and tables they sit in; text that should be copyable opts in explicitly.
            style.interaction.selectable_labels = false;

            let v = &mut style.visuals;
            v.text_options.subpixel_binning = false;
            v.text_cursor.blink = false; // a blinking caret would repaint twice a second
            v.text_cursor.stroke = Stroke::new(1.5, p.accent_text);
            v.panel_fill = p.canvas;
            // Menus, tooltips and popups; dialogs paint their own (the overlay colour).
            v.window_fill = p.menu;
            v.extreme_bg_color = p.inset;
            v.text_edit_bg_color = Some(p.inset);
            v.faint_bg_color = p.hover;
            v.code_bg_color = p.subtle;
            v.hyperlink_color = p.accent_text;
            v.warn_fg_color = p.warn;
            v.error_fg_color = p.err;
            v.override_text_color = None;
            v.weak_text_color = Some(p.text_muted);
            v.selection.bg_fill = soft(p.accent, if dark { 0.35 } else { 0.18 });
            // The text color of selected rows and items, and egui's ring around a focused text
            // field.
            v.selection.stroke = Stroke::new(1.0, p.accent_text);
            v.window_corner_radius = CornerRadius::same(RADIUS_DIALOG);
            v.menu_corner_radius = CornerRadius::same(10);
            v.window_stroke = Stroke::new(1.0, p.border_strong);
            // Shadow/Dialog and Shadow/Menu of the design.
            v.window_shadow = Shadow {
                offset: [0, 24],
                blur: 64,
                spread: 0,
                color: Color32::from_black_alpha(if dark { 128 } else { 40 }),
            };
            v.popup_shadow = Shadow {
                offset: [0, 8],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(if dark { 89 } else { 26 }),
            };
            v.window_highlight_topmost = false;
            v.collapsing_header_frame = false;
            v.indent_has_left_vline = true;
            v.striped = false;
            v.slider_trailing_fill = true;
            v.handle_shape = egui::style::HandleShape::Circle;
            v.disabled_alpha = 0.45;

            let radius = CornerRadius::same(RADIUS);
            let w = &mut v.widgets;
            // Labels, separators, frames.
            w.noninteractive.bg_fill = p.surface;
            w.noninteractive.weak_bg_fill = p.surface;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            w.noninteractive.corner_radius = radius;
            // Buttons, inputs, checkboxes at rest: an outlined raised fill.
            w.inactive.bg_fill = p.subtle;
            w.inactive.weak_bg_fill = p.surface;
            w.inactive.bg_stroke = Stroke::new(1.0, p.border_strong);
            w.inactive.fg_stroke = Stroke::new(1.0, p.text);
            w.inactive.corner_radius = radius;
            w.inactive.expansion = 0.0;
            w.hovered.bg_fill = p.subtle;
            w.hovered.weak_bg_fill = p.hover;
            w.hovered.bg_stroke = Stroke::new(1.0, p.border_heavy);
            w.hovered.fg_stroke = Stroke::new(1.0, p.text);
            w.hovered.corner_radius = radius;
            w.hovered.expansion = 0.0;
            w.active.bg_fill = p.subtle;
            w.active.weak_bg_fill = p.subtle;
            w.active.bg_stroke = Stroke::new(1.0, p.accent);
            w.active.fg_stroke = Stroke::new(1.0, p.text);
            w.active.corner_radius = radius;
            w.active.expansion = 0.0;
            w.open.bg_fill = p.subtle;
            w.open.weak_bg_fill = p.hover;
            w.open.bg_stroke = Stroke::new(1.0, p.border_strong);
            w.open.fg_stroke = Stroke::new(1.0, p.text);
            w.open.corner_radius = radius;

            for (ts, font) in style.text_styles.iter_mut() {
                *font = match ts {
                    egui::TextStyle::Heading => semibold(TITLE),
                    egui::TextStyle::Small => FontId::proportional(SMALL),
                    egui::TextStyle::Monospace => FontId::monospace(MONO),
                    _ => FontId::proportional(BODY),
                };
            }
        });
    }
}

/// Height of a form control (text field, button, menu).
pub const CONTROL_H: f32 = 28.0;

/// How wide `text` is in the body font.
pub fn text_width(ui: &Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(text.to_string(), font, Color32::WHITE)
        .size()
        .x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_paper_light_theme_avoids_pure_white_glare_and_matches_terminal() {
        let light = preview_palette(UiTheme::Default, AccentColor::Cobalt, None, false);
        assert_ne!(light.canvas, Color32::WHITE, "canvas must use soft warm paper, not glaring #FFFFFF");
        assert_ne!(light.surface, Color32::WHITE, "surface must use soft off-white, not glaring #FFFFFF");
        assert_ne!(light.chrome, Color32::WHITE);
        let term = tc_term::scheme::find(tc_term::scheme::DEFAULT_LIGHT, false);
        assert_eq!(light.canvas, term.background, "light canvas and default light terminal background must match");
        // Verify primary charcoal ink has high contrast over warm paper canvas (>10:1).
        let lum = |c: Color32| {
            let lin = |ch: u8| {
                let s = ch as f64 / 255.0;
                if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        };
        let ratio = (lum(light.canvas) + 0.05) / (lum(light.text) + 0.05);
        assert!(ratio >= 10.0, "expected >= 10:1 contrast on warm paper light canvas, got {ratio:.2}");
    }

    #[test]
    fn all_ui_theme_presets_keep_high_contrast_and_calibrated_glass_alpha() {
        let lum = |c: Color32| {
            let lin = |ch: u8| {
                let s = ch as f64 / 255.0;
                if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        };
        for theme in UiTheme::ALL {
            for dark in [true, false] {
                let p = preview_palette(theme, AccentColor::Cobalt, None, dark);
                assert_eq!(p.is_dark(), dark, "is_dark mismatch for {theme:?} dark={dark}");
                let (hi, lo) = if dark { (lum(p.text), lum(p.canvas)) } else { (lum(p.canvas), lum(p.text)) };
                let ratio = (hi + 0.05) / (lo + 0.05);
                assert!(ratio >= 7.5, "contrast too low ({ratio:.2}) for {theme:?} dark={dark}");
            }
        }
        // Check ThemeConfig pack/unpack roundtrip and effective combined sheet+chrome alpha.
        let cfg = ThemeConfig {
            ui_theme: UiTheme::TokyoNight,
            accent: AccentColor::Rose,
            custom_accent: Some([0x89, 0xb4, 0xfa]),
            backdrop: BackdropMode::Glass,
            opacity_u8: 191, // ~0.75
        };
        assert_eq!(ThemeConfig::unpack(cfg.pack()), cfg);
        let eff = cfg.sheet_alpha() + cfg.chrome_alpha() * (1.0 - cfg.sheet_alpha());
        assert!((eff - cfg.opacity()).abs() < 0.02, "expected combined alpha ~{}, got {eff}", cfg.opacity());
    }

    #[test]
    fn over_preserves_translucent_surface_hue_instead_of_turning_white() {
        let dark_glass_surface = rgba(28, 28, 34, 192);
        let tinted = over(dark_glass_surface, Color32::WHITE, 0.015);
        let [r, g, b, a] = tinted.to_srgba_unmultiplied();
        assert!(r < 40 && g < 40 && b < 45, "translucent dark surface must stay dark, got ({r}, {g}, {b}, {a})");
        assert!((192..210).contains(&a), "expected slightly lifted translucency, got alpha={a}");

        let light_glass_surface = rgba(246, 245, 241, 200);
        let darkened = over(light_glass_surface, Color32::BLACK, 0.04);
        let [lr, lg, lb, la] = darkened.to_srgba_unmultiplied();
        assert!(lr > 220 && lg > 220 && lb > 215 && lr < 246, "got ({lr}, {lg}, {lb}, {la})");
        assert!(la >= 200);

        let transparent_tinted = over(Color32::TRANSPARENT, Color32::WHITE, 0.25);
        assert_eq!(transparent_tinted.to_srgba_unmultiplied(), [255, 255, 255, 64]);
    }
}
