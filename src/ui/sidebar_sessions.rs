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
            let sub = self.subagent_summary(pane);
            let expandable = !nested.is_empty() || sub.is_some();
            lines.push(Line::Session { project, tab, pane, first_in_tab, path: path.clone(), expandable });
            if !expandable || self.sidebar_folded.contains(&format!("session:{pane}")) { continue; }
            if let Some((done, total)) = sub {
                lines.push(Line::Subagents { parent: pane, path: path.child(nested.is_empty()), done, total });
            }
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
        let pad = if wide { 9.0 } else if width >= 208.0 { 7.0 } else { 5.0 };
        let icon = if wide { sc.icon } else { (sc.icon - 1.0).max(14.0) };
        let slot = if wide { 18.0 } else { 16.0 };
        let project_pitch = if width < 208.0 { 12.0 } else { slot };
        let pitch = (pad + icon / 2.0 + 10.0).min(((width - slot - project_pitch - 88.0) / 3.0).max(10.0));
        Self {
            slot, pad, icon, pitch, project_pitch, wide, gap: pad,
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

    pub fn divider(self, ui: &Ui, gap: Rect, p: &style::Palette) {
        ui.painter().vline(self.project_rail(gap), (gap.top()-1.0)..=(gap.bottom()+1.0), Stroke::new(1.0, p.border_strong));
        ui.painter().hline(gap.left()+self.project_pitch+self.slot..=gap.right()-6.0, gap.center().y, Stroke::new(1.0, p.border));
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

fn clipped(painter: &egui::Painter, left: f32, right: f32, cy: f32, text: &str,
    font: egui::FontId, color: egui::Color32)
{
    if right <= left { return; }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(right - left);
    let g = painter.layout_job(job);
    painter.galley(pos2(left, cy - g.size().y / 2.0), g, color);
}

/// Keep the title readable before adding text to an icon. Worktrees already
/// have a dedicated folder icon on the left.
pub(super) fn role_badge(painter: &egui::Painter, area: Rect, role: Role, detail: bool,
    cols: Columns, p: &style::Palette) -> f32
{
    let label = match role {
        Role::Session => t("Main"),
        Role::Child => t("Child"),
        Role::Branch => t("Branch"),
        Role::Worktree => t("Worktree"),
        _ => return area.right(),
    };
    let tree = role == Role::Worktree;
    let color = if tree { p.text_muted } else { role.color(p) };
    let size = (cols.data - 0.5).max(10.0);
    let cy = area.center().y;
    if detail || tree {
        let g = painter.layout_no_wrap(label.into(), style::medium(size), color);
        let plain = g.size().x + 11.0;
        let with_icon = !tree && cols.wide && area.width() - plain - 16.0 >= 72.0;
        let w = plain + if with_icon { 16.0 } else { 0.0 };
        if area.width() - w >= 53.0 {
            let x = area.right() - w;
            let pill = Rect::from_center_size(pos2(x+w/2.0, cy), vec2(w, size+8.5));
            painter.rect_filled(pill, 5, style::soft(color, 0.10));
            if with_icon {
                painter.text(pos2(x+11.5, cy), Align2::CENTER_CENTER, role.icon(), style::icon_font(12.0), color);
            }
            painter.galley(pos2(area.right()-5.5-g.size().x, cy-g.size().y/2.0), g, color);
            return x-6.0;
        }
    }
    if tree { return area.right(); }
    painter.text(area.right_center()-vec2(7.5,0.0), Align2::CENTER_CENTER, role.icon(), style::icon_font(15.0), color);
    area.right()-21.0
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
    let terminal = s.role == Role::Terminal;
    if terminal {
        if let Some(st) = s.status {
            status::paint_glyph(&painter, pos2(right-6.0, cy), st, p, 12.0);
            right -= 17.0;
        }
    } else {
        let at = av.right_bottom() - vec2(1.0, 1.0);
        if s.manual || s.status.is_some() || s.limited {
            let color = if s.limited { p.rate_limited } else if s.manual { p.accent_text }
                else if s.status == Some(Status::Running) { p.ok }
                else { status::color(s.status.unwrap_or(Status::Idle), p) };
            let glyph = match s.status {
                _ if s.limited => Some(icons::HOURGLASS_MEDIUM),
                Some(Status::NeedsInput | Status::Failed(_)) => Some(icons::WARNING),
                _ if s.manual => Some(icons::HAND),
                Some(Status::Done | Status::CommandDone) => Some(icons::CHECK),
                _ => None,
            };
            if let Some(icon) = glyph {
                painter.circle_filled(at, 6.5, p.chrome);
                painter.text(at, Align2::CENTER_CENTER, icon, style::icon_font(11.0), color);
            } else {
                painter.circle_filled(at, 4.5, p.chrome);
                painter.circle_filled(at, 3.0, color);
            }
        }
        let area = Rect::from_min_max(pos2(x, body.top()), pos2(right, body.bottom()));
        right = role_badge(&painter, area, s.role, detail, cols, p);
    }

    let meta = match s.compact_notice {
        Some(short) if !detail => short,
        Some(_) => &s.meta,
        None if terminal => &s.meta,
        None => s.account.as_deref().unwrap_or(&s.meta),
    };
    let ink = if s.limited { p.rate_limited } else if s.compact_notice.is_some() && !s.manual { p.warn }
        else if s.meta.starts_with(':') && terminal { p.ok } else if s.on { p.text_muted } else { p.text_faint };
    let mut title_y = cy;
    if !meta.is_empty() {
        if detail {
            let dy = (cols.title + 3.0) * 0.5;
            title_y -= dy;
            clipped(&painter, x, right, cy+dy, meta, style::mono(cols.data), ink);
        } else if terminal || cols.wide || s.compact_notice.is_some() {
            let font = style::mono(cols.data);
            let available = right-x;
            let max = (available*0.4).min(available-62.0);
            if max >= 29.0 {
                let w = painter.layout_no_wrap(meta.to_owned(), font.clone(), ink).size().x.min(max);
                clipped(&painter, right-w, right, cy, meta, font, ink);
                right -= w+6.0;
            }
        }
    }
    let ink = if s.on || hover { p.text } else if terminal { p.text_muted } else { style::over(p.text, p.text_muted, 0.25) };
    let font = if terminal { style::mono(cols.title-0.5) } else { style::medium(cols.title) };
    clipped(&painter, x, right, title_y, &s.title, font, ink);
}

pub(super) fn paint_subagents(ui: &Ui, body: Rect, hover: bool, done: usize, total: usize, cols: Columns, p: &style::Palette) {
    let painter = ui.painter_at(body);
    if hover { painter.rect_filled(body, 7, p.hover); }
    let color = Role::Subagent.color(p);
    let av = cols.avatar(body);
    let cy = av.center().y;
    painter.text(av.center(), Align2::CENTER_CENTER, icons::SPARKLE, style::icon_font(cols.icon), color);
    let x = av.right()+cols.gap;
    let count = painter.text(body.right_center()-vec2(cols.pad,0.0), Align2::RIGHT_CENTER,
        format!("{done}/{total}"), style::mono(cols.data), p.text_muted);
    let mut end = count.left()-7.0;
    let w = if cols.wide { 32.0 } else { 22.0 };
    if end-x >= w + cols.title*6.0 {
        let mut track = Rect::from_min_size(pos2(end-w,cy-2.0),vec2(w,4.0));
        painter.rect_filled(track, 2, style::soft(color, 0.2));
        if done > 0 {
            track.max.x = track.min.x + w * done as f32 / total as f32;
            painter.rect_filled(track, 2, color);
        }
        end -= w+7.0;
    }
    let label = if total == 1 { t("Subagent") } else { t("Subagents") };
    clipped(&painter, x, end, cy, label, style::medium(cols.title), color);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn nested_sessions_keep_space_for_icon_title_and_type() {
        for font in [11.0, 14.0, 18.0] {
            for width in [160.0, 228.0, 248.0, 314.0, 520.0] {
                let row = width - 2.0*PAD;
                let cols = Columns::new(row, SidebarScale::of(font));
                let remaining = row - cols.slot - cols.project_pitch - 3.0*cols.pitch - cols.icon - cols.gap - 2.0*cols.pad;
                assert!(remaining >= 50.0, "font={font} width={width} remaining={remaining}");
                if width >= 228.0 {
                    assert!(cols.pitch >= cols.pad + cols.icon/2.0 + 9.0);
                }
            }
        }
    }
}
