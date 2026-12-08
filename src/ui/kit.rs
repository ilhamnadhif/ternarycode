//! Shared components drawn with the design tokens of `style.rs`: buttons, icon buttons, button
//! groups, tab strips, keyboard hints, empty states and cards. Screens use these instead of
//! styling egui widgets one by one, so every view looks and behaves the same.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, vec2,
};

use super::style::{self, RADIUS};

/// The keyboard shortcut of an action, as the menu (macOS) or the shortcut table (elsewhere)
/// has it. One table, so tooltips and hints never disagree with what the keys do.
pub fn keys(action: &crate::actions::Action) -> Option<&'static str> {
    let (mac, other) = key_labels(action)?;
    Some(if cfg!(target_os = "macos") { mac } else { other }).filter(|k| !k.is_empty())
}

/// An action's shortcut on macOS and on Windows and Linux ("" where it has none there). The
/// macOS menu takes its key equivalents from here (`menu.rs`); `App::handle_shortcuts` binds
/// the others, and a test checks they agree.
pub fn key_labels(action: &crate::actions::Action) -> Option<(&'static str, &'static str)> {
    use crate::actions::Action as A;
    use crate::lsp::{Goto, IdeCmd};
    const MAC_DIGITS: [&str; 9] = ["⌘1", "⌘2", "⌘3", "⌘4", "⌘5", "⌘6", "⌘7", "⌘8", "⌘9"];
    const DIGITS: [&str; 9] = [
        "Ctrl+Shift+1", "Ctrl+Shift+2", "Ctrl+Shift+3", "Ctrl+Shift+4", "Ctrl+Shift+5",
        "Ctrl+Shift+6", "Ctrl+Shift+7", "Ctrl+Shift+8", "Ctrl+Shift+9",
    ];
    Some(match action {
        A::ToggleSidebar => ("⌘B", "Ctrl+Shift+B"),
        A::ToggleCompactSidebar => ("⌥⌘B", "Ctrl+Alt+B"),
        A::ToggleEditor => ("⌘E", "Ctrl+Shift+Y"),
        A::ToggleZenMode => ("⌥⌘Z", "Ctrl+Alt+Z"),
        A::ToggleDrawer => ("⇧⌘L", "Ctrl+Shift+L"),
        A::TogglePanelExpanded => ("⇧⌘E", "Ctrl+Alt+E"),
        A::MoveProject(_, true) | A::MoveActiveProject(true) => ("⌥⌘↑", "Ctrl+Alt+Up"),
        A::MoveProject(_, false) | A::MoveActiveProject(false) => ("⌥⌘↓", "Ctrl+Alt+Down"),
        A::QuickOpen => ("⌘O", "Ctrl+Shift+O"),
        A::AddProject => ("⇧⌘O", "Ctrl+Shift+N"),
        A::PickPreset => ("⇧⌘A", "Ctrl+Shift+A"),
        A::SplitRight => ("⌘D", "Ctrl+Shift+D"),
        A::SplitDown => ("⇧⌘D", "Ctrl+Shift+E"),
        A::NewTab => ("⌘T", "Ctrl+Shift+T"),
        A::ShowBrowser => ("⇧⌘B", "Ctrl+Shift+Alt+B"),
        A::NewBrowserTab => ("⌥⇧⌘B", ""),
        A::ReopenClosedPage => ("⇧⌘T", "Ctrl+Shift+Alt+T"),
        A::BrowserAddress => ("⌘L", ""),
        A::BrowserReload => ("⌘R", ""),
        A::ClosePane => ("⌘W", "Ctrl+Shift+W"),
        A::Review => ("⇧⌘R", "Ctrl+Shift+R"),
        A::Commit => ("⇧⌘C", "Ctrl+Shift+Alt+C"),
        A::Palette => ("⌘K", "Ctrl+Shift+K"),
        A::SwitchProject => ("⌘P", "Ctrl+Shift+P"),
        A::NextAttention => ("⌘J", "Ctrl+Shift+J"),
        A::BackAttention => ("⇧⌘J", "Ctrl+Alt+J"),
        A::ToggleAttention => ("⌥⌘J", "Ctrl+Shift+Alt+J"),
        A::ToggleAutomations => ("⌥⌘A", "Ctrl+Shift+Alt+A"),
        A::ToggleGrid => ("⌘0", "Ctrl+Shift+0"),
        A::OpenGridTile => ("⌘↵", "Ctrl+Shift+Enter"),
        A::SaveFile => ("⌘S", "Ctrl+Shift+S"),
        A::Find => ("⌘F", "Ctrl+Shift+F"),
        A::FindAll => ("⇧⌘F", "Ctrl+Shift+G"),
        A::Settings => ("⌘,", "Ctrl+Shift+,"),
        A::Quit => ("⌘Q", "Ctrl+Shift+Q"),
        A::Copy => ("⌘C", "Ctrl+Shift+C"),
        A::Paste => ("⌘V", "Ctrl+Shift+V"),
        A::SelectAll => ("⌘A", ""),
        A::ClearScrollback => ("⌥⌘K", "Ctrl+Shift+Alt+K"),
        A::NextTab => ("⇧⌘]", "Ctrl+Shift+PageDown"),
        A::PrevTab => ("⇧⌘[", "Ctrl+Shift+PageUp"),
        A::NextPane => ("⌘]", "Ctrl+Shift+]"),
        A::PrevPane => ("⌘[", "Ctrl+Shift+["),
        A::FontBigger => ("⌘=", "Ctrl+Shift+="),
        A::FontSmaller => ("⌘-", "Ctrl+Shift+-"),
        // ⌘0 is the Grid.
        A::FontReset => ("", "Ctrl+Shift+Backspace"),
        A::SelectProjectIndex(i) if *i < 9 => (MAC_DIGITS[*i], DIGITS[*i]),
        // The editor's own, while its text has the keyboard (`App::ide_keys`).
        A::Ide(cmd) => match cmd {
            IdeCmd::Goto(Goto::Definition) => ("F12", "F12"),
            IdeCmd::Goto(Goto::Implementation) => ("⌘F12", "Ctrl+F12"),
            IdeCmd::References => ("⇧F12", "Shift+F12"),
            IdeCmd::Rename => ("F2", "F2"),
            IdeCmd::CodeActions => ("⌘.", "Ctrl+."),
            IdeCmd::Format => ("⇧⌥F", "Shift+Alt+F"),
            IdeCmd::Symbols => ("⌥⌘O", "Ctrl+Alt+O"),
            IdeCmd::WorkspaceSymbols => ("⌥⌘T", "Ctrl+Alt+T"),
            IdeCmd::Problems => ("⇧⌘M", "Ctrl+Shift+M"),
            IdeCmd::Back => ("⌃-", "Ctrl+-"),
            IdeCmd::Forward => ("⌃⇧-", "Ctrl+Shift+-"),
            _ => return None,
        },
        _ => return None,
    })
}

/// A tooltip followed by the action's shortcut.
pub fn tip(text: &str, action: crate::actions::Action) -> String {
    match keys(&action) {
        Some(k) => format!("{text}   {k}"),
        None => text.to_string(),
    }
}

/// Selects characters `from..to` of the text field `id` (the caret when they are equal).
pub fn select_text(ctx: &egui::Context, id: egui::Id, from: usize, to: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(from), CCursor::new(to))));
    state.store(ctx, id);
}

// ---------------------------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Filled accent: the one main action of a view.
    Primary,
    /// Outlined surface: ordinary actions.
    Secondary,
    /// No frame until hovered: toolbars and quiet actions.
    Ghost,
    /// Outlined, red text: destructive actions.
    Danger,
    /// Filled red: the button that confirms a destructive action in a dialog.
    DangerFilled,
}

/// A button with an optional leading icon. `small` makes it 24 px high instead of 28 (the
/// height of form controls, so it lines up with egui's own buttons in a dialog).
pub fn button_ex(ui: &mut Ui, kind: Kind, icon: Option<&str>, text: &str, small: bool) -> Response {
    button_full(ui, kind, icon, text, small, false)
}

/// [`button_ex`] that can be shown "on" (an accent-tinted toggle, e.g. Root or SFTP).
pub fn button_full(
    ui: &mut Ui,
    kind: Kind,
    icon: Option<&str>,
    text: &str,
    small: bool,
    on: bool,
) -> Response {
    button_impl(ui, kind, icon, text, None, if small { Size::Small } else { Size::Normal }, on)
}

/// A button followed by its key hint, quieter (`Run Agent ⇧⌘A`, `Open in Editor ↵`).
pub fn button_keys(ui: &mut Ui, kind: Kind, icon: Option<&str>, text: &str, keys: Option<&str>, small: bool) -> Response {
    button_impl(ui, kind, icon, text, keys.filter(|k| !k.is_empty()), if small { Size::Small } else { Size::Normal }, false)
}

/// A large button (34 high): the one action of an empty screen.
pub fn button_large(ui: &mut Ui, kind: Kind, icon: Option<&str>, text: &str, keys: Option<&str>) -> Response {
    button_impl(ui, kind, icon, text, keys.filter(|k| !k.is_empty()), Size::Large, false)
}

/// A button's three sizes: 24, 28 and 34 high.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Small,
    Normal,
    Large,
}

impl Size {
    fn height(self) -> f32 {
        match self {
            Size::Small => 24.0,
            Size::Normal => style::CONTROL_H,
            Size::Large => 34.0,
        }
    }
    fn pad(self) -> f32 {
        match self {
            Size::Small => 8.0,
            Size::Normal => 12.0,
            Size::Large => 16.0,
        }
    }
    fn font(self) -> f32 {
        match self {
            Size::Small => 12.0,
            Size::Normal => 13.0,
            Size::Large => 13.5,
        }
    }
    fn icon(self) -> f32 {
        match self {
            Size::Small => 13.0,
            Size::Normal => 14.0,
            Size::Large => 15.0,
        }
    }
    fn gap(self) -> f32 {
        6.0
    }
    fn radius(self) -> u8 {
        match self {
            Size::Small | Size::Normal => 6,
            Size::Large => 8,
        }
    }
}

/// A small button's height.
pub const BUTTON_S: f32 = 24.0;

