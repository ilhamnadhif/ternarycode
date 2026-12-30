// Session relationships never change the order of actual tabs.
use super::*;

type Leaf = (usize, PaneId, bool);

#[derive(Clone, Debug, Default)]
pub(super) struct TreePath {
    // A true bit continues that ancestor's rail past this row. Bound the visual
    // indentation even for deeply nested conversation forks.
    rails: Vec<bool>,
}

impl TreePath {
    pub(super) fn child(&self, last: bool) -> Self {
        let mut rails = self.rails.clone();
        // Keep the project rail intact when flattening deeply nested sessions.
        if rails.len() == 4 { rails.remove(1); }
        rails.push(!last);
        Self { rails }
    }
}

impl App {
    pub(super) fn session_ancestor_of_current(&self, id: PaneId) -> bool {
        let mut cursor = self.current_pane();
        while let Some(parent) = cursor.and_then(|pane| self.session_parent(pane)) {
            if parent == id { return true; }
            cursor = Some(parent);
        }
        false
    }

    pub(super) fn session_lines(&self, lines: &mut Vec<Line>, project: tc_core::ProjectId,
        rows: Vec<Leaf>, parent: &TreePath, followed_by_worktrees: bool)
    {
        let ids: HashSet<_> = rows.iter().map(|r| r.1).collect();
        let mut children: HashMap<PaneId, Vec<Leaf>> = HashMap::new();
        let mut roots = Vec::new();
        for row in rows {
            if let Some(parent) = self.session_parent(row.1).filter(|id| ids.contains(id)) {
                children.entry(parent).or_default().push(row);
            } else {
                roots.push(row);
            }
        }
        // Sort only the sidebar roots. A shell that owns workers stays with the sessions.
        roots.sort_by_key(|&(_, id, _)| self.session_role(id) == Role::Terminal && !children.contains_key(&id));
        let mut stack = Vec::new();
        for (i, &row) in roots.iter().enumerate().rev() {
            stack.push((row, parent.child(i + 1 == roots.len() && !followed_by_worktrees)));
        }
        while let Some(((tab, pane, first_in_tab), path)) = stack.pop() {
            let nested = children.remove(&pane).unwrap_or_default();
            let expandable = !nested.is_empty();
            lines.push(Line::Session { project, tab, pane, first_in_tab, path: path.clone(), expandable, single_worker: false });
            if !expandable || self.sidebar_folded.contains(&format!("session:{pane}")) { continue; }
            for (i, &row) in nested.iter().enumerate().rev() {
                stack.push((row, path.child(i+1 == nested.len())));
            }
        }
    }
}

/// The same icon column anchors a parent and its children's rail. Keep the
/// pitch constant for every row, even when a nested branch needs to truncate.
#[derive(Clone, Copy)]
pub(super) struct Columns {
    pub slot: f32,
    pub pad: f32,
    pub icon: f32,
    pub gap: f32,
    pub title: f32,
    pub data: f32,
    pub wide: bool,
    project_pitch: f32,
    pitch: f32,
}

impl Columns {
    pub fn new(width: f32, sc: SidebarScale) -> Self {
        let wide = width >= 264.0;
        // Borrow a point from each outer edge on narrow rows for the status icon.
        let (pad, gap) = if wide { (9.0, 9.0) } else if width >= 208.0 { (7.0, 8.0) } else { (4.0, 7.0) };
        let icon = if wide { sc.icon } else { (sc.icon - 1.0).max(14.0) };
        let slot = if wide { 18.0 } else { 16.0 };
        let project_pitch = if width < 208.0 { 12.0 } else { slot };
        let pitch = (pad + icon / 2.0 + 10.0).min(((width - slot - project_pitch - 88.0) / 3.0).max(10.0));
        Self {
            slot, pad, icon, pitch, project_pitch, wide, gap,
            title: if wide { sc.small } else { (sc.small - 1.0).max(11.0) },
            data: (sc.data - 1.0).clamp(10.0, 13.0),
        }
    }

    pub fn root(self, rect: Rect) -> Rect {
        Rect::from_min_max(rect.min + vec2(self.slot, 0.0), rect.max)
    }

    pub fn avatar(self, body: Rect) -> Rect {
        Rect::from_center_size(body.left_center() + vec2(self.pad+self.icon/2.0, 0.0), vec2(self.icon, self.icon))
    }

    pub fn project_rail(self, rect: Rect) -> f32 {
        rect.left() + self.slot / 2.0
    }

