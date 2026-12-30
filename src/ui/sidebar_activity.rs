//! Activity shortcuts for the sidebar. A shortcut addresses a session, never
//! the position of a project in the tree. Only popup entries sort by recency.
use super::*;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Signal { Running, Unread, Waiting, Failed }

const SIGNALS: [Signal; 4] = [Signal::Running, Signal::Unread, Signal::Waiting, Signal::Failed];

impl Signal {
    pub(super) fn from_status(status: Status) -> Option<Self> {
        match status {
            Status::Running => Some(Self::Running),
            Status::Done | Status::CommandDone => Some(Self::Unread),
            Status::NeedsInput => Some(Self::Waiting),
            Status::Failed(_) => Some(Self::Failed),
            _ => None,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Running => t("Running"),
            Self::Unread => t("Unread"),
            Self::Waiting => t("Needs input"),
            Self::Failed => t("Failed"),
        }
    }

    pub(super) fn color(self, p: &style::Palette) -> egui::Color32 {
        match self {
            Self::Running => p.info,
            Self::Unread => p.ok,
            Self::Waiting => p.warn,
            Self::Failed => p.err,
        }
    }

    pub(super) fn paint(self, painter: &egui::Painter, at: egui::Pos2, p: &style::Palette, size: f32) {
        let glyph = match self {
            Self::Running => return status::paint_spinner(painter, at, size, p.info),
            Self::Unread => icons::CHECK_CIRCLE,
            Self::Waiting => icons::WARNING_CIRCLE,
            Self::Failed => icons::X_CIRCLE,
        };
        painter.text(at, Align2::CENTER_CENTER, glyph, style::icon_font(size), self.color(p));
    }

    #[cfg(debug_assertions)]
    fn key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Unread => "unread",
            Self::Waiting => "waiting",
            Self::Failed => "failed",
        }
    }
}

pub(super) fn rank(status: Status) -> u8 {
    match Signal::from_status(status) {
        Some(Signal::Waiting) => 0,
        Some(Signal::Failed) => 1,
        Some(Signal::Running) => 2,
        Some(Signal::Unread) => 3,
        None => 4,
    }
}

fn tracked(status: Status, unseen: bool, phase: Option<&str>) -> Option<Status> {
    // A worker's "done" phase persists in history. Only the tracker's unseen
    // completion is a new result. Never bring a read result back on refresh.
    match phase {
        Some("blocked" | "needs_input" | "rate_limited" | "asking_parent" | "unreported") => Some(Status::NeedsInput),
        Some("working" | "starting" | "verifying") => Some(Status::Running),
        Some("queued" | "paused" | "interrupted" | "budget" | "retrying") => None,
        Some("failed") => unseen.then_some(Status::Failed(1)),
        Some("done") if !matches!(status, Status::Done | Status::CommandDone) => None,
        _ => match status {
            Status::NeedsInput | Status::Running => Some(status),
            Status::Failed(_) | Status::Done | Status::CommandDone if unseen => Some(status),
            _ => None,
        },
    }
}

struct Entry {
    project: tc_core::ProjectId,
    tab: usize,
    pane: PaneId,
    since: Instant,
}

pub(super) fn reveal_id() -> egui::Id { egui::Id::new("sidebar-activity-reveal") }