/// A rounded rectangle outlined in 4 px dashes (empty places that take a drop).
pub fn dashed_rect(painter: &egui::Painter, rect: Rect, radius: f32, color: Color32) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let rect = rect.shrink(0.5);
    let mut pts: Vec<egui::Pos2> = Vec::new();
    let corners = [
        (egui::pos2(rect.right() - r, rect.top() + r), -90.0_f32),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (egui::pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (egui::pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    pts.push(egui::pos2(rect.left() + r, rect.top()));
    for (c, start) in corners {
        for k in 0..=8 {
            let a = (start + 90.0 * k as f32 / 8.0).to_radians();
            pts.push(egui::pos2(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    }
    pts.push(egui::pos2(rect.left() + r, rect.top()));
    painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.0, color), 4.0, 4.0));
}

/// Width a button takes (for placing it before drawing).
pub fn button_width(ui: &Ui, icon: Option<&str>, text: &str, keys: Option<&str>, small: bool) -> f32 {
    let size = if small { Size::Small } else { Size::Normal };
    let w = |t: &str, f: FontId| ui.painter().layout_no_wrap(t.to_string(), f, Color32::PLACEHOLDER).size().x;
    let text_w = if text.is_empty() { 0.0 } else { w(text, style::medium(size.font())) };
    let icon_w = icon.map_or(0.0, |i| w(i, style::icon_font(size.icon())));
    let keys_w = keys.filter(|k| !k.is_empty()).map_or(0.0, |k| w(k, style::mono(11.0)) + size.gap());
    let gap = if text_w > 0.0 && icon_w > 0.0 { size.gap() } else { 0.0 };
    if text.is_empty() && keys_w == 0.0 {
        return size.height();
    }
    (text_w + icon_w + gap + keys_w + size.pad() * 2.0).max(size.height())
}

/// The 1 px light along the top edge of something raised (a button, a selected segment, a
/// dialog): what makes it read as lifted in the dark theme.
pub fn paint_highlight(painter: &egui::Painter, rect: Rect, radius: u8, p: &style::Palette) {
    let r = radius as f32;
    painter.hline((rect.left() + r * 0.7)..=(rect.right() - r * 0.7), rect.top() + 0.5, Stroke::new(1.0, p.highlight));
}

fn button_impl(
    ui: &mut Ui,
    kind: Kind,
    icon: Option<&str>,
    text: &str,
    keys: Option<&str>,
    size: Size,
    on: bool,
) -> Response {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let height = size.height();
    let pad = size.pad();
    let enabled = ui.is_enabled();
    let text_color = match kind {
        Kind::Primary => p.on_accent,
        Kind::Danger | Kind::DangerFilled => p.err,
        _ if on => p.accent_text,
        Kind::Secondary => p.text,
        Kind::Ghost => p.text_muted,
    };
    let galley = (!text.is_empty()).then(|| {
        ui.painter()
            .layout_no_wrap(text.to_string(), style::medium(size.font()), Color32::PLACEHOLDER)
    });
    let icon_galley = icon.map(|i| {
        ui.painter().layout_no_wrap(
            i.to_string(),
            style::icon_font(size.icon()),
            Color32::PLACEHOLDER,
        )
    });
    let keys_galley = keys.map(|k| ui.painter().layout_no_wrap(k.to_string(), style::mono(11.0), Color32::PLACEHOLDER));
    let keys_color = match kind {
        Kind::Primary => p.on_accent.gamma_multiply(0.65),
        Kind::Danger | Kind::DangerFilled => style::soft(p.err, 0.7),
        _ => p.text_faint,
    };
    let gap = if galley.is_some() && icon_galley.is_some() { size.gap() } else { 0.0 };
    let keys_w = keys_galley.as_ref().map_or(0.0, |g| g.size().x + size.gap());
    let content_w = galley.as_ref().map_or(0.0, |g| g.size().x)
        + icon_galley.as_ref().map_or(0.0, |g| g.size().x)
        + gap
        + keys_w;
    let width = if galley.is_none() && keys_galley.is_none() {
        height
    } else {
        content_w + pad * 2.0
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(width.max(height), height), Sense::click());
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, on, text));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let pressed = enabled && resp.is_pointer_button_down_on();
        let tint = style::tint(p.err, dark);
        // Slate buttons are flat: a fill, a hairline on Secondary, no highlight or drop shadow.
        let (fill, stroke) = match kind {
            Kind::Primary => (
                if !enabled {
                    p.accent.gamma_multiply(0.45)
                } else if pressed || hovered {
                    p.accent_hover
                } else {
                    p.accent
                },
                Stroke::NONE,
            ),
            Kind::Danger | Kind::DangerFilled => (
                if pressed {
                    style::soft(p.err, if dark { 0.26 } else { 0.18 })
                } else if hovered {
                    style::soft(p.err, if dark { 0.19 } else { 0.14 })
                } else {
                    tint
                },
                Stroke::NONE,
            ),
            Kind::Secondary => (
                if on {
                    p.accent_tint
                } else if pressed {
                    style::over(p.surface, if dark { Color32::WHITE } else { Color32::BLACK }, 0.07)
                } else if hovered {
                    style::over(p.surface, if dark { Color32::WHITE } else { Color32::BLACK }, 0.04)
                } else {
                    p.surface
                },
                Stroke::new(1.0, if on { style::soft(p.accent, 0.45) } else { p.border_strong }),
            ),
            Kind::Ghost => (
                if on {
                    p.accent_tint
                } else if pressed {
                    p.subtle
                } else if hovered {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::NONE,
            ),
        };
        let painter = ui.painter();
        let radius = CornerRadius::same(size.radius());
        painter.rect(rect, radius, fill, stroke, StrokeKind::Inside);
        if resp.has_focus() {
            painter.rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(size.radius() + 2),
                Stroke::new(2.0, p.ring),
                StrokeKind::Outside,
            );
        }
        let mut x = rect.center().x - content_w / 2.0;
        let fade = |c: Color32| {
            if enabled { c } else { c.gamma_multiply(0.45) }
        };
        let hover_text = if kind == Kind::Ghost && hovered && !on { p.text } else { text_color };
        let icon_color = match kind {
            Kind::Primary | Kind::DangerFilled | Kind::Danger => text_color,
            _ if galley.is_none() || on => hover_text,
            _ => p.text_muted,
        };
        if let Some(g) = icon_galley {
            let pos = egui::pos2(x, rect.center().y - g.size().y / 2.0);
            x += g.size().x + gap;
            painter.galley(pos, g, fade(icon_color));
        }
        if let Some(g) = galley {
            let pos = egui::pos2(x, rect.center().y - g.size().y / 2.0);
            x += g.size().x;
            painter.galley(pos, g, fade(hover_text));
        }
        if let Some(g) = keys_galley {
            x += size.gap();
            let pos = egui::pos2(x, rect.center().y - g.size().y / 2.0);
            painter.galley(pos, g, fade(keys_color));
        }
    }
    resp
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    button_ex(ui, Kind::Primary, None, text, false)
}

pub fn primary_icon(ui: &mut Ui, icon: &str, text: &str) -> Response {
    button_ex(ui, Kind::Primary, Some(icon), text, false)
}

pub fn secondary(ui: &mut Ui, icon: Option<&str>, text: &str) -> Response {
    button_ex(ui, Kind::Secondary, icon, text, false)
}

pub fn ghost(ui: &mut Ui, icon: Option<&str>, text: &str) -> Response {
    button_ex(ui, Kind::Ghost, icon, text, true)
}

/// A square, frameless icon button with a tooltip (also its accessible name).
pub fn icon_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    icon_button_ex(ui, icon, tooltip, false, 28.0)
}

/// Paints a geometrically centred crisp close `×` at `center` (avoids font baseline / bearing
/// drift inside small square tab-close hover boxes).
pub fn paint_close_x(painter: &egui::Painter, center: egui::Pos2, half: f32, color: Color32) {
    let stroke = Stroke::new(1.25, color);
    painter.line_segment([egui::pos2(center.x - half, center.y - half), egui::pos2(center.x + half, center.y + half)], stroke);
    painter.line_segment([egui::pos2(center.x + half, center.y - half), egui::pos2(center.x - half, center.y + half)], stroke);
}

/// An icon button showing an on/off state (sidebar toggle, split, ...).
pub fn icon_toggle(ui: &mut Ui, icon: &str, tooltip: &str, on: bool) -> Response {
    icon_button_ex(ui, icon, tooltip, on, 28.0)
}

pub fn icon_button_ex(ui: &mut Ui, icon: &str, tooltip: &str, on: bool, side: f32) -> Response {
    let p = style::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let resp = if tooltip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tooltip)
    };
    let enabled = ui.is_enabled();
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, on, tooltip));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let painter = ui.painter();
        let r = if side >= 21.0 { RADIUS } else { 5 };
        let radius = CornerRadius::same(r);
        if on {
            // Selected: a toggle that is on (a panel open) is the accent's tint.
            painter.rect_filled(rect, radius, p.accent_tint);
        } else if enabled && resp.is_pointer_button_down_on() {
            painter.rect_filled(rect, radius, p.subtle);
        } else if hovered {
            painter.rect_filled(rect, radius, p.hover);
        }
        if resp.has_focus() {
            painter.rect_stroke(rect, radius, Stroke::new(1.5, p.ring), StrokeKind::Inside);
        }
        let color = if on {
            p.accent_text
        } else if hovered {
            p.text
        } else if side < 20.0 {
            p.text_faint
        } else {
            p.text_muted
        };
        let color = if enabled {
            color
        } else {
            color.gamma_multiply(0.45)
        };
        // 28 → 16, 24 → 14, 22 → 13, 18 → 11.
        let size = if side >= 26.0 { 16.0 } else if side >= 23.0 { 14.0 } else if side >= 21.0 { 13.0 } else { 11.0 };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon,
            style::icon_font(size),
            color,
        );
    }
    resp
}

/// Height of a segmented control.
pub const SEGMENTED_H: f32 = 28.0;
/// Room each side of a segment's content, and between segments.
const SEGMENT_PAD: f32 = 10.0;
const SEGMENT_GAP: f32 = 2.0;

/// One option of a segmented control: an optional icon, its word, an optional count after it
/// (in its own colour) and a tooltip.
#[derive(Clone)]
pub struct Seg<'a> {
    pub icon: Option<&'a str>,
    /// An agent's logo before the word (in place of an icon).
    pub agent: Option<tc_core::agent::AgentKind>,
    pub text: &'a str,
    pub count: Option<(String, Color32)>,
    pub tip: &'a str,
    pub enabled: bool,
}