    pub fn guides(self, ui: &Ui, rect: Rect, path: &TreePath, p: &style::Palette) -> Rect {
        let mut body = self.root(rect);
        let painter = ui.painter();
        let offset = (self.pad + self.icon/2.0).min(self.pitch - 9.0);
        for (depth, &continues) in path.rails.iter().enumerate() {
            // The outer rail starts at the project caret. Inner rails follow avatars.
            let x = if depth == 0 { self.project_rail(rect) } else { body.left() + offset };
            body.min.x += if depth == 0 { self.project_pitch } else { self.pitch };
            if depth + 1 == path.rails.len() {
                paint_tree_elbow(painter, rect, x, body.left()-3.0, !continues, p.border_strong);
            } else if continues {
                painter.vline(x, (rect.top()-1.0)..=(rect.bottom()+1.0), Stroke::new(1.0, p.border_strong));
            }
        }
        body
    }
}

pub(super) fn fold_button(ui: &Ui, rect: Rect, id: egui::Id, open: bool, selected: bool, p: &style::Palette) -> egui::Response {
    let hit = ui.interact(rect, id, Sense::click());
    let caret = if open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
    let ink = if selected { p.accent_text } else if hit.hovered() { p.text } else { p.text_muted };
    let back = Rect::from_center_size(rect.center(), vec2(16.0, 17.0));
    // The hover tint is translucent. Mask the rail under the caret first.
    ui.painter().rect_filled(back, 4, p.chrome);
    if hit.hovered() { ui.painter().rect_filled(back, 4, p.hover); }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, caret, style::icon_font(12.0), ink);
    hit.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if open { t("Collapse sessions") } else { t("Expand sessions") })
}

pub(super) fn clipped(painter: &egui::Painter, left: f32, right: f32, cy: f32, text: &str,
    font: egui::FontId, color: egui::Color32)
{
    if right <= left { return; }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(right - left);
    let g = painter.layout_job(job);
    painter.galley(pos2(left, cy - g.size().y / 2.0), g, color);
}

/// Keep the checkout visible without repeating its generated branch name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CheckoutMark {
    Clean,
    Changed(usize),
    Ahead(usize),
    Merged,
}

impl CheckoutMark {
    pub(super) fn from_git(git: Option<&crate::project::GitInfo>) -> Self {
        match git {
            Some(g) if g.changed > 0 => Self::Changed(g.changed),
            Some(g) if g.merged => Self::Merged,
            Some(g) if g.ahead > 0 => Self::Ahead(g.ahead),
            _ => Self::Clean,
        }
    }

    fn paint(self, painter: &egui::Painter, body: Rect, space: f32, cols: Columns, p: &style::Palette) -> f32 {
        let (label, ink) = match self {
            Self::Changed(n) => (tf("{} chg", &[&n.to_string()]), p.accent_text),
            Self::Ahead(n) => (format!("↑{n}"), p.text_muted),
            Self::Merged => (t("merged").to_owned(), p.ok),
            Self::Clean => (String::new(), p.text_muted),
        };
        let g = painter.layout_no_wrap(label, style::mono(cols.data), ink);
        let show = g.size().x > 0.0 && space >= g.size().x + 92.0;
        let width = if show { 23.0 + g.size().x } else { 14.0 };
        let at = pos2(body.right() - cols.pad - width, body.center().y);
        painter.text(at + vec2(7.0, 0.0), Align2::CENTER_CENTER, icons::GIT_FORK, style::icon_font(14.0), ink);
        if show {
            painter.galley(at + vec2(19.0, -g.size().y / 2.0), g, ink);
        }
        width + 6.0
    }
}

