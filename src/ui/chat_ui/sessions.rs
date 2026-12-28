use crate::ui::kit;
use std::collections::HashSet;
use tc_core::status::Status;
use crate::profiles::ProjectSessionItem;
use super::*;
use crate::ui::session_tree::Role;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Current, Running, Waiting, Open, History }

fn state(current: PaneId, target: Option<PaneId>, status: Status) -> State {
    match target {
        None => State::History,
        Some(id) if id == current => State::Current,
        Some(_) => match status {
            Status::Running => State::Running,
            Status::NeedsInput => State::Waiting,
            _ => State::Open,
        },
    }
}

fn matches(row: &ProjectSessionItem, role: Option<Role>, query: &str) -> bool {
    if query.is_empty() { return true; }
    let text = format!("{} {} {} {} {}", role.map_or("", Role::label), row.title, row.agent.label(), row.profile_id.as_deref().unwrap_or_default(), row.id).to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

fn order_sessions(rows: &mut Vec<ProjectSessionItem>, pane: PaneId) {
    // Live rows are stamped at collection time, not at last activity. Use
    // their stable pane IDs so timestamp ties cannot move a row under a click.
    rows.sort_by(|a, b| match (a.live_pane, b.live_pane) {
        (Some(x), Some(y)) => (x != pane).cmp(&(y != pane)).then_with(|| y.cmp(&x)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.updated.cmp(&a.updated)
            .then_with(|| a.agent.cmp(&b.agent)).then_with(|| a.id.cmp(&b.id)),
    });
    // Session IDs are provider-specific. A copied rollout can occur under several accounts.
    let mut seen = HashSet::new();
    rows.retain(|s| seen.insert((s.agent, s.id.clone())));
}

// Use the same identity for the keyboard cursor and the pointer. A live
// chat may receive its provider session ID after the menu has opened.
fn row_id(pane: PaneId, row: &ProjectSessionItem) -> Id {
    let list = Id::new(("chat-session-row", pane));
    match row.live_pane {
        Some(target) => list.with(("live", target)),
        None => list.with(("history", row.agent, &row.id)),
    }
}

// Project and provider scans finish independently. Keep the first displayed
// order until the next open, including while filtering. New results follow
// existing entries. Removed sessions are never retained as clickable rows.
fn pin_history(rows: &mut [ProjectSessionItem], pane: PaneId, order: &mut std::collections::HashMap<Id, usize>) {
    let start = rows.partition_point(|row| row.live_pane.is_some());
    let history = &mut rows[start..];
    if !order.is_empty() {
        history.sort_by_cached_key(|row| order.get(&row_id(pane, row)).copied().unwrap_or(usize::MAX));
    }
    order.clear();
    order.extend(history.iter().enumerate().map(|(ix, row)| (row_id(pane, row), ix)));
}

impl App {
    // Project history includes other accounts. Keep the deeper folder scan for the active driver.
    fn chat_session_rows(&self, pane: PaneId) -> Vec<ProjectSessionItem> {
        let (Some(source), Some(chat)) = (self.panes.get(&pane), self.chats.get(&pane)) else { return Vec::new() };
        let mut rows = self.merged_project_sessions(source.project);
        rows.retain(|s| tc_chat::interactive(s.agent));
        for row in &mut rows {
            if let Some(id) = row.live_pane && self.pane_mode(id) == PaneMode::Chat
                && let Some(c) = self.chats.get(&id)
            {
                row.agent = c.agent;
                if let Some(sid) = &c.session_id { row.id.clone_from(sid); }
                if row.title == row.agent.label() || row.title.is_empty() {
                    let title = c.items.iter().find_map(|item| match item {
                        ChatItem::User { text, .. } => text.lines().next(),
                        _ => None,
                    });
                    row.title = title.filter(|s| !s.is_empty()).unwrap_or(t("New chat")).to_owned();
                }
                row.status = match c.turn_state {
                    TurnState::Running => Status::Running,
                    TurnState::WaitingApproval | TurnState::WaitingQuestion => Status::NeedsInput,
                    _ => Status::Idle,
                };
            }
        }
        let hidden: HashSet<_> = self.chats.iter().filter(|(id, c)| self.team.inline(**id) && c.agent == chat.agent)
            .filter_map(|(_, c)| c.session_id.as_deref()).collect();
        rows.extend(chat.recent_sessions.iter().filter(|s| !hidden.contains(s.id.as_str())).map(|s| ProjectSessionItem {
            agent: chat.agent, id: s.id.clone(), title: s.title.clone(),
            profile_id: source.active_profile.clone(), updated: s.updated,
            live_pane: None, branch: s.branch.clone(), status: Status::Idle,
        }));
        order_sessions(&mut rows, pane);
        rows
    }

    pub(super) fn chat_sessions_popup(&mut self, ctx: &egui::Context, pane: PaneId, p: &style::Palette) -> bool {
        let Some(project) = self.panes.get(&pane).map(|pn| pn.project) else { return true };
        let mut rows = self.chat_session_rows(pane);
        let can_branch = self.can_branch_chat(pane);
        let mut branch = false;
        let roles: std::collections::HashMap<_, _> = rows.iter().filter_map(|row| row.live_pane)
            .map(|id| (id, self.session_role(id))).collect();
        let role = |row: &ProjectSessionItem| row.live_pane.and_then(|id| roles.get(&id).copied());
        let Some(c) = self.chats.get_mut(&pane) else { return true };
        let Some(anchor) = c.session_anchor_rect else { return true };
        pin_history(&mut rows, pane, &mut c.session_order);
        let loading = c.sessions_loading || self.sessions_running.contains(&project);
        let screen = ctx.content_rect();
        let width = (screen.width() - 34.0).clamp(180.0, 342.0);
        let pos = anchor.left_bottom() + vec2(0.0, 12.0);
        let max_h = (screen.bottom() - pos.y - 148.0).clamp(90.0, 348.0);
        let mut selected = None;
        let popup = egui::Area::new(Id::new(("chat-pop-sessions", pane)))
            .order(Order::Foreground).fixed_pos(pos).movable(false).show(ctx, |ui| {
                popover_frame(p).show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if can_branch {
                        let (r,_) = ui.allocate_exact_size(vec2(width,32.0),Sense::hover());
                        branch = composer::button(ui,pane,"chat-branch",r,false).clicked();
                        ui.painter().text(r.left_center()+vec2(17.0,0.0),Align2::CENTER_CENTER,icons::GIT_BRANCH,style::icon_font(16.0),p.text_muted);
                        ui.painter().text(r.left_center()+vec2(35.0,0.0),Align2::LEFT_CENTER,t("New branch session"),style::medium(13.0),p.text);
                    }
                    let has_notices = c.agents.earlier_notices().next().is_some();
                    if has_notices {
                        // Notices without a reliable turn stay out of the conversation.
                        egui::CollapsingHeader::new(t("Earlier notices")).id_salt(("notices",pane)).show(ui, |ui| {
                            ScrollArea::vertical().id_salt(("notice-history",pane)).max_height(max_h * 0.5).show(ui, |ui| {
                                for text in c.agents.earlier_notices().rev() {
                                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.text_muted)).wrap());
                                    ui.add_space(5.0);
                                }
                            });
                        });
                    }
                    if can_branch || has_notices { ui.separator(); }
                    let search_id = Id::new(("chat-session-search", pane));
                    let opening = std::mem::take(&mut c.focus_session_filter);
                    if opening {
                        ctx.memory_mut(|m| m.request_focus(search_id));
                    }
                    let mut enter = false;
                    let mut step = 0;
                    if ctx.memory(|m| m.has_focus(search_id)) {
                        ctx.input_mut(|i| {
                            enter = i.consume_key(egui::Modifiers::NONE, Key::Enter);
                            step = i32::from(i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
                                - i32::from(i.consume_key(egui::Modifiers::NONE, Key::ArrowUp));
                        });
                    }
                    let search_changed = ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(icons::MAGNIFYING_GLASS).font(style::icon_font(16.0)).color(p.text_muted));
                        let search = ui.add(TextEdit::singleline(&mut c.session_filter).id(search_id)
                            .frame(egui::Frame::NONE).desired_width(width - 42.0)
                            .font(FontId::proportional(13.0)).hint_text(t("Search sessions…")));
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-session-search", search.rect);
                        search.changed()
                    }).inner;
                    if search_changed { c.session_cursor = None; }
                    ui.separator();
                    let query = c.session_filter.to_lowercase();
                    let filtered: Vec<_> = rows.iter().filter(|row| matches(row, role(row), &query)).collect();
                    if filtered.is_empty() {
                        ui.label(RichText::new(if loading { t("Loading recent sessions…") } else { t("No matching sessions") }).color(p.text_muted));
                        return;
                    }
                    let previous = c.session_cursor.and_then(|id| filtered.iter().position(|row| row_id(pane, row) == id));
                    // Never submit an unrelated fallback if the selected session just disappeared.
                    if c.session_cursor.is_some() && previous.is_none() { enter = false; }
                    let cursor = (previous.unwrap_or(0) as i32 + step).rem_euclid(filtered.len() as i32) as usize;
                    c.session_cursor = Some(row_id(pane, filtered[cursor]));
                    let pointer_moved = step == 0 && !enter && !search_changed
                        && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                    // Area remembers the previous frame's height. Reserve whole rows
                    // even after a one-result search or a late history refresh.
                    const ROW: f32 = 48.0;
                    let gap = ui.spacing().item_spacing.y;
                    let capacity = ((max_h + gap) / (ROW + gap)).floor() as usize;
                    let height = (ROW + gap) * filtered.len().min(capacity.max(1)) as f32 - gap;
                    let mut scroll = ScrollArea::vertical().id_salt(("chat-sessions-scroll", pane))
                        .min_scrolled_height(height).max_height(height).auto_shrink([false, false]);
                    if opening || search_changed || previous.is_none() { scroll = scroll.vertical_scroll_offset(0.0); }
                    scroll.show(ui, |ui| {
                        for (ix, row) in filtered.iter().enumerate() {
                            let id = row_id(pane, row);
                            let (_, r) = ui.allocate_space(vec2(ui.available_width(), ROW));
                            let response = ui.interact(r, id, Sense::click());
                            let status = state(pane, row.live_pane, row.status);
                            if step != 0 && ix == cursor { response.scroll_to_me(None); }
                            if !ui.is_rect_visible(r) { continue; }
                            #[cfg(debug_assertions)]
                            {
                                if let Some(target) = row.live_pane {
                                    crate::devtest::record(format!("chat-sess-pane-{target}"), r.intersect(ui.clip_rect()));
                                }
                                crate::devtest::record(format!("chat-sess-item-{ix}"), r.intersect(ui.clip_rect()));
                                crate::devtest::record(format!("chat-sess-{status:?}-{ix}"), r.intersect(ui.clip_rect()));
                            }
                            let painter = ui.painter_at(r);
                            if pointer_moved && response.hovered() && ix != cursor {
                                c.session_cursor = Some(id);
                                ctx.request_repaint();
                            }
                            if ix == cursor { painter.rect_filled(r, 8, p.hover); }
                            let (label, color) = match status {
                                State::Current => (t("Current").to_string(), p.accent_text),
                                State::Running => (t("Running").to_string(), p.ok),
                                State::Waiting => (t("Needs input").to_string(), p.warn),
                                State::Open => (t("Open").to_string(), p.text_muted),
                                State::History => (format_relative_age(row.updated), p.text_faint),
                            };
                            let right = painter.text(r.right_center()-vec2(10.0,0.0), Align2::RIGHT_CENTER, label, style::medium(11.0), color);
                            let mark = if status == State::Current { Some(icons::CHECK) }
                                else if status == State::Open { Some(icons::ARROW_SQUARE_OUT) } else { None };
                            if let Some(icon) = mark {
                                painter.text(right.left_center()-vec2(10.0,0.0), Align2::CENTER_CENTER, icon, style::icon_font(12.0), color);
                            } else if status == State::Running {
                                painter.circle_filled(right.left_center()-vec2(8.0,0.0), 3.0, color);
                            }
                            let avatar = (role(row) != Some(Role::Terminal)).then_some(row.agent);
                            kit::paint_agent_avatar(&painter, Rect::from_center_size(r.left_center()+vec2(19.0,0.0),vec2(19.0,19.0)),avatar,p);
                            let x = r.left()+37.0;
                            let available = (right.left()-x-28.0).max(1.0);
                            let mut subtitle = match &row.profile_id {
                                Some(id) => format!("{} · {id}", row.agent.label()),
                                None => row.agent.label().to_string(),
                            };
                            let mut ink = p.text_muted;
                            if let Some(kind @ (Role::Child | Role::Branch)) = role(row) {
                                subtitle = format!("{} · {subtitle}", kind.label());
                                ink = kind.color(p);
                            }
                            for (text, offset, font, color) in [
                                (row.title.as_str(), -9.0, style::medium(13.0), p.text),
                                (&subtitle, 9.0, FontId::proportional(11.0), ink),
                            ] {
                                truncated_label(&painter, pos2(x,r.center().y+offset), available, text, font, color);
                            }
                            if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&row.title).clicked() {
                                selected = Some(*row);
                            }
                        }
                    });
                    if enter { selected = Some(filtered[cursor]); }
                });
            });
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-pop-sessions", popup.response.rect);
        if branch { self.actions.push(Action::ChatBranch(pane)); return true; }
        if let Some(row) = selected {
            // Focusing a live pane must never cause an account transfer, even across Codex profiles.
            match row.live_pane {
                Some(id) if id == pane => c.focus_composer = true,
                Some(id) => self.actions.push(Action::FocusPane(id)),
                None => self.actions.push(Action::ResumeProjectSession {
                    project, agent: row.agent, session_id: row.id.clone(), profile_id: row.profile_id.clone(),
                }),
            }
            return true;
        }
        clicked_outside(ctx, popup.response.rect, anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_then_newest_open_then_recent_history_even_when_clocks_tie() {
        let row = |id: &str, live_pane, seconds| ProjectSessionItem {
            id: id.into(), title: "New chat".into(), agent: AgentKind::Codex,
            profile_id: None, status: Status::Idle, branch: None, live_pane,
            updated: std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds),
        };
        let mut rows = vec![row("old", None, 1), row("a", Some(3), 10), row("b", Some(7), 10),
            row("current", Some(2), 9), row("new", None, 20)];
        let ids = |items: &[ProjectSessionItem]| items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        order_sessions(&mut rows, 2);
        assert_eq!(ids(&rows), ["current", "b", "a", "new", "old"]);
        rows[2].updated = std::time::SystemTime::now();
        rows.reverse();
        order_sessions(&mut rows, 2);
        assert_eq!(ids(&rows), ["current", "b", "a", "new", "old"]);
        assert_eq!(row_id(2, &rows[1]), row_id(2, &row("assigned", Some(7), 99)));
        assert_ne!(row_id(2, &rows[1]), row_id(2, &rows[2]));
        assert_ne!(row_id(2, &rows[3]), row_id(2, &rows[4]));

        let mut order = Default::default();
        pin_history(&mut rows, 2, &mut order);
        rows[4].updated = std::time::SystemTime::now();
        rows.push(row("late", None, 30));
        order_sessions(&mut rows, 2);
        pin_history(&mut rows, 2, &mut order);
        assert_eq!(ids(&rows), ["current", "b", "a", "new", "old", "late"]);
        rows.retain(|r| r.id != "old");
        order_sessions(&mut rows, 2);
        pin_history(&mut rows, 2, &mut order);
        assert_eq!(ids(&rows), ["current", "b", "a", "new", "late"]);
        order.clear();
        order_sessions(&mut rows, 2);
        pin_history(&mut rows, 2, &mut order);
        assert_eq!(ids(&rows), ["current", "b", "a", "late", "new"]);
    }

    #[test]
    fn live_copy_wins_across_profiles_but_not_across_providers() {
        let mut row = ProjectSessionItem {
            id: "sid".into(), title: "Demo thread".into(), agent: AgentKind::Codex,
            profile_id: Some("source".into()), status: Status::Idle,
            updated: std::time::SystemTime::now(), branch: None, live_pane: None,
        };
        let mut rows = vec![row.clone()];
        row.live_pane = Some(3);
        row.profile_id = Some("destination".into());
        rows.push(row.clone());
        row.agent = AgentKind::Claude;
        row.live_pane = Some(1);
        rows.push(row);
        order_sessions(&mut rows, 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].live_pane, Some(1));
        assert_eq!(rows[1].live_pane, Some(3));
        assert!(matches(&rows[1], Some(Role::Branch), "branch thread destination codex"));
        assert!(!matches(&rows[1], Some(Role::Child), "thread source"));
    }

    #[test]
    fn live_session_precedes_history_and_current_takes_priority() {
        assert_eq!(state(1, Some(1), Status::Running), State::Current);
        assert_eq!(state(1, Some(2), Status::Running), State::Running);
        assert_eq!(state(1, Some(2), Status::NeedsInput), State::Waiting);
        assert_eq!(state(1, Some(2), Status::Idle), State::Open);
        assert_eq!(state(1, None, Status::Idle), State::History);
    }
}