impl<'a> Seg<'a> {
    pub fn new(text: &'a str, tip: &'a str) -> Self {
        Self { icon: None, agent: None, text, count: None, tip, enabled: true }
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn agent(mut self, agent: tc_core::agent::AgentKind) -> Self {
        if super::agent_logo::has(agent) {
            self.agent = Some(agent);
        }
        self
    }
    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn count(mut self, n: impl ToString, color: Color32) -> Self {
        self.count = Some((n.to_string(), color));
        self
    }
}

fn segment_font() -> egui::FontId {
    style::medium(12.0)
}

/// Width of a segment's content (icon, word, count).
fn segment_content(ui: &Ui, s: &Seg) -> f32 {
    let w = |t: &str, f: FontId| ui.painter().layout_no_wrap(t.to_string(), f, Color32::PLACEHOLDER).size().x;
    let mut x = w(s.text, segment_font());
    if s.agent.is_some() {
        x += 12.0 + 6.0;
    } else if let Some(i) = s.icon {
        x += w(i, style::icon_font(13.0)) + 5.0;
    }
    if let Some((n, _)) = &s.count {
        x += w(n, style::mono(10.5)) + 6.0;
    }
    x
}

/// A segmented control, `on` selected, each segment as wide as its content. Returns the option
/// clicked when it is not the selected one.
pub fn segmented(ui: &mut Ui, options: &[Seg], on: usize) -> Option<usize> {
    let widths: Vec<f32> = options.iter().map(|s| segment_content(ui, s) + 2.0 * SEGMENT_PAD).collect();
    let total = widths.iter().sum::<f32>() + SEGMENT_GAP * (options.len().saturating_sub(1)) as f32 + 4.0;
    let (rect, base) = ui.allocate_exact_size(vec2(total, SEGMENTED_H), Sense::hover());
    let mut x = rect.left() + 2.0;
    let segments: Vec<Rect> = widths
        .iter()
        .map(|w| {
            let r = Rect::from_min_size(egui::pos2(x, rect.top() + 2.0), vec2(*w, rect.height() - 4.0));
            x += w + SEGMENT_GAP;
            r
        })
        .collect();
    paint_segmented(ui, rect, base.id, &segments, options, on)
}

/// The same control filling `rect`, its segments of equal width (`segment_rects`). `id` tells
/// it apart from other controls.
pub fn segmented_in(ui: &mut Ui, rect: Rect, id: egui::Id, options: &[Seg], on: usize) -> Option<usize> {
    let segments = segment_rects(rect, options.len());
    paint_segmented(ui, rect, id, &segments, options, on)
}

/// How wide `segmented_in` needs to be for every segment's content to fit in segments of
/// equal width.
pub fn segmented_width(ui: &Ui, options: &[Seg]) -> f32 {
    let widest = options.iter().map(|s| segment_content(ui, s)).fold(0.0, f32::max);
    let n = options.len() as f32;
    n * (widest + 2.0 * SEGMENT_PAD) + (n - 1.0).max(0.0) * SEGMENT_GAP + 4.0
}

/// The segments of a `segmented_in` control over `rect`.
pub fn segment_rects(rect: Rect, n: usize) -> Vec<Rect> {
    let inner = rect.shrink(2.0);
    let n = n.max(1);
    let w = (inner.width() - SEGMENT_GAP * (n - 1) as f32) / n as f32;
    (0..n)
        .map(|i| Rect::from_min_size(egui::pos2(inner.left() + i as f32 * (w + SEGMENT_GAP), inner.top()), vec2(w, inner.height())))
        .collect()
}

fn paint_segmented(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    segments: &[Rect],
    options: &[Seg],
    on: usize,
) -> Option<usize> {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let font = segment_font();
    // A sunken track (no line), the selected segment raised out of it.
    ui.painter().rect_filled(rect, CornerRadius::same(8), p.inset);
    let mut out = None;
    for (i, (r, s)) in segments.iter().zip(options).enumerate() {
        let sense = if s.enabled { Sense::click() } else { Sense::hover() };
        let resp = ui.interact(*r, id.with(("option", i)), sense);
        let resp = if s.tip.is_empty() { resp } else { resp.on_hover_text(s.tip) };
        let selected = i == on;
        if s.enabled && resp.hovered() && !selected {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, s.enabled, selected, s.text));
        if selected {
            ui.painter().rect_filled(r.translate(vec2(0.0, 1.0)), CornerRadius::same(6), Color32::from_black_alpha(if dark { 64 } else { 18 }));
            ui.painter().rect(*r, CornerRadius::same(6), p.surface, Stroke::new(1.0, p.border), StrokeKind::Inside);
        } else if s.enabled && resp.hovered() {
            ui.painter().rect_filled(*r, CornerRadius::same(6), p.hover);
        }
        let color = if !s.enabled {
            p.text_ghost
        } else if selected || resp.hovered() {
            p.text
        } else {
            p.text_muted
        };
        let content = segment_content(ui, s);
        let seg_painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        let mut x = (r.center().x - content / 2.0).max(r.left() + 4.0);
        let cy = r.center().y;
        if let Some(k) = s.agent {
            super::agent_logo::paint(&seg_painter, Rect::from_min_size(egui::pos2(x, cy - 6.0), vec2(12.0, 12.0)), k, p.text, !(selected || resp.hovered()));
            x += 12.0 + 6.0;
        } else if let Some(icon) = s.icon {
            let g = seg_painter.layout_no_wrap(icon.to_string(), style::icon_font(13.0), color);
            seg_painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g.clone(), color);
            x += g.size().x + 5.0;
        }
        let g = seg_painter.layout_no_wrap(s.text.to_string(), font.clone(), color);
        let w = g.size().x;
        seg_painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g, color);
        x += w + 6.0;
        if let Some((n, c)) = &s.count {
            // A count in its own colour (amber for waiting), else quiet: ghost, faint when on.
            let c = if *c == p.text_faint { if selected { p.text_faint } else { p.text_ghost } } else { *c };
            let g = seg_painter.layout_no_wrap(n.clone(), style::mono(10.5), c);
            seg_painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g, c);
        }
        if resp.clicked() && !selected {
            out = Some(i);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------------------------

/// A row of tabs with an underline under the selected one and a hairline under the whole
/// row. Returns each tab's response.
pub fn tab_strip<T: PartialEq + Copy>(
    ui: &mut Ui,
    current: &mut T,
    items: &[(T, &str)],
) -> Vec<Response> {
    let p = style::pal(ui);
    let start_x = ui.cursor().min.x;
    let right = ui.max_rect().right();
    let pad = 10.0;
    let mut out = Vec::with_capacity(items.len());
    let bottom = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (value, label) in items {
                let selected = *current == *value;
                let galley = ui.painter().layout_no_wrap(
                    label.to_string(),
                    style::medium(style::BODY),
                    Color32::PLACEHOLDER,
                );
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(galley.size().x + 2.0 * pad, 34.0), Sense::click());
                if resp.hovered() && !selected {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                resp.widget_info(|| {
                    WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, *label)
                });
                if resp.clicked() {
                    *current = *value;
                }
                let painter = ui.painter();
                let color = if selected || resp.hovered() {
                    p.text
                } else {
                    p.text_muted
                };
                painter.galley(
                    egui::pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0),
                    galley,
                    color,
                );
                if selected {
                    let line = Rect::from_min_max(
                        egui::pos2(rect.left() + pad - 4.0, rect.bottom() - 2.0),
                        egui::pos2(rect.right() - pad + 4.0, rect.bottom()),
                    );
                    painter.rect_filled(line, CornerRadius::same(1), p.accent);
                }
                if resp.has_focus() {
                    painter.rect_stroke(
                        rect.shrink(2.0),
                        CornerRadius::same(RADIUS),
                        Stroke::new(1.5, p.accent),
                        StrokeKind::Inside,
                    );
                }
                out.push(resp);
            }
        })
        .response
        .rect
        .bottom();
    ui.painter()
        .hline(start_x..=right, bottom - 0.5, Stroke::new(1.0, p.border));
    out
}

/// Covers `rect` with `color`, from clear to opaque towards the right (`to_right`) or the
/// left: the edge of a strip that hides more.
pub fn fade(painter: &egui::Painter, rect: Rect, color: Color32, to_right: bool) {
    let (left, right) = if to_right {
        (Color32::TRANSPARENT, color)
    } else {
        (color, Color32::TRANSPARENT)
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

// ---------------------------------------------------------------------------------------------
// Small pieces
// ---------------------------------------------------------------------------------------------

/// A keyboard shortcut hint (`⌘K`) drawn as a key cap.
pub fn kbd(ui: &mut Ui, keys: &str) -> Response {
    let p = style::pal(ui);
    let w = kbd_width(ui.painter(), keys);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, KBD_H), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_kbd_text(ui.painter(), rect.left_center(), keys, &p);
    }
    resp
}

/// Height of a key cap.
pub const KBD_H: f32 = 18.0;

/// How wide `paint_kbd_text` draws `keys`.
pub fn kbd_width(painter: &egui::Painter, keys: &str) -> f32 {
    (painter.layout_no_wrap(keys.to_string(), style::mono(11.0), Color32::PLACEHOLDER).size().x + 10.0).max(KBD_H)
}

/// Paints a key cap with its text at `left_center`; returns its width.
pub fn paint_kbd_text(painter: &egui::Painter, left_center: egui::Pos2, keys: &str, p: &style::Palette) -> f32 {
    paint_kbd_sized(painter, left_center, keys, p, KBD_H)
}

/// [`paint_kbd_text`] of another height (16 in the status bar).
pub fn paint_kbd_sized(painter: &egui::Painter, left_center: egui::Pos2, keys: &str, p: &style::Palette, h: f32) -> f32 {
    let size = if h < KBD_H { 10.0 } else { 11.0 };
    let galley = painter.layout_no_wrap(keys.to_string(), style::mono(size), p.text_muted);
    let rect = Rect::from_min_size(egui::pos2(left_center.x, left_center.y - h / 2.0), vec2((galley.size().x + 10.0).max(h), h));
    paint_kbd(painter, rect, p);
    painter.galley(rect.center() - galley.size() / 2.0, galley, p.text_muted);
    rect.width()
}

/// Key hints in a row, each a key cap and its word (`↑↓ choose   ↵ open`): the word Small in
/// the tertiary text, 6 after its key, 14 between hints. Returns how wide they are.
pub fn paint_hints(painter: &egui::Painter, left_center: egui::Pos2, hints: &[(&str, &str)], p: &style::Palette) -> f32 {
    let cy = left_center.y;
    let mut x = left_center.x;
    for (i, (keys, word)) in hints.iter().enumerate() {
        if i > 0 {
            x += 14.0;
        }
        x += paint_kbd_text(painter, egui::pos2(x, cy), keys, p) + 6.0;
        let g = painter.layout_no_wrap(word.to_string(), FontId::proportional(style::SMALL), p.text_faint);
        let w = g.size().x;
        painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g, p.text_faint);
        x += w;
    }
    x - left_center.x
}

/// How wide [`paint_hints`] draws `hints`.
pub fn hints_width(painter: &egui::Painter, hints: &[(&str, &str)]) -> f32 {
    hints
        .iter()
        .map(|(keys, word)| kbd_width(painter, keys) + 6.0 + painter.layout_no_wrap(word.to_string(), FontId::proportional(style::SMALL), Color32::PLACEHOLDER).size().x)
        .sum::<f32>()
        + 14.0 * hints.len().saturating_sub(1) as f32
}

/// The key cap behind a shortcut hint: a faint fill and a hairline.
pub fn paint_kbd(painter: &egui::Painter, rect: Rect, p: &style::Palette) {
    painter.rect(
        rect,
        CornerRadius::same(4),
        p.hover,
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
}

/// A filled dot (connection state).
pub fn dot(ui: &mut Ui, color: Color32, radius: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(radius * 2.0 + 2.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), radius, color);
    resp
}

/// A thin vertical divider between toolbar groups.
pub fn vdivider(ui: &mut Ui, height: f32) {
    let p = style::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, height), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, p.border));
}

/// An icon on its own, as a label.
pub fn icon(ui: &mut Ui, icon: &str, size: f32, color: Color32) -> Response {
    ui.add(
        egui::Label::new(
            RichText::new(icon)
                .font(style::icon_font(size))
                .color(color),
        )
        .selectable(false),
    )
}

/// A bordered card.
pub fn card(ui: &Ui) -> egui::Frame {
    let p = style::pal(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(style::RADIUS_CARD))
        .inner_margin(egui::Margin::same(14))
}

/// An icon in a soft circle of `color` (dialog headers, empty states).
pub fn icon_badge(ui: &mut Ui, icon: &str, color: Color32, diameter: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    let dark = ui.visuals().dark_mode;
    ui.painter().circle_filled(
        rect.center(),
        diameter / 2.0,
        style::soft(color, if dark { 0.18 } else { 0.12 }),
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        style::icon_font((diameter * 0.48).round()),
        color,
    );
    resp
}

/// Widest an empty state's sentence runs.
const EMPTY_TEXT_W: f32 = 340.0;
/// Room between an empty state's parts (tile, title, sentence, action).
const EMPTY_GAP: f32 = 10.0;