pub(super) fn paint_session_row(ui: &Ui, body: Rect, s: &SessionRow, hover: bool, detail: bool,
    cols: Columns, p: &style::Palette)
{
    let painter = ui.painter_at(body);
    if s.on {
        selected_row(&painter, body, 8, p, ui.visuals().dark_mode);
        painter.rect_stroke(body, 8, Stroke::new(1.0, style::soft(p.accent_text, 0.13)), StrokeKind::Inside);
    } else if hover {
        painter.rect_filled(body, 8, p.hover);
    }
    if hover { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    let cy = body.center().y;
    let av = cols.avatar(body);
    kit::paint_agent_avatar(&painter, av.expand(1.0), s.agent, p);
    let x = av.right()+cols.gap;
    let mut right = body.right()-cols.pad;
    if let Some(mark) = s.checkout {
        right -= mark.paint(&painter, body, right - x, cols, p);
    }
    let terminal = s.role == Role::Terminal;
    let signal = s.status.and_then(Signal::from_status);
    let notice = s.compact_notice.map(|short| if detail { s.meta.as_str() } else { short });
    let label = notice.or_else(|| signal.map(Signal::label));
    let accent = if s.limited { p.rate_limited } else { signal.map_or(p.text_muted, |kind| kind.color(p)) };
    let meta = if terminal { s.meta.as_str() }
        else { s.account.as_deref().unwrap_or(if notice.is_some() { "" } else { &s.meta }) };
    let ink = if meta.starts_with(':') && terminal { p.ok }
        else if s.on || detail { p.text_muted } else { p.text_faint };
    let mut title_y = cy;
    if detail && (!meta.is_empty() || label.is_some()) {
        let dy = (cols.title + 3.0) * 0.5;
        title_y -= dy;
        let at = cy + dy;
        let font = style::mono(cols.data);
        if let Some(label) = label {
            // Reserve the status before truncating a long account. No badge over the logo.
            let tag = style::medium(cols.data + 0.5);
            let w = painter.layout_no_wrap(label.into(), tag.clone(), accent).size().x;
            let mut start = x;
            if !meta.is_empty() && right - x >= w + 39.0 {
                let available = (right - x - w - 15.0).max(0.0);
                let name = painter.layout_no_wrap(meta.into(), font.clone(), ink);
                let end = x + name.size().x.min(available);
                clipped(&painter, x, end, at, meta, font, ink);
                painter.circle_filled(pos2(end+7.0, at), 1.1, p.text_faint);
                start = end + 15.0;
            }
            clipped(&painter, start, right, at, label, tag, accent);
        } else {
            clipped(&painter, x, right, at, meta, font, ink);
        }
    } else {
        // Compact mode and terminals retain a single line, with a separate
        // status slot when there isn't enough room for the label.
        if let Some(kind) = signal {
            kind.paint(&painter, pos2(right-7.0, cy), p, 14.0);
            right -= 20.0;
        }
        let text = notice.unwrap_or(meta);
        if !text.is_empty() && (terminal || cols.wide || notice.is_some()) {
            let font = style::mono(cols.data);
            let available = right-x;
            let max = (available*0.4).min(available-62.0);
            if max >= 29.0 {
                let color = if notice.is_some() { accent } else { ink };
                let w = painter.layout_no_wrap(text.to_owned(), font.clone(), color).size().x.min(max);
                clipped(&painter, right-w, right, cy, text, font, color);
                right -= w+6.0;
            }
        }
    }
    let ink = if s.on || hover { p.text } else if terminal { p.text_muted } else { style::over(p.text, p.text_muted, 0.25) };
    let font = if terminal { style::mono(cols.title-0.5) } else { style::medium(cols.title) };
    clipped(&painter, x, right, title_y, &s.title, font, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_keeps_local_changes_visible_after_merge() {
        let mut git = crate::project::GitInfo::default();
        assert_eq!(CheckoutMark::from_git(Some(&git)), CheckoutMark::Clean);
        git.ahead = 2;
        assert_eq!(CheckoutMark::from_git(Some(&git)), CheckoutMark::Ahead(2));
        git.merged = true;
        assert_eq!(CheckoutMark::from_git(Some(&git)), CheckoutMark::Merged);
        git.changed = 1;
        assert_eq!(CheckoutMark::from_git(Some(&git)), CheckoutMark::Changed(1));
    }

    #[test]
    fn guides_follow_siblings_and_cap_deep_branch_indentation() {
        let root = TreePath::default();
        let first = root.child(false);
        assert_eq!(first.child(true).rails, [true, false]);
        assert_eq!(root.child(true).child(false).rails, [false, true]);
        let deep = first.child(true).child(false).child(true);
        assert_eq!(deep.rails, [true, false, true, false]);
        assert_eq!(deep.child(true).rails, [true, true, false, false]);
        assert_eq!(root.child(true).child(false).child(true).child(true).child(true).rails, [false; 4]);
    }

    #[test]
    fn nested_sessions_keep_space_for_status_and_title() {
        for font in [11.0, 14.0, 18.0] {
            for width in [160.0, 228.0, 248.0, 314.0, 520.0] {
                let row = width - 2.0*PAD;
                let cols = Columns::new(row, SidebarScale::of(font));
                assert!(cols.gap >= 7.0);
                let remaining = row - cols.slot - cols.project_pitch - 3.0*cols.pitch - cols.icon - cols.gap - 2.0*cols.pad;
                assert!(remaining >= 50.0, "font={font} width={width} remaining={remaining}");
                if width >= 228.0 {
                    assert!(cols.pitch >= cols.pad + cols.icon/2.0 + 9.0);
                }
            }
        }
    }
}