impl App {
    pub(super) fn sidebar_status(&self, id: PaneId) -> Option<Status> {
        let pane = self.panes.get(&id)?;
        if self.native_chat_child(id) || self.browsers.contains_key(&id) { return None; }
        if self.team.model_mismatch(id) || pane.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none()) {
            return Some(Status::NeedsInput);
        }
        tracked(pane.tracker.status, pane.tracker.wants_attention(), self.team.state(id))
    }

    // The header is outside the scroll area. Folding the group only hides
    // the tree, never the shortcuts or the results behind them.
    pub(super) fn active_header(&mut self, ui: &mut Ui, area: Rect, count: usize, sc: SidebarScale, p: &style::Palette) -> f32 {
        let mut groups: [Vec<Entry>; 4] = Default::default();
        for project in &self.projects {
            for (tab, t) in project.tabs.iter().enumerate() {
                for pane in t.layout.panes() {
                    let Some(kind) = self.sidebar_status(pane).and_then(Signal::from_status) else { continue };
                    groups[kind as usize].push(Entry {
                        project: project.id, tab, pane, since: self.panes[&pane].tracker.since,
                    });
                }
            }
        }
        let width = area.width();
        let label_w = 32.0 + ui.painter().layout_no_wrap(t("Active").into(), style::medium(sc.label), p.text).size().x
            + ui.painter().layout_no_wrap(count.to_string(), style::mono(sc.data), p.text).size().x;
        let n = groups.iter().filter(|g| !g.is_empty()).count();
        let sizes = groups.each_ref().map(|g| {
            if g.is_empty() { 0.0 } else { 29.0 + ui.painter().layout_no_wrap(g.len().to_string(), style::medium(sc.label), p.text).size().x }
        });
        let need: f32 = sizes.iter().sum();
        let wrap = width < label_w + need - 4.0 * n as f32;
        let height = sc.group_h.max(26.0);
        let available = if wrap { width } else { width - label_w };
        let scale = (available / need.max(1.0)).clamp(0.0, 1.15);
        let mut x = area.right() - need * scale;
        let title = Rect::from_min_size(area.min, vec2(if wrap { width } else { x - area.left() }, height));
        let label = ui.interact(title, ui.id().with("active-projects"), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record("sidebar-group:active", title);
        paint_group_head(ui, title, t("Active"), count, self.sidebar_folded.contains("active"), label.hovered(), true, sc, p);
        if label.on_hover_text(t("Projects with running, waiting or resumable sessions")).clicked() {
            self.toggle_sidebar_group("active");
        }
        let y = if wrap { title.bottom() } else { title.top() };
        for (kind, mut items) in SIGNALS.into_iter().zip(groups) {
            let id = ui.id().with(("sidebar-activity", kind as usize));
            let popup = id.with("list");
            let open = egui::Popup::is_id_open(ui.ctx(), popup);
            if items.is_empty() {
                if open { egui::Popup::close_id(ui.ctx(), popup); }
                continue;
            }
            let rect = Rect::from_min_size(pos2(x, y), vec2(sizes[kind as usize] * scale, height));
            x = rect.right();
            let hit = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("sidebar-activity:{}", kind.key()), rect);
            let color = kind.color(p);
            if open || hit.hovered() || hit.has_focus() {
                ui.painter().rect_filled(rect.shrink2(vec2(1.0, 2.0)), 6, style::tint(color, p.is_dark()));
            }
            let painter = ui.painter_at(rect);
            let font = style::medium(sc.label.clamp(11.0, 13.0));
            let text = painter.layout_no_wrap(items.len().to_string(), font, color);
            let icon_w = (rect.width() - text.size().x - 5.0).clamp(12.0, 17.0);
            let left = rect.center().x - (icon_w + 4.0 + text.size().x) / 2.0;
            kind.paint(&painter, pos2(left + icon_w / 2.0, rect.center().y), p, icon_w);
            painter.galley(pos2(left + icon_w + 4.0, rect.center().y - text.size().y / 2.0), text, color);
            let heading = if kind == Signal::Unread { t("Unread results") } else { kind.label() };
            let tip = tf("{} · {}", &[heading, &items.len().to_string()]);
            hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &tip));
            if !open { hit.clone().on_hover_text(tip); }
            if hit.clicked() {
                if !open && items.len() == 1 {
                    egui::Popup::close_all(ui.ctx());
                    self.go_to_activity(ui, items[0].pane);
                    continue;
                }
                egui::Popup::toggle_id(ui.ctx(), popup);
            }
            let w = width.clamp(248.0, 328.0);
            let frame = egui::Frame::popup(ui.style()).inner_margin(5).corner_radius(12).fill(p.menu);
            egui::Popup::from_response(&hit).id(popup).open_memory(None)
                .anchor(Rect::from_min_size(pos2(area.left(), y), vec2(width, height)))
                .align(egui::RectAlign::BOTTOM_START).gap(4.0).width(w).frame(frame)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_width(w - 10.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    items.sort_by_key(|e| std::cmp::Reverse(e.since));
                    ui.horizontal(|ui| {
                        ui.set_height(30.0);
                        ui.add_space(6.0);
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        kind.paint(ui.painter(), r.center(), p, 17.0);
                        ui.label(egui::RichText::new(heading).strong());
                        ui.colored_label(p.text_muted, items.len().to_string());
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(306.0).auto_shrink([false, true]).show(ui, |ui| {
                        for item in &items {
                            let Some(s) = self.session_row(item.project, item.tab, item.pane) else { continue };
                            let project = self.project_label(item.project);
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
                            if !ui.is_rect_visible(r) { continue; }
                            let resp = ui.interact(r, ui.id().with(("result", item.pane)), Sense::click());
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("sidebar-result:{}", item.pane), r);
                            let painter = ui.painter_at(r);
                            if resp.hovered() || resp.has_focus() { painter.rect_filled(r, 7, p.hover); }
                            let cy = r.center().y;
                            kit::paint_agent_avatar(&painter, Rect::from_center_size(pos2(r.left()+18.0, cy), vec2(20.0, 20.0)), s.agent, p);
                            let age = short_age(item.since.elapsed().as_secs());
                            let right = r.right() - 10.0;
                            let stamp = painter.text(pos2(right, cy-9.0), Align2::RIGHT_CENTER, age, style::mono(11.0), p.text_muted);
                            sessions::clipped(&painter, r.left()+36.0, stamp.left()-8.0, cy-9.0, &project, style::semibold(13.0), p.text);
                            sessions::clipped(&painter, r.left()+36.0, right, cy+9.0, &s.title, style::medium(12.0), p.text_muted);
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(s.title).clicked() {
                                self.go_to_activity(ui, item.pane);
                                ui.close();
                            }
                        }
                    });
                    if kind == Signal::Unread {
                        ui.separator();
                        let read = kit::menu_item(ui, Some(icons::CHECKS), t("Mark all as read"), None, false);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("sidebar-mark-read", read.rect);
                        if read.clicked() {
                            self.actions.extend(items.iter().map(|e| Action::MarkSeen(e.pane)));
                            ui.close();
                        }
                    }
                });
        }
        y + height + 2.0
    }

    fn go_to_activity(&mut self, ui: &Ui, pane: PaneId) {
        // FocusPane already unfolds worktrees and session ancestors, and
        // handles keyboard focus, read-only children and the attention tracker.
        let Some(project) = self.panes.get(&pane).and_then(|x| self.root_project(x.project)) else { return };
        let key = if self.is_sidebar_active(project.id) { "active" } else { "idle" };
        self.sidebar_folded.remove(key);
        ui.data_mut(|d| d.insert_temp(reveal_id(), pane));
        self.actions.push(Action::FocusPane(pane));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unseen_completions_are_results() {
        for status in [Status::Done, Status::CommandDone] {
            for phase in [None, Some("done")] {
                assert_eq!(tracked(status, true, phase).and_then(Signal::from_status), Some(Signal::Unread));
                assert_eq!(tracked(status, false, phase), None);
            }
        }
        assert_eq!(tracked(Status::Idle, false, Some("done")), None);
        assert_eq!(tracked(Status::Running, false, Some("done")), None);
        assert_eq!(tracked(Status::Failed(7), false, None), None);
        assert_eq!(tracked(Status::NeedsInput, false, None), Some(Status::NeedsInput));
    }

    #[test]
    fn live_worker_state_overrides_stale_tracker_state() {
        for phase in ["paused", "queued", "interrupted", "budget", "retrying"] {
            assert_eq!(tracked(Status::Running, false, Some(phase)), None);
        }
        assert_eq!(tracked(Status::Done, true, Some("verifying")), Some(Status::Running));
        assert_eq!(tracked(Status::Running, false, Some("asking_parent")), Some(Status::NeedsInput));
        let order = [Status::NeedsInput, Status::Failed(1), Status::Running, Status::Done, Status::Idle];
        assert!(order.windows(2).all(|pair| rank(pair[0]) < rank(pair[1])));
    }
}