/// An empty state's icon tile: 48 square, rounded 12, the hover fill and a hairline, the icon
/// in the secondary text.
fn paint_empty_tile(painter: &egui::Painter, rect: Rect, icon: &str, p: &style::Palette) {
    painter.rect(rect, CornerRadius::same(12), p.hover, Stroke::new(1.0, p.border), StrokeKind::Inside);
    painter.text(rect.center(), Align2::CENTER_CENTER, icon, style::icon_font(22.0), p.text_muted);
}

/// A centered empty state, the same shape everywhere: a quiet icon tile, a title, one sentence,
/// then whatever `actions` adds (at most one button). Centered in the height left (by the
/// height it took the frame before).
pub fn empty_state(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    body: &str,
    actions: impl FnOnce(&mut Ui),
) {
    let p = style::pal(ui);
    let id = ui.id().with(("empty-state-h", title));
    let last_h: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(150.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(((ui.available_height() - last_h) / 2.0).max(12.0));
        let top = ui.cursor().top();
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
        paint_empty_tile(ui.painter(), rect, icon, &p);
        ui.add_space(EMPTY_GAP);
        ui.scope(|ui| {
            ui.set_max_width(EMPTY_TEXT_W);
            ui.add(egui::Label::new(RichText::new(title).font(style::semibold(style::HEADING)).color(p.text)).wrap());
            if !body.is_empty() {
                ui.add_space(EMPTY_GAP);
                ui.add(egui::Label::new(RichText::new(body).font(egui::FontId::proportional(style::SMALL)).color(p.text_muted)).wrap());
            }
        });
        ui.add_space(EMPTY_GAP);
        actions(ui);
        let h = ui.min_rect().bottom() - top;
        if (h - last_h).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, h));
            ui.ctx().request_repaint();
        }
    });
}

/// An empty state's one action: a Secondary S button (its icon, label and key hint).
pub type EmptyAction<'a> = (Option<&'a str>, &'a str, Option<&'a str>);

/// [`empty_state`] centered in `rect`, with at most one action; returns the action's button.
pub fn empty_state_at(ui: &mut Ui, rect: Rect, icon: &str, title: &str, body: &str, action: Option<EmptyAction>) -> Option<Response> {
    let p = style::pal(ui);
    let w = (rect.width() - 48.0).clamp(120.0, EMPTY_TEXT_W);
    let title_h = ui.painter().layout(title.to_string(), style::semibold(style::HEADING), p.text, w).size().y;
    let body_h = if body.is_empty() { 0.0 } else { EMPTY_GAP + ui.painter().layout(body.to_string(), egui::FontId::proportional(style::SMALL), p.text_muted, w).size().y };
    let h = 48.0 + EMPTY_GAP + title_h + body_h + if action.is_some() { EMPTY_GAP + 24.0 } else { 0.0 };
    let top = (rect.center().y - h / 2.0).max(rect.top() + 12.0);
    let col = Rect::from_min_max(egui::pos2(rect.center().x - w / 2.0, top), egui::pos2(rect.center().x + w / 2.0, rect.bottom().max(top + h)));
    let mut button = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(col).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (tile, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
        paint_empty_tile(ui.painter(), tile, icon, &p);
        ui.add_space(EMPTY_GAP);
        ui.add(egui::Label::new(RichText::new(title).font(style::semibold(style::HEADING)).color(p.text)).wrap());
        if !body.is_empty() {
            ui.add_space(EMPTY_GAP);
            ui.add(egui::Label::new(RichText::new(body).font(egui::FontId::proportional(style::SMALL)).color(p.text_muted)).wrap());
        }
        if let Some((icon, label, keys)) = action {
            ui.add_space(EMPTY_GAP);
            let r = button_keys(ui, Kind::Secondary, icon, label, keys, true);
            #[cfg(debug_assertions)]
            crate::devtest::record("empty-action", r.rect);
            button = Some(r);
        }
    });
    button
}

/// `ScrollArea::show_rows` for rows of exactly `row_h` laid out edge to edge. egui places the
/// rows `row_h + item_spacing.y` apart, so the spacing is zeroed around the area too:
/// otherwise the rows slip by that much each time one scrolls out of view and the bottom of
/// the list is left empty.
pub fn show_rows<R>(
    area: egui::ScrollArea,
    ui: &mut Ui,
    row_h: f32,
    total: usize,
    add: impl FnOnce(&mut Ui, std::ops::Range<usize>) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, row_h, total, add)
    })
    .inner
}

// ---------------------------------------------------------------------------------------------
// Pills, badges, labels
// ---------------------------------------------------------------------------------------------

/// Height of a pill.
pub const PILL_H: f32 = 20.0;

/// How wide a pill with `icon` and `text` is.
pub fn pill_width(painter: &egui::Painter, icon: Option<&str>, text: &str) -> f32 {
    let w = painter.layout_no_wrap(text.to_string(), style::medium(12.0), Color32::PLACEHOLDER).size().x;
    let i = icon.map_or(0.0, |i| painter.layout_no_wrap(i.to_string(), style::icon_fill(12.0), Color32::PLACEHOLDER).size().x + 5.0);
    w + i + if icon.is_some() { 14.0 } else { 16.0 }
}

/// Paints a pill (soft fill, coloured icon and text) with its left edge at `left_center`;
/// returns its rectangle. Status icons (bell, check, cross) are drawn filled.
pub fn paint_pill(painter: &egui::Painter, left_center: egui::Pos2, icon: Option<&str>, text: &str, fg: Color32, bg: Color32) -> Rect {
    let w = pill_width(painter, icon, text);
    let rect = Rect::from_min_size(egui::pos2(left_center.x, left_center.y - PILL_H / 2.0), vec2(w, PILL_H));
    painter.rect_filled(rect, CornerRadius::same(10), bg);
    let mut x = rect.left() + if icon.is_some() { 6.0 } else { 8.0 };
    if let Some(i) = icon {
        let g = painter.layout_no_wrap(i.to_string(), style::icon_fill(12.0), fg);
        painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g.clone(), fg);
        x += g.size().x + 5.0;
    }
    let g = painter.layout_no_wrap(text.to_string(), style::medium(12.0), fg);
    painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    rect
}

/// A pill as a widget.
pub fn pill(ui: &mut Ui, icon: Option<&str>, text: &str, fg: Color32, bg: Color32) -> Response {
    let w = pill_width(ui.painter(), icon, text);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, PILL_H), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_pill(ui.painter(), rect.left_center(), icon, text, fg, bg);
    }
    resp
}

/// A status pill: the status colour on its soft tint.
pub fn status_pill(ui: &mut Ui, icon: &str, text: &str, color: Color32) -> Response {
    let bg = style::tint(color, ui.visuals().dark_mode);
    pill(ui, Some(icon), text, color, bg)
}

/// How wide [`paint_state_pill`] draws.
/// An agent's mark in a 16 px square (its logo, or a terminal glyph when it has none or none
/// runs): beside a pane's name, in the Inbox and in tiles.
pub fn paint_agent_avatar(painter: &egui::Painter, rect: Rect, agent: Option<tc_core::agent::AgentKind>, p: &style::Palette) {
    if let Some(a) = agent
        && super::agent_logo::paint(painter, rect.shrink(1.0), a, p.text, false)
    {
        return;
    }
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, super::icons::TERMINAL_WINDOW, style::icon_font(rect.height() - 2.0), p.text_faint);
}

/// The Agent avatar: the agent's mark on a quiet tile (`fill/active`), `rect` square (S 16 ·
/// M 20 · L 28, rounded 4 · 5 · 7, the mark 68% of it); a shell (no agent, or one without a
/// mark) shows a terminal glyph.
pub fn paint_agent_tile(painter: &egui::Painter, rect: Rect, agent: Option<tc_core::agent::AgentKind>, p: &style::Palette) {
    let s = rect.width();
    let r = if s >= 26.0 { 7 } else if s >= 19.0 { 5 } else { 4 };
    painter.rect_filled(rect, CornerRadius::same(r), p.subtle);
    let mark = Rect::from_center_size(rect.center(), Vec2::splat((s * 0.68).round()));
    if let Some(a) = agent
        && super::agent_logo::paint(painter, mark, a, p.text, false)
    {
        return;
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, super::icons::TERMINAL, style::icon_font((s * 0.72).round()), p.text_muted);
}

pub fn state_pill_width(painter: &egui::Painter, s: tc_core::status::Status, text: &str) -> f32 {
    let w = painter.layout_no_wrap(text.to_string(), style::medium(12.0), Color32::PLACEHOLDER).size().x;
    let glyph = if super::status::has_glyph(s) { 12.0 + 5.0 } else { 0.0 };
    w + glyph + 14.0
}

/// A pane's status as a pill: its glyph (the lattice while it runs) and `text` in its colour,
/// on the colour's tint; a quiet status on the hover fill. Returns its rectangle.
pub fn paint_state_pill(painter: &egui::Painter, left_center: egui::Pos2, s: tc_core::status::Status, text: &str, p: &style::Palette, dark: bool) -> Rect {
    let w = state_pill_width(painter, s, text);
    let rect = Rect::from_min_size(egui::pos2(left_center.x, left_center.y - PILL_H / 2.0), vec2(w, PILL_H));
    let c = super::status::color(s, p);
    let quiet = matches!(s, tc_core::status::Status::Idle | tc_core::status::Status::Ended | tc_core::status::Status::Unknown);
    painter.rect_filled(rect, CornerRadius::same(10), if quiet { p.accent_soft } else { style::tint(c, dark) });
    let mut x = rect.left() + 6.0;
    if super::status::has_glyph(s) {
        super::status::paint_glyph(painter, egui::pos2(x + 6.0, rect.center().y), s, p, 12.0);
        x += 12.0 + 5.0;
    }
    let fg = if quiet { p.text_muted } else { c };
    let g = painter.layout_no_wrap(text.to_string(), style::medium(12.0), fg);
    painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    rect
}

/// A count in a filled capsule (16 high), its right edge at `right_center`; returns its
/// rectangle.
pub fn paint_badge(painter: &egui::Painter, right_center: egui::Pos2, text: &str, fill: Color32, fg: Color32, height: f32) -> Rect {
    let g = painter.layout_no_wrap(text.to_string(), style::mono_semibold(if height < 16.0 { 9.5 } else { 10.0 }), fg);
    let w = (g.size().x + 8.0).max(height);
    let rect = Rect::from_min_size(egui::pos2(right_center.x - w, right_center.y - height / 2.0), vec2(w, height));
    painter.rect_filled(rect, CornerRadius::same((height / 2.0) as u8), fill);
    painter.galley(rect.center() - g.size() / 2.0, g, fg);
    rect
}

/// The text colour on a status-filled badge: dark on amber and green in the dark theme, white
/// otherwise.
pub fn badge_text(fill: Color32, p: &style::Palette, dark: bool) -> Color32 {
    if dark && (fill == p.warn || fill == p.ok) { Color32::from_rgb(0x11, 0x11, 0x11) } else { Color32::WHITE }
}

/// A section's title ("Projects"), in sentence case; returns the galley to place.
pub fn section_galley(painter: &egui::Painter, text: &str, color: Color32) -> std::sync::Arc<egui::Galley> {
    painter.layout_no_wrap(text.to_string(), style::medium(style::LABEL), color)
}

/// A key hint as plain quiet text (`⌘J`), as menus and rows show them.
pub fn keys_galley(painter: &egui::Painter, keys: &str, color: Color32) -> std::sync::Arc<egui::Galley> {
    painter.layout_no_wrap(keys.to_string(), style::mono(10.5), color)
}

// ---------------------------------------------------------------------------------------------
// Lattice, project tiles, chips
// ---------------------------------------------------------------------------------------------

/// The lattice: the 3 × 3 grid of the app icon, `size` across (10, 14 or 22), in `color`.
/// Running, a light travels along the icon's "</" path (dots 2 → 4 → 8, then 3 → 5) once every
/// 1.2 s, and the caller's frame is asked again; still, the path shows brighter.
pub fn paint_lattice(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32, running: bool) {
    let dot = (size * 0.2).max(2.0);
    let step = (size - dot) / 2.0;
    // Row-major: 0 1 2 / 3 4 5 / 6 7 8. The path: 1, 3, 7, then 2, 4 (0-based).
    const PATH: [(usize, f64); 5] = [(1, 0.0), (3, 0.15), (7, 0.3), (2, 0.6), (4, 0.75)];
    let t = painter.ctx().input(|i| i.time);
    for i in 0..9 {
        let (cx, cy) = ((i % 3) as f32 - 1.0, (i / 3) as f32 - 1.0);
        let on_path = PATH.iter().find(|(d, _)| *d == i);
        let alpha = if running {
            match on_path {
                Some((_, delay)) => {
                    let phase = ((t - delay).rem_euclid(1.2) / 1.2) as f32;
                    if phase < 0.35 { 1.0 - 0.78 * phase / 0.35 } else { 0.22 }
                }
                None => 0.22,
            }
        } else if on_path.is_some_and(|(d, _)| *d != 4) {
            0.9
        } else {
            0.45
        };
        let c = egui::pos2(center.x + cx * step, center.y + cy * step);
        painter.rect_filled(Rect::from_center_size(c, Vec2::splat(dot)), CornerRadius::same((dot / 2.0) as u8), color.gamma_multiply(alpha));
    }
    if running {
        painter.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

/// Visual emphasis of a project's sculpted monochrome folder icon (Conductor × macOS style).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderTone {
    /// Quiet graphite silhouette for idle projects so long lists stay calm and scannable.
    Idle,
    /// Lifted graphite-silver tone under the pointer.
    Hover,
    /// Brighter brushed slate for projects in the Active group or headers/cards.
    Active,
    /// Crisp anodized silver for the currently selected project.
    Selected,
}

/// Linearly interpolates two opaque colors (`t` in `0.0..=1.0`).
fn lerp_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

/// A project's identity icon: a frameless sculpted solid monochrome folder (graphite → brushed
/// metallic silver) with beveled back tab, soft vertical sheen, and specular top rim.
pub fn paint_project_folder(painter: &egui::Painter, rect: Rect, tone: FolderTone, dark: bool) {
    let side = rect.width().min(rect.height());
    let w = side * 0.96;
    let h = side * 0.78;
    let c = rect.center();
    let x0 = c.x - w * 0.5;
    let x1 = c.x + w * 0.5;
    let y0 = c.y - h * 0.5;
    let y1 = c.y + h * 0.5;

    let (back, front_top, front_bot, rim, groove) = if dark {
        match tone {
            FolderTone::Idle => (
                Color32::from_rgb(0x3E, 0x43, 0x4F),
                Color32::from_rgb(0x5B, 0x61, 0x70),
                Color32::from_rgb(0x4A, 0x50, 0x5E),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x24),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x38),
            ),
            FolderTone::Hover => (
                Color32::from_rgb(0x56, 0x5D, 0x6D),
                Color32::from_rgb(0x81, 0x89, 0x9C),
                Color32::from_rgb(0x6A, 0x72, 0x84),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x38),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x40),
            ),
            FolderTone::Active => (
                Color32::from_rgb(0x60, 0x68, 0x7A),
                Color32::from_rgb(0x96, 0x9F, 0xB3),
                Color32::from_rgb(0x7C, 0x85, 0x99),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x48),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x44),
            ),
            FolderTone::Selected => (
                Color32::from_rgb(0x7B, 0x85, 0x9C),
                Color32::from_rgb(0xCB, 0xD3, 0xE3),
                Color32::from_rgb(0xA7, 0xB1, 0xC4),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x73),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x48),
            ),
        }
    } else {
        match tone {
            FolderTone::Idle => (
                Color32::from_rgb(0x9B, 0xA2, 0xB0),
                Color32::from_rgb(0xBC, 0xC2, 0xCE),
                Color32::from_rgb(0xA5, 0xAC, 0xB9),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x8C),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x1A),
            ),
            FolderTone::Hover => (
                Color32::from_rgb(0x79, 0x82, 0x94),
                Color32::from_rgb(0x9A, 0xA2, 0xB2),
                Color32::from_rgb(0x84, 0x8C, 0x9E),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x8C),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x1E),
            ),
            FolderTone::Active => (
                Color32::from_rgb(0x59, 0x63, 0x75),
                Color32::from_rgb(0x7B, 0x85, 0x99),
                Color32::from_rgb(0x66, 0x70, 0x85),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x73),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x22),
            ),
            FolderTone::Selected => (
                Color32::from_rgb(0x37, 0x41, 0x51),
                Color32::from_rgb(0x52, 0x5F, 0x73),
                Color32::from_rgb(0x3F, 0x4A, 0x5C),
                Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x59),
                Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 0x26),
            ),
        }
    };

    let r_tab = (w * 0.12).round().clamp(1.0, 3.0) as u8;
    let r_body = (w * 0.14).round().clamp(2.0, 4.0) as u8;
    let shoulder_y = y0 + h * 0.16;
    let front_y = y0 + h * 0.26;

    // Back plate: left tab, smooth diagonal shoulder transition, and right back ledge.
    let tab_rect = Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x0 + w * 0.42, front_y + 2.0));
    painter.rect_filled(tab_rect, CornerRadius { nw: r_tab, ne: r_tab, sw: 0, se: 0 }, back);
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(x0 + w * 0.36, y0 + 0.4),
            egui::pos2(x0 + w * 0.41, y0 + 0.4),
            egui::pos2(x0 + w * 0.53, shoulder_y + 0.4),
            egui::pos2(x0 + w * 0.53, front_y + 2.0),
            egui::pos2(x0 + w * 0.36, front_y + 2.0),
        ],
        back,
        Stroke::NONE,
    ));
    let ledge = Rect::from_min_max(egui::pos2(x0, shoulder_y), egui::pos2(x1, front_y + 2.0));
    painter.rect_filled(ledge, CornerRadius { nw: 0, ne: r_tab, sw: 0, se: 0 }, back);

    // Subtle groove shadow separating front metallic flap from back tab.
    painter.hline((x0 + 1.0)..=(x1 - 1.0), front_y - 0.35, Stroke::new(0.8, groove));

    // Front sculpted flap with silky multi-band vertical metallic gradient (native AA corners).
    let front = Rect::from_min_max(egui::pos2(x0, front_y), egui::pos2(x1, y1));
    let fh = front.height();
    painter.rect_filled(front, CornerRadius::same(r_body), front_bot);
    let top_cr = CornerRadius { nw: r_body, ne: r_body, sw: 0, se: 0 };
    painter.rect_filled(
        Rect::from_min_max(front.min, egui::pos2(x1, front_y + fh * 0.76)),
        top_cr,
        lerp_rgb(front_top, front_bot, 0.62),
    );
    painter.rect_filled(
        Rect::from_min_max(front.min, egui::pos2(x1, front_y + fh * 0.52)),
        top_cr,
        lerp_rgb(front_top, front_bot, 0.28),
    );
    painter.rect_filled(
        Rect::from_min_max(front.min, egui::pos2(x1, front_y + fh * 0.28)),
        top_cr,
        front_top,
    );

    // Crisp specular metallic highlight along the front flap's top edge.
    let inset = (f32::from(r_body) * 0.65).max(1.2);
    painter.hline((front.left() + inset)..=(front.right() - inset), front.top() + 0.55, Stroke::new(0.9, rim));
}

/// Default project icon for headers, cards, palette rows, and dialogs (Active sculpted folder).
pub fn paint_project_tile(painter: &egui::Painter, rect: Rect, _letters: &str, _color: Color32, dark: bool) {
    paint_project_folder(painter, rect, FolderTone::Active, dark);
}

/// A chip in the top bar (branch, changes, server): an icon, text, a hover fill. `mono` sets
/// the text in the data font. Returns the response.
pub fn chip(ui: &mut Ui, icon: Option<&str>, text: &str, mono: bool, trailing: Option<&str>) -> Response {
    let p = style::pal(ui);
    let font = if mono { style::mono(11.5) } else { egui::FontId::proportional(12.0) };
    let g = ui.painter().layout_no_wrap(text.to_string(), font, p.text_muted);
    let iw = icon.map_or(0.0, |_| 13.0 + 6.0);
    let tw = trailing.map_or(0.0, |_| 6.0 + 11.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(8.0 + iw + g.size().x + tw + 8.0, 26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::same(RADIUS), p.hover);
        }
        let mut x = rect.left() + 8.0;
        if let Some(i) = icon {
            painter.text(egui::pos2(x + 6.5, rect.center().y), Align2::CENTER_CENTER, i, style::icon_font(13.0), p.text_faint);
            x += 13.0 + 6.0;
        }
        let c = if resp.hovered() { p.text } else { p.text_muted };
        let gw = g.size().x;
        painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, c);
        if let Some(t) = trailing {
            painter.text(egui::pos2(x + gw + 6.0 + 5.5, rect.center().y), Align2::CENTER_CENTER, t, style::icon_font(11.0), p.text_ghost);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A vertical hairline between groups of the top bar (16 high).
pub fn vsep(ui: &mut Ui) {
    let p = style::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 16.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, p.border_strong));
}

// ---------------------------------------------------------------------------------------------
// Form controls
// ---------------------------------------------------------------------------------------------

/// An on/off switch (26 × 16). Clicking flips `on`; the response says it changed.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let p = style::pal(ui);
    let enabled = ui.is_enabled();
    let (rect, mut resp) = ui.allocate_exact_size(vec2(26.0, 16.0), Sense::click());
    if enabled && resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, *on, ""));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
        let track = if *on { p.accent } else { p.border_heavy };
        let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.45) };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(8), fade(track));
        let x = egui::lerp(rect.left() + 8.0..=rect.right() - 8.0, t);
        let c = egui::pos2(x, rect.center().y);
        painter.circle_filled(c + vec2(0.0, 0.5), 6.0, Color32::from_black_alpha(60));
        painter.circle_filled(c, 6.0, fade(Color32::WHITE));
        if resp.has_focus() {
            painter.rect_stroke(rect.expand(2.0), CornerRadius::same(10), Stroke::new(2.0, p.ring), StrokeKind::Outside);
        }
    }
    resp
}

/// A number with − and + on either side (28 high). Returns −1 or +1 when one is clicked.
pub fn stepper(ui: &mut Ui, text: &str) -> i32 {
    let p = style::pal(ui);
    let g = ui.painter().layout_no_wrap(text.to_string(), style::mono(12.0), p.text);
    let w = 26.0 * 2.0 + g.size().x + 18.0 + 2.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, style::CONTROL_H), Sense::hover());
    let mut out = 0;
    if ui.is_rect_visible(rect) || resp.hovered() {
        let painter = ui.painter().clone();
        let fill = if ui.visuals().dark_mode { p.inset } else { p.surface };
        painter.rect(rect, CornerRadius::same(RADIUS), fill, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
        let minus = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(26.0, rect.height() - 2.0));
        let plus = Rect::from_min_size(egui::pos2(rect.right() - 27.0, rect.top() + 1.0), vec2(26.0, rect.height() - 2.0));
        for (r, glyph, step, salt) in [(minus, super::icons::MINUS, -1, "minus"), (plus, super::icons::PLUS, 1, "plus")] {
            let b = ui.interact(r, resp.id.with(salt), Sense::click());
            if b.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.rect_filled(r, CornerRadius::same(RADIUS - 1), p.hover);
            }
            painter.text(r.center(), Align2::CENTER_CENTER, glyph, style::icon_font(12.0), if b.hovered() { p.text } else { p.text_faint });
            if b.clicked() {
                out = step;
            }
        }
        painter.vline(minus.right(), rect.y_range().shrink(1.0), Stroke::new(1.0, p.border));
        painter.vline(plus.left(), rect.y_range().shrink(1.0), Stroke::new(1.0, p.border));
        painter.galley(rect.center() - g.size() / 2.0, g, p.text);
    }
    out
}

/// The Slate stepper (30 high, a hairline box): − as a small icon button, the value in the data
/// font centred in `value_w` (70 in Settings), + as a small icon button. Returns −1 or +1 when one
/// is clicked.
pub fn number_stepper(ui: &mut Ui, text: &str, value_w: f32) -> i32 {
    let p = style::pal(ui);
    let g = ui.painter().layout_no_wrap(text.to_string(), style::mono(12.0), p.text);
    let w = 3.0 + 24.0 + 2.0 + value_w.max(g.size().x + 8.0) + 2.0 + 24.0 + 3.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
    let mut out = 0;
    let painter = ui.painter().clone();
    painter.rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
    let minus = Rect::from_min_size(egui::pos2(rect.left() + 3.0, rect.center().y - 12.0), Vec2::splat(24.0));
    let plus = Rect::from_min_size(egui::pos2(rect.right() - 3.0 - 24.0, rect.center().y - 12.0), Vec2::splat(24.0));
    let enabled = ui.is_enabled();
    for (r, glyph, step, salt) in [(minus, super::icons::MINUS, -1, "minus"), (plus, super::icons::PLUS, 1, "plus")] {
        let b = ui.interact(r, resp.id.with(salt), Sense::click());
        let hovered = enabled && b.hovered();
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            painter.rect_filled(r, CornerRadius::same(RADIUS), if b.is_pointer_button_down_on() { p.subtle } else { p.hover });
        }
        let c = if hovered { p.text } else { p.text_muted };
        painter.text(r.center(), Align2::CENTER_CENTER, glyph, style::icon_font(14.0), if enabled { c } else { c.gamma_multiply(0.45) });
        if enabled && b.clicked() {
            out = step;
        }
    }
    painter.galley(rect.center() - g.size() / 2.0, g, if enabled { p.text } else { p.text_faint });
    out
}

/// A drop-down: the current choice in a box with a caret; a click lists `options` under it.
/// Returns the option picked.
pub fn select(ui: &mut Ui, id_salt: impl std::hash::Hash + std::fmt::Debug, current: &str, options: &[&str], min_width: f32) -> Option<usize> {
    let p = style::pal(ui);
    let g = ui.painter().layout_no_wrap(current.to_string(), egui::FontId::proportional(style::BODY), p.text);
    let w = (g.size().x + 10.0 + 8.0 + 11.0 + 8.0).max(min_width);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, style::CONTROL_H), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    #[cfg(debug_assertions)]
    let dt_salt = format!("{id_salt:?}").trim_matches('"').to_string();
    #[cfg(debug_assertions)]
    crate::devtest::record(format!("select:{dt_salt}"), rect);
    let id = ui.id().with(id_salt);
    if ui.is_rect_visible(rect) {
        let dark = ui.visuals().dark_mode;
        let fill = if resp.hovered() { style::over(p.surface, if dark { Color32::WHITE } else { Color32::BLACK }, 0.035) } else { p.surface };
        ui.painter().rect(rect, CornerRadius::same(RADIUS + 1), fill, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
        ui.painter().galley(egui::pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, p.text);
        ui.painter().text(egui::pos2(rect.right() - 9.0, rect.center().y), Align2::RIGHT_CENTER, super::icons::CARET_UP_DOWN, style::icon_font(12.0), p.text_faint);
    }
    let mut picked = None;
    egui::Popup::menu(&resp).id(id).width(w).show(|ui| {
        menu_body(ui);
        for (i, o) in options.iter().enumerate() {
            let on = *o == current;
            let item = menu_item(ui, on.then_some(super::icons::CHECK), o, None, false);
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("select-opt:{dt_salt}:{i}"), item.rect);
            if item.clicked() {
                picked = Some(i);
                ui.close();
            }
        }
    });
    picked
}

/// A text field with an optional leading icon and a hint (30 high, 26 when `small`), on the
/// canvas colour, ringed in the accent while it has the keyboard.
pub fn field(ui: &mut Ui, id: egui::Id, text: &mut String, icon: Option<&str>, hint: &str, width: f32, small: bool) -> Response {
    let p = style::pal(ui);
    let h = if small { 26.0 } else { 30.0 };
    let pad = if small { 8.0 } else { 10.0 };
    let font = egui::FontId::proportional(if small { 12.0 } else { 13.0 });
    let (rect, outer) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    if outer.clicked() {
        ui.ctx().memory_mut(|m| m.request_focus(id));
    }
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let painter = ui.painter();
    if focused {
        painter.rect_stroke(rect.expand(3.0), CornerRadius::same(RADIUS + 4), Stroke::new(3.0, style::soft(p.accent, 0.25)), StrokeKind::Inside);
    }
    painter.rect(rect, CornerRadius::same(RADIUS + 1), p.inset, Stroke::new(1.0, if focused { p.accent } else { p.border_strong }), StrokeKind::Inside);
    let mut x = rect.left() + pad;
    if let Some(i) = icon {
        let g = painter.layout_no_wrap(i.to_string(), style::icon_font(14.0), p.text_faint);
        painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g.clone(), p.text_faint);
        x += g.size().x + 8.0;
    }
    let inner = Rect::from_min_max(egui::pos2(x, rect.top() + 1.0), egui::pos2(rect.right() - pad, rect.bottom() - 1.0));
    // A child that leaves the parent's layout alone (the field's place is taken above).
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.add_sized(
        inner.size(),
        egui::TextEdit::singleline(text)
            .id(id)
            .char_limit(4_096)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(font)
            .hint_text(RichText::new(hint).color(p.text_faint))
            .vertical_align(egui::Align::Center),
    )
}

// ---------------------------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------------------------

/// Call first in a menu's contents: items sit edge to edge.
pub fn menu_body(ui: &mut Ui) {
    ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
    ui.set_min_width(232.0);
}

/// A menu row: an icon (or room for one), a label, a key hint at the right. Hovered, it fills
/// with the accent. `danger` draws it in the error colour.
pub fn menu_item(ui: &mut Ui, icon: Option<&str>, label: &str, keys: Option<&str>, danger: bool) -> Response {
    let p = style::pal(ui);
    let enabled = ui.is_enabled();
    let label_g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), Color32::PLACEHOLDER);
    let keys_g = keys.filter(|k| !k.is_empty()).map(|k| keys_galley(ui.painter(), k, Color32::PLACEHOLDER));
    let want = 8.0 + 15.0 + 9.0 + label_g.size().x + keys_g.as_ref().map_or(0.0, |g| g.size().x + 18.0) + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(want), 28.0), Sense::click());
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let painter = ui.painter();
        if hovered {
            painter.rect_filled(rect, CornerRadius::same(6), p.subtle);
        }
        let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.45) };
        let (text_c, icon_c, keys_c) = if danger {
            (p.err, p.err, p.text_faint)
        } else if hovered {
            (p.text, p.text, p.text_faint)
        } else if !enabled {
            (p.text_ghost, p.text_ghost, p.text_ghost)
        } else {
            (p.text, p.text_muted, p.text_faint)
        };
        if let Some(i) = icon {
            painter.text(egui::pos2(rect.left() + 8.0 + 7.5, rect.center().y), Align2::CENTER_CENTER, i, style::icon_font(14.0), fade(icon_c));
        }
        painter.galley(egui::pos2(rect.left() + 32.0, rect.center().y - label_g.size().y / 2.0), label_g, fade(text_c));
        if let Some(g) = keys_g {
            painter.galley(egui::pos2(rect.right() - 8.0 - g.size().x, rect.center().y - g.size().y / 2.0), g, fade(keys_c));
        }
    }
    resp
}

/// A line between groups of a menu.
pub fn menu_sep(ui: &mut Ui) {
    let p = style::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
    ui.painter().hline(rect.x_range().shrink(6.0), rect.center().y, Stroke::new(1.0, p.border));
}

/// A small title over a group of menu rows.
pub fn menu_header(ui: &mut Ui, text: &str) {
    let p = style::pal(ui);
    let g = ui.painter().layout_no_wrap(text.to_string(), style::medium(style::LABEL), p.text_faint);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 10.0), Sense::hover());
    ui.painter().galley(egui::pos2(rect.left() + 8.0, rect.top() + 6.0), g, p.text_faint);
}

/// A menu row that opens a submenu (a caret at its right); show the submenu with
/// `egui::containers::menu::SubMenu::new().show(ui, &response, …)`.
pub fn submenu_item(ui: &mut Ui, icon: Option<&str>, label: &str) -> Response {
    let r = menu_item(ui, icon, label, None, false);
    let p = style::pal(ui);
    let c = if r.hovered() { p.text } else { p.text_faint };
    ui.painter().text(egui::pos2(r.rect.right() - 10.0, r.rect.center().y), Align2::CENTER_CENTER, super::icons::CARET_RIGHT, style::icon_font(11.0), c);
    r
}

// ---------------------------------------------------------------------------------------------
// ADE Design System Primitives (Linear / Zed / Raycast / Warp restraint)
// ---------------------------------------------------------------------------------------------

/// Compact semantic status badge (`Running`, `Rate-Limited`, `Cooldown`, `Idle`, `Error`).
pub fn status_badge(ui: &mut Ui, label: &str, color: Color32, mono: bool) -> Response {
    let dark = ui.visuals().dark_mode;
    let font = if mono { style::mono_medium(10.5) } else { style::medium(11.0) };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, color);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 20.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let bg = style::tint(color, dark);
        let stroke = Stroke::new(1.0, style::soft(color, if dark { 0.32 } else { 0.28 }));
        ui.painter().rect(rect, CornerRadius::same(5), bg, stroke, StrokeKind::Inside);
        ui.painter().circle_filled(egui::pos2(rect.left() + 7.5, rect.center().y), 2.5, color);
        ui.painter().galley(egui::pos2(rect.left() + 13.0, rect.center().y - g.size().y / 2.0), g, color);
    }
    resp
}

/// Crisp, optically centered vector checkmark (replaces fuzzy/off-center font glyph in checkboxes).
pub fn paint_check_mark(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let p1 = egui::pos2(center.x - size * 0.31, center.y + size * 0.03);
    let p2 = egui::pos2(center.x - size * 0.07, center.y + size * 0.27);
    let p3 = egui::pos2(center.x + size * 0.34, center.y - size * 0.24);
    let stroke = Stroke::new((size * 0.145).clamp(1.4, 2.0), color);
    painter.line_segment([p1, p2], stroke);
    painter.line_segment([p2, p3], stroke);
    painter.circle_filled(p2, stroke.width * 0.45, color);
}

/// Crisp Linear/macOS-grade checkbox (`15×15` or `16×16`) with optically centered vector checkmark.
pub fn paint_checkbox(painter: &egui::Painter, rect: Rect, checked: bool, hovered: bool, p: &style::Palette) {
    let radius = CornerRadius::same(4);
    if checked {
        painter.rect_filled(rect, radius, p.accent);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, style::soft(Color32::WHITE, 0.16)),
            StrokeKind::Inside,
        );
        paint_check_mark(painter, rect.center(), rect.width() * 0.72, p.on_accent);
    } else {
        let fill = if hovered { p.hover } else { p.inset };
        let border = if hovered { p.text_faint } else { p.border_heavy };
        painter.rect(rect, radius, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    }
}

/// Hairline quota / usage progress meter (`pct` in `0.0..=100.0`).
pub fn paint_quota_bar(painter: &egui::Painter, rect: Rect, pct: f32, color: Color32, p: &style::Palette) {
    let clamped = (pct / 100.0).clamp(0.0, 1.0);
    let r = CornerRadius::same((rect.height() / 2.0).round() as u8);
    painter.rect_filled(rect, r, p.subtle);
    if clamped > 0.0 {
        let fill = Rect::from_min_size(rect.min, vec2((rect.width() * clamped).max(3.0), rect.height()));
        painter.rect_filled(fill, r, color);
    }
}

/// Sleek elevated account profile pill rendered in pane headers (e.g. `● agy1 [89%] ⌄`).
/// When `badge_tint` is `Some(c)`, renders the quota/status micro-badge with a subtle tinted pill.
pub fn profile_chip(
    ui: &mut Ui,
    name: &str,
    badge: Option<&str>,
    dot_color: Color32,
    badge_tint: Option<Color32>,
    active: bool,
) -> Response {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let name_g = ui.painter().layout_no_wrap(name.to_string(), style::medium(11.5), p.text);
    let badge_g = badge.map(|d| {
        let (font, col) = match badge_tint {
            Some(c) => (style::mono_semibold(10.0), c),
            None => (style::mono(10.0), p.text_muted),
        };
        (ui.painter().layout_no_wrap(d.to_string(), font, col), col)
    });
    let bw = badge_g.as_ref().map_or(0.0, |(g, _)| 6.0 + g.size().x + 10.0);
    let w = 9.0 + 6.0 + 6.0 + name_g.size().x + bw + 5.0 + 9.0 + 7.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if active {
            p.surface
        } else if resp.hovered() {
            p.subtle
        } else {
            p.hover
        };
        let stroke = Stroke::new(
            1.0,
            if active || resp.hovered() {
                p.border_strong
            } else {
                style::soft(p.border_strong, 0.55)
            },
        );
        ui.painter().rect(rect, CornerRadius::same(7), fill, stroke, StrokeKind::Inside);
        let cy = rect.center().y;
        let mut x = rect.left() + 9.0;
        let dot_c = egui::pos2(x + 3.0, cy);
        ui.painter().circle_filled(dot_c, 4.6, style::soft(dot_color, if dark { 0.22 } else { 0.16 }));
        ui.painter().circle_filled(dot_c, 2.5, dot_color);
        x += 6.0 + 6.0;
        let nw = name_g.size().x;
        ui.painter().galley(egui::pos2(x, cy - name_g.size().y / 2.0), name_g, p.text);
        x += nw;
        if let Some((bg, bc)) = badge_g {
            x += 6.0;
            let pill_w = bg.size().x + 10.0;
            let pill = Rect::from_min_size(egui::pos2(x, cy - 8.0), vec2(pill_w, 16.0));
            let pill_fill = match badge_tint {
                Some(c) => style::soft(c, if dark { 0.18 } else { 0.13 }),
                None => style::over(p.subtle, if dark { Color32::WHITE } else { Color32::BLACK }, 0.04),
            };
            ui.painter().rect_filled(pill, CornerRadius::same(4), pill_fill);
            ui.painter().galley(pill.center() - bg.size() / 2.0, bg, bc);
            x += pill_w;
        }
        let caret_c = if resp.hovered() || active { p.text_muted } else { p.text_faint };
        ui.painter().text(egui::pos2(x + 5.0 + 4.5, cy), Align2::CENTER_CENTER, super::icons::CARET_DOWN, style::icon_font(9.0), caret_c);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Tab button inside the secondary drawer header (`Terminals`, `Agent Logs`, `Problems`).
pub fn drawer_tab(ui: &mut Ui, icon: &str, label: &str, count: Option<(usize, Color32)>, active: bool) -> Response {
    let p = style::pal(ui);
    let text_c = if active { p.text } else { p.text_muted };
    let label_g = ui.painter().layout_no_wrap(label.to_string(), style::medium(12.0), text_c);
    let badge_g = count.filter(|(n, _)| *n > 0).map(|(n, c)| (ui.painter().layout_no_wrap(n.to_string(), style::mono(10.0), c), c));
    let bw = badge_g.as_ref().map_or(0.0, |(g, _)| 6.0 + g.size().x + 8.0);
    let w = 8.0 + 13.0 + 6.0 + label_g.size().x + bw + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if active {
            ui.painter().rect(rect, CornerRadius::same(6), p.surface, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(6), p.hover);
        }
        let cy = rect.center().y;
        let mut x = rect.left() + 8.0;
        ui.painter().text(egui::pos2(x + 6.5, cy), Align2::CENTER_CENTER, icon, style::icon_font(12.5), if active { p.text } else { p.text_faint });
        x += 13.0 + 6.0;
        let lw = label_g.size().x;
        ui.painter().galley(egui::pos2(x, cy - label_g.size().y / 2.0), label_g, if active || resp.hovered() { p.text } else { p.text_muted });
        if let Some((bg, bc)) = badge_g {
            x += lw + 6.0;
            let pill = Rect::from_center_size(egui::pos2(x + (bg.size().x + 8.0) / 2.0, cy), vec2(bg.size().x + 8.0, 16.0));
            ui.painter().rect_filled(pill, CornerRadius::same(4), style::tint(bc, ui.visuals().dark_mode));
            ui.painter().galley(egui::pos2(pill.center().x - bg.size().x / 2.0, cy - bg.size().y / 2.0), bg, bc);
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

// ---------------------------------------------------------------------------------------------
// Notice: the one banner of panes, tiles and pages (Slate)
// ---------------------------------------------------------------------------------------------

/// What a notice is about: its colour and default glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// An agent asks (permission, question, plan): amber.
    Input,
    /// Something failed: red.
    Failed,
    /// A turn or a command finished: green.
    Done,
    /// A session to resume, an agent using a page: the accent.
    Info,
    /// A usage limit: orange.
    Limited,
    /// A shell ended, the page is yours: the raised surface.
    Neutral,
}

impl Tone {
    pub fn color(self, p: &style::Palette) -> Color32 {
        match self {
            Tone::Input => p.warn,
            Tone::Failed => p.err,
            Tone::Done => p.ok,
            Tone::Info => p.accent_text,
            Tone::Limited => p.rate_limited,
            Tone::Neutral => p.text_muted,
        }
    }
    pub fn glyph(self) -> &'static str {
        use super::icons as i;
        match self {
            Tone::Input => i::CHAT_CIRCLE_DOTS,
            Tone::Failed => i::X_CIRCLE,
            Tone::Done => i::CHECK_CIRCLE,
            Tone::Info => i::CLOCK_COUNTER_CLOCKWISE,
            Tone::Limited => i::HOURGLASS_MEDIUM,
            Tone::Neutral => i::POWER,
        }
    }
    fn filled(self) -> bool {
        !matches!(self, Tone::Info | Tone::Neutral)
    }
}

/// What the user did with a notice this frame.
#[derive(Clone, Copy, Debug)]
pub struct NoticeOut {
    pub primary: bool,
    pub secondary: bool,
    pub dismissed: bool,
    pub rect: Rect,
}

/// Height of a notice with a second line (title + body), and with a title alone.
pub const NOTICE_H: f32 = 48.0;
pub const NOTICE_H_SHORT: f32 = 36.0;

/// Minimum text width preserved before a Notice drops its secondary button.
pub const NOTICE_MIN_TEXT: f32 = 96.0;

/// The Notice: a glyph, a title, an optional mono second line, then up to two buttons (Secondary,
/// then Primary with its key) and a dismiss ×, on the tone's tint, `width` wide. Buttons that
/// don't fit drop out from the left (the primary stays).
#[allow(clippy::too_many_arguments)]
pub fn notice(
    ui: &mut Ui,
    width: f32,
    tone: Tone,
    glyph: Option<&str>,
    title: &str,
    body: Option<&str>,
    primary: Option<(&str, Option<&str>)>,
    secondary: Option<&str>,
    dismiss: bool,
) -> NoticeOut {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let h = if body.is_some() { NOTICE_H } else { NOTICE_H_SHORT };
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let mut out = NoticeOut { primary: false, secondary: false, dismissed: false, rect };
    if !ui.is_rect_visible(rect) {
        return out;
    }
    let c = tone.color(&p);
    let (fill, stroke) = if tone == Tone::Neutral {
        (p.surface, p.border_strong)
    } else {
        let t = style::tint(if tone == Tone::Info { p.accent } else { c }, dark);
        (t, t)
    };
    ui.painter().rect(rect, CornerRadius::same(9), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let cy = rect.center().y;
    // Right side, laid out from the right edge.
    let mut right = rect.right() - 8.0;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(egui::pos2(rect.left() + 40.0, rect.top()), egui::pos2(right, rect.bottom())))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 6.0;
    if dismiss {
        let r = icon_button_ex(&mut child, super::icons::X, crate::i18n::t("Dismiss"), false, 24.0);
        out.dismissed = r.clicked();
        right -= 24.0 + 6.0;
    }
    let min_text = NOTICE_MIN_TEXT;
    if let Some((label, keys)) = primary {
        let w = button_width(&child, None, label, keys, true);
        if right - w - (rect.left() + 40.0) > min_text * 0.75 {
            out.primary = button_keys(&mut child, Kind::Primary, None, label, keys, true).clicked();
            right -= w + 6.0;
        }
    }
    if let Some(label) = secondary {
        let w = button_width(&child, None, label, None, true);
        if right - w - (rect.left() + 40.0) > min_text {
            out.secondary = button_ex(&mut child, Kind::Secondary, None, label, true).clicked();
            right -= w + 6.0;
        }
    }
    let painter = ui.painter();
    let gfont = if tone.filled() { style::icon_fill(16.0) } else { style::icon_font(16.0) };
    painter.text(egui::pos2(rect.left() + 12.0 + 8.0, cy), Align2::CENTER_CENTER, glyph.unwrap_or(tone.glyph()), gfont, c);
    let tx = rect.left() + 38.0;
    let max_w = (right - tx - 8.0).max(20.0);
    let one_line = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(font, color));
        job.wrap = egui::text::TextWrapping { max_width: max_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        painter.layout_job(job)
    };
    let tg = one_line(title, style::medium(style::SMALL), p.text);
    if let Some(b) = body {
        let bg = one_line(b, style::mono(style::DATA), p.text_muted);
        let total = tg.size().y + 2.0 + bg.size().y;
        let top = cy - total / 2.0;
        let th = tg.size().y;
        painter.galley(egui::pos2(tx, top), tg, p.text);
        painter.galley(egui::pos2(tx, top + th + 2.0), bg, p.text_muted);
    } else {
        painter.galley(egui::pos2(tx, cy - tg.size().y / 2.0), tg, p.text);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Code panel pieces (Slate): the filter field of lists, an agent's small tile, a notice with
// any number of buttons
// ---------------------------------------------------------------------------------------------

/// The filter field over a list (Files, Changes, History): 28 high, radius 7, on the inset
/// colour with a hairline, an optional 13 px icon and Small text; ringed in the accent while it
/// has the keyboard.
pub fn filter_field(ui: &mut Ui, id: egui::Id, text: &mut String, icon: Option<&str>, hint: &str, width: f32) -> Response {
    let p = style::pal(ui);
    let (rect, outer) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if outer.clicked() {
        ui.ctx().memory_mut(|m| m.request_focus(id));
    }
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let painter = ui.painter();
    if focused {
        painter.rect_stroke(rect.expand(3.0), CornerRadius::same(10), Stroke::new(3.0, style::soft(p.accent, 0.25)), StrokeKind::Inside);
    }
    painter.rect(rect, CornerRadius::same(7), p.inset, Stroke::new(1.0, if focused { p.accent } else { p.border }), StrokeKind::Inside);
    let mut x = rect.left() + 10.0;
    if let Some(i) = icon {
        painter.text(egui::pos2(x + 6.5, rect.center().y), Align2::CENTER_CENTER, i, style::icon_font(13.0), p.text_faint);
        x += 13.0 + 8.0;
    }
    let inner = Rect::from_min_max(egui::pos2(x, rect.top() + 1.0), egui::pos2(rect.right() - 10.0, rect.bottom() - 1.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.add_sized(
        inner.size(),
        egui::TextEdit::singleline(text)
            .id(id)
            .char_limit(4_096)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(egui::FontId::proportional(style::SMALL))
            .hint_text(RichText::new(hint).color(p.text_faint))
            .vertical_align(egui::Align::Center),
    )
}

/// An agent's small tile (the Agent avatar): its mark at 68 % on a quiet fill, `rect` square
/// (16 S, 20 M, 28 L). Nothing is drawn for an agent without a mark.
pub fn paint_agent_badge(painter: &egui::Painter, rect: Rect, agent: tc_core::agent::AgentKind, p: &style::Palette) {
    if !super::agent_logo::has(agent) {
        return;
    }
    let side = rect.width();
    let radius = if side >= 26.0 { 7 } else if side >= 19.0 { 5 } else { 4 };
    painter.rect_filled(rect, CornerRadius::same(radius), p.subtle);
    let m = (side * 0.68).round();
    super::agent_logo::paint(painter, Rect::from_center_size(rect.center(), Vec2::splat(m)), agent, p.text, false);
}

/// A button of [`notice_ex`]: its label, kind and key hint.
pub struct NoticeButton<'a> {
    pub label: &'a str,
    pub kind: Kind,
    pub keys: Option<&'a str>,
}

/// The Notice ([`notice`]) with any number of buttons at its right, in the order given (the
/// last one rightmost); those that don't fit drop out from the left. Returns the button
/// clicked and the notice's rectangle.
pub fn notice_ex(ui: &mut Ui, width: f32, tone: Tone, glyph: Option<&str>, title: &str, body: Option<&str>, buttons: &[NoticeButton]) -> (Option<usize>, Rect) {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let h = if body.is_some() { NOTICE_H } else { NOTICE_H_SHORT };
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return (None, rect);
    }
    let c = tone.color(&p);
    let (fill, stroke) = if tone == Tone::Neutral {
        (p.surface, p.border_strong)
    } else {
        let t = style::tint(if tone == Tone::Info { p.accent } else { c }, dark);
        (t, t)
    };
    ui.painter().rect(rect, CornerRadius::same(9), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let cy = rect.center().y;
    let mut right = rect.right() - 8.0;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(egui::pos2(rect.left() + 40.0, rect.top()), egui::pos2(right, rect.bottom())))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 6.0;
    let mut clicked = None;
    for (i, b) in buttons.iter().enumerate().rev() {
        let w = button_width(&child, None, b.label, b.keys, true);
        let need = if i + 1 == buttons.len() { 72.0 } else { NOTICE_MIN_TEXT };
        if right - w - (rect.left() + 40.0) < need {
            break;
        }
        if button_keys(&mut child, b.kind, None, b.label, b.keys, true).clicked() {
            clicked = Some(i);
        }
        right -= w + 6.0;
    }
    let painter = ui.painter();
    let gfont = if tone.filled() { style::icon_fill(16.0) } else { style::icon_font(16.0) };
    painter.text(egui::pos2(rect.left() + 12.0 + 8.0, cy), Align2::CENTER_CENTER, glyph.unwrap_or(tone.glyph()), gfont, c);
    let tx = rect.left() + 38.0;
    let max_w = (right - tx - 8.0).max(20.0);
    let one_line = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(font, color));
        job.wrap = egui::text::TextWrapping { max_width: max_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        painter.layout_job(job)
    };
    let tg = one_line(title, style::medium(style::SMALL), p.text);
    if let Some(b) = body {
        let bg = one_line(b, style::mono(style::DATA), p.text_muted);
        let total = tg.size().y + 2.0 + bg.size().y;
        let top = cy - total / 2.0;
        let th = tg.size().y;
        painter.galley(egui::pos2(tx, top), tg, p.text);
        painter.galley(egui::pos2(tx, top + th + 2.0), bg, p.text_muted);
    } else {
        painter.galley(egui::pos2(tx, cy - tg.size().y / 2.0), tg, p.text);
    }
    (clicked, rect)
}

// ---------------------------------------------------------------------------------------------
// Resizable split dividers (horizontal & vertical, with double-click reset)
// ---------------------------------------------------------------------------------------------

const SPLIT_GRAB_HALF: f32 = 4.0;

/// Draggable vertical split divider at `x` spanning `y_range`, updating a pixel width (`lo..=hi`).
/// Double-clicking resets `*width` to `default`. Returns `(changed, drag_stopped)`.
#[allow(clippy::too_many_arguments)]
pub fn vsplit_px(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    x: f32,
    y_range: egui::Rangef,
    origin_x: f32,
    width: &mut f32,
    lo: f32,
    hi: f32,
    default: f32,
    invert: bool,
) -> (bool, bool) {
    let p = style::pal(ui);
    let hi = hi.max(lo);
    let grab = Rect::from_min_max(egui::pos2(x - SPLIT_GRAB_HALF, y_range.min), egui::pos2(x + SPLIT_GRAB_HALF, y_range.max));
    let r = ui.interact(grab, egui::Id::new(id), Sense::click_and_drag());
    let active = r.hovered() || r.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        let h = (y_range.max - y_range.min - 8.0).max(8.0);
        ui.painter().rect_filled(Rect::from_center_size(egui::pos2(x, (y_range.min + y_range.max) * 0.5), vec2(2.0, h)), CornerRadius::same(1), p.accent);
    } else {
        ui.painter().vline(x, y_range, Stroke::new(1.0, p.border));
    }
    let mut changed = false;
    if r.double_clicked() {
        *width = default.clamp(lo, hi);
        changed = true;
    } else if r.dragged()
        && let Some(pos) = r.interact_pointer_pos()
    {
        let raw = if invert { origin_x - pos.x } else { pos.x - origin_x };
        let next = raw.clamp(lo, hi).round();
        if (next - *width).abs() >= 0.5 {
            *width = next;
            changed = true;
        }
    }
    (changed, r.drag_stopped())
}

/// Draggable horizontal split divider at `y` spanning `x_range`, updating a ratio (`lo..=hi`)
/// relative to `span_top..span_bottom`. Double-clicking resets `*ratio` to `default`.
#[allow(clippy::too_many_arguments)]
pub fn hsplit_ratio(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    x_range: egui::Rangef,
    y: f32,
    span_top: f32,
    span_bottom: f32,
    ratio: &mut f32,
    lo: f32,
    hi: f32,
    default: f32,
) -> (bool, bool) {
    let p = style::pal(ui);
    let hi = hi.max(lo);
    let grab = Rect::from_min_max(egui::pos2(x_range.min, y - SPLIT_GRAB_HALF), egui::pos2(x_range.max, y + SPLIT_GRAB_HALF));
    let r = ui.interact(grab, egui::Id::new(id), Sense::click_and_drag());
    let active = r.hovered() || r.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        let w = (x_range.max - x_range.min - 8.0).max(8.0);
        ui.painter().rect_filled(Rect::from_center_size(egui::pos2((x_range.min + x_range.max) * 0.5, y), vec2(w, 2.0)), CornerRadius::same(1), p.accent);
    } else {
        ui.painter().hline(x_range, y, Stroke::new(1.0, p.border));
    }
    let mut changed = false;
    if r.double_clicked() {
        *ratio = default.clamp(lo, hi);
        changed = true;
    } else if r.dragged()
        && let Some(pos) = r.interact_pointer_pos()
    {
        let span = (span_bottom - span_top).max(1.0);
        let next = ((pos.y - span_top) / span).clamp(lo, hi);
        if (next - *ratio).abs() >= 0.002 {
            *ratio = next;
            changed = true;
        }
    }
    (changed, r.drag_stopped())
}

/// Draggable vertical split divider at `x` spanning `y_range`, updating a ratio (`lo..=hi`)
/// relative to `span_left..span_right`. Double-clicking resets `*ratio` to `default`.
#[allow(clippy::too_many_arguments)]
pub fn vsplit_ratio(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    x: f32,
    y_range: egui::Rangef,
    span_left: f32,
    span_right: f32,
    ratio: &mut f32,
    lo: f32,
    hi: f32,
    default: f32,
) -> (bool, bool) {
    let p = style::pal(ui);
    let hi = hi.max(lo);
    let grab = Rect::from_min_max(egui::pos2(x - SPLIT_GRAB_HALF, y_range.min), egui::pos2(x + SPLIT_GRAB_HALF, y_range.max));
    let r = ui.interact(grab, egui::Id::new(id), Sense::click_and_drag());
    let active = r.hovered() || r.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        let h = (y_range.max - y_range.min - 8.0).max(8.0);
        ui.painter().rect_filled(Rect::from_center_size(egui::pos2(x, (y_range.min + y_range.max) * 0.5), vec2(2.0, h)), CornerRadius::same(1), p.accent);
    } else {
        ui.painter().vline(x, y_range, Stroke::new(1.0, p.border));
    }
    let mut changed = false;
    if r.double_clicked() {
        *ratio = default.clamp(lo, hi);
        changed = true;
    } else if r.dragged()
        && let Some(pos) = r.interact_pointer_pos()
    {
        let span = (span_right - span_left).max(1.0);
        let next = ((pos.x - span_left) / span).clamp(lo, hi);
        if (next - *ratio).abs() >= 0.002 {
            *ratio = next;
            changed = true;
        }
    }
    (changed, r.drag_stopped())
}
