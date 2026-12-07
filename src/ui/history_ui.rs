//! History, in the code panel (`Changes | Files | History`): the forge (GitHub / GitLab) with its
//! pull requests and Fetch, the commits on a rail, and the selected commit: its message, files
//! and diff. Side by side once the panel is expanded, the commits over the commit otherwise.

use eframe::egui::{self, Align2, Color32, CornerRadius, Key, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use tc_git::ChangeKind;
use tc_git::ship::{Checks, Forge, PrState};

use super::{icons, kit, review, style};
use crate::actions::Action;
use crate::app::App;
use crate::history::HistoryTab;
use crate::i18n::{t, tf};

/// A commit's row in the list.
const COMMIT_ROW_H: f32 = 56.0;
/// The list's default column width once the panel is expanded.
const LIST_W: f32 = 380.0;
/// Height of a minimized pane's restore bar.
const COLLAPSED_BAR_H: f32 = 30.0;
/// Default width of the left changed-files column inside Commit Detail.
const COMMIT_FILES_W: f32 = 240.0;
/// Minimum commit detail width to put the changed files in a left column beside the diff.
const COMMIT_FILES_SIDE_MIN_W: f32 = 540.0;
/// The narrowest diff area that offers Unified | Split.
const SPLIT_MIN_W: f32 = 560.0;

fn clip_history_text(s: &str, max_chars: usize) -> std::borrow::Cow<'_, str> {
    if s.len() <= max_chars {
        return std::borrow::Cow::Borrowed(s);
    }
    match s.char_indices().nth(max_chars) {
        Some((cut, _)) => std::borrow::Cow::Owned(format!("{}…", &s[..cut])),
        None => std::borrow::Cow::Borrowed(s),
    }
}

/// What a frame of History asked for (done once drawing is over).
#[derive(Default)]
struct Asks {
    fetch: bool,
    reload: bool,
    load_more: bool,
    select_commit: Option<usize>,
    select_file: Option<usize>,
    select_pr: Option<usize>,
    select_issue: Option<usize>,
    switch_tab: Option<HistoryTab>,
    fix_in_worktree: Option<(String, Option<String>, String)>,
    fix_pr_ci: Option<(u64, String, String)>,
    toggle_prs: bool,
    split: Option<bool>,
    open_url: Option<String>,
    open_file: Option<std::path::PathBuf>,
    copy_sha: Option<String>,
    query: Option<String>,
    run_in_term: Option<String>,
    to_terminal: bool,
    toggle_list_collapsed: bool,
    toggle_detail_collapsed: bool,
    toggle_files_collapsed: bool,
    set_list_width: Option<f32>,
    set_list_ratio: Option<f32>,
    set_files_width: Option<f32>,
    set_files_ratio: Option<f32>,
}

impl App {
    /// Slim History navigator inside the far-right rail: forge header card, `Commits | PRs | Issues`
    /// selector, filter field, and scrollable item list. Clicking any item opens/focuses its
    /// full-width detail tab in the unified Center Stage.
    pub fn history_navigator(&mut self, ui: &mut Ui) {
        let body = ui.max_rect();
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let Some(h) = self.history.as_ref() else { return };
        let pid = h.project;
        let tab = h.tab;
        let mut asks = Asks::default();
        let mut focus_detail = false;

        let keys_id = egui::Id::new("history-keys");
        let filter_id = egui::Id::new(("history-filter", pid));

        let pad = 10.0;
        let x0 = body.left() + pad;
        let w = (body.width() - pad * 2.0).max(40.0);
        let card_bottom = self.history_forge_card(ui, pos2(x0, body.top() + pad), w, &mut asks);
        let Some(h) = self.history.as_ref() else { return };
        let prs_lbl = if h.open_prs.is_empty() {
            t("PRs").to_string()
        } else {
            format!("{} {}", t("PRs"), h.open_prs.len())
        };
        let issues_lbl = if h.open_issues.is_empty() {
            t("Issues").to_string()
        } else {
            format!("{} {}", t("Issues"), h.open_issues.len())
        };
        let compact_tabs = w < 268.0;
        let tab_opts = [
            if compact_tabs {
                kit::Seg::new(t("Commits"), t("Git commit history"))
            } else {
                kit::Seg::new(t("Commits"), t("Git commit history")).icon(icons::GIT_COMMIT)
            },
            if compact_tabs {
                kit::Seg::new(&prs_lbl, t("Open Pull Requests & review comments"))
            } else {
                kit::Seg::new(&prs_lbl, t("Open Pull Requests & review comments")).icon(icons::GIT_PULL_REQUEST)
            },
            if compact_tabs {
                kit::Seg::new(&issues_lbl, t("Open Issues · 1-click Fix in worktree"))
            } else {
                kit::Seg::new(&issues_lbl, t("Open Issues · 1-click Fix in worktree")).icon(icons::BUG)
            },
        ];
        let tab_on = match tab {
            HistoryTab::Commits => 0,
            HistoryTab::PullRequests => 1,
            HistoryTab::Issues => 2,
        };
        let tab_rect = Rect::from_min_size(pos2(x0, card_bottom + 8.0), vec2(w, kit::SEGMENTED_H));
        ui.scope_builder(egui::UiBuilder::new().max_rect(tab_rect), |ui| {
            #[cfg(debug_assertions)]
            for (r, name) in kit::segment_rects(tab_rect, 3).into_iter().zip(["history-tab:commits", "history-tab:prs", "history-tab:issues"]) {
                crate::devtest::record(name, r);
            }
            if let Some(i) = kit::segmented_in(ui, tab_rect, egui::Id::new(("history-tabs", pid)), &tab_opts, tab_on) {
                let next = match i {
                    0 => HistoryTab::Commits,
                    1 => HistoryTab::PullRequests,
                    _ => HistoryTab::Issues,
                };
                if next != tab {
                    asks.switch_tab = Some(next);
                }
                focus_detail = true;
            }
        });

        let filter_rect = Rect::from_min_size(pos2(x0, tab_rect.bottom() + 8.0), vec2(w, 28.0));
        let filter_hint = match tab {
            HistoryTab::Commits => t("Filter commits"),
            HistoryTab::PullRequests => t("Filter pull requests"),
            HistoryTab::Issues => t("Filter issues"),
        };
        let mut q = h.query.clone();
        let filter_resp = ui
            .scope_builder(egui::UiBuilder::new().max_rect(filter_rect), |ui| {
                kit::filter_field(ui, filter_id, &mut q, Some(icons::MAGNIFYING_GLASS), filter_hint, filter_rect.width())
            })
            .inner;
        if q != h.query {
            let cleared = q.trim().is_empty() && !h.active_query.is_empty();
            asks.query = Some(q.clone());
            if tab == HistoryTab::Commits && cleared {
                asks.reload = true;
            }
        }
        if tab == HistoryTab::Commits && filter_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            asks.reload = true;
        }
        if filter_resp.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(filter_id, egui::EventFilter { escape: true, ..Default::default() }));
        }
        if filter_resp.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            if !q.is_empty() {
                let cleared = !h.active_query.is_empty();
                q.clear();
                asks.query = Some(String::new());
                if tab == HistoryTab::Commits && cleared {
                    asks.reload = true;
                }
            } else {
                ui.memory_mut(|m| m.request_focus(keys_id));
            }
        }
        let list_rect = Rect::from_min_max(
            pos2(x0, (filter_rect.bottom() + 8.0).min(body.bottom())),
            pos2(body.right() - pad, (body.bottom() - 4.0).max(filter_rect.bottom() + 8.0)),
        );

        let Some(h) = self.history.as_ref() else { return };
        let q_trim = q.trim().to_string();
        let q_low = q_trim.to_ascii_lowercase();

        if tab == HistoryTab::PullRequests {
            self.history_prs_tab(ui, Some(list_rect), None, &q_low, &mut asks);
            if asks.select_pr.is_some() {
                focus_detail = true;
            }
        } else if tab == HistoryTab::Issues {
            self.history_issues_tab(ui, Some(list_rect), None, &q_low, &mut asks);
            if asks.select_issue.is_some() {
                focus_detail = true;
            }
        } else {
            let server_filtered = !h.active_query.is_empty() && q_trim == h.active_query;
            let visible: Vec<usize> = h
                .commits
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    q_low.is_empty()
                        || server_filtered
                        || c.subject.to_ascii_lowercase().contains(&q_low)
                        || c.body.to_ascii_lowercase().contains(&q_low)
                        || c.author.to_ascii_lowercase().contains(&q_low)
                        || c.hash.to_ascii_lowercase().starts_with(&q_low)
                        || c.refs.iter().any(|r| r.to_ascii_lowercase().contains(&q_low))
                })
                .map(|(i, _)| i)
                .collect();
            if !visible.is_empty() && !visible.contains(&h.selected) {
                asks.select_commit = Some(visible[0]);
            }
            let click_in_body = ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|pt| body.contains(pt) && !filter_rect.contains(pt)));
            if click_in_body && !self.overlay_open() {
                ui.memory_mut(|m| m.request_focus(keys_id));
            }
            let mut scroll_selected = false;
            if ui.memory(|m| m.has_focus(keys_id)) && !filter_resp.has_focus() && !self.overlay_open() {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(keys_id, egui::EventFilter { escape: true, vertical_arrows: true, ..Default::default() });
                });
                let mut step = 0i32;
                let mut esc = false;
                ui.input_mut(|i| {
                    if i.consume_key(egui::Modifiers::NONE, Key::J) || i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                        step += 1;
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::K) || i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                        step -= 1;
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::Escape) {
                        esc = true;
                    }
                });
                if esc {
                    ui.memory_mut(|m| m.surrender_focus(keys_id));
                    asks.to_terminal = true;
                } else if step != 0 && !visible.is_empty() {
                    let at = visible.iter().position(|&idx| idx == h.selected);
                    let next = match at {
                        Some(pos) => (pos as i32 + step).clamp(0, visible.len() as i32 - 1) as usize,
                        None => 0,
                    };
                    if visible[next] != h.selected {
                        asks.select_commit = Some(visible[next]);
                        focus_detail = true;
                        scroll_selected = true;
                    }
                }
            }
            ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
                ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
                if h.loading && h.commits.is_empty() {
                    centered(ui.painter(), list_rect, t("Loading commit history…"), p.text_muted);
                } else if let Some(err) = &h.error {
                    centered(ui.painter(), list_rect, err, p.err);
                } else if h.commits.is_empty() && h.active_query.is_empty() && q_trim.is_empty() {
                    kit::empty_state_at(ui, list_rect, icons::GIT_COMMIT, t("No commits yet"), t("Make the first one from Changes."), None);
                } else if visible.is_empty() {
                    let msg = t("No matching commits.");
                    ui.vertical_centered(|ui| {
                        ui.add_space(((list_rect.height() - 48.0) / 2.0).max(16.0));
                        ui.label(RichText::new(msg).size(style::BODY).color(p.text_muted));
                        if !q_trim.is_empty() && q_trim != h.active_query {
                            ui.add_space(6.0);
                            if kit::button_ex(ui, kit::Kind::Secondary, Some(icons::MAGNIFYING_GLASS), t("Search full history"), true).clicked() {
                                asks.reload = true;
                            }
                        }
                    });
                } else {
                    egui::ScrollArea::vertical().id_salt(("history-commits", pid)).auto_shrink([false, false]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let count = visible.len();
                        let sel = asks.select_commit.unwrap_or(h.selected);
                        for (pos, &idx) in visible.iter().enumerate() {
                            let c = &h.commits[idx];
                            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), COMMIT_ROW_H), Sense::click());
                            if scroll_selected && idx == sel {
                                ui.scroll_to_rect(row, Some(egui::Align::Center));
                            }
                            if !ui.is_rect_visible(row) {
                                continue;
                            }
                            let selected = idx == sel;
                            let last = pos + 1 == count && !h.has_more;
                            paint_commit_row(ui.painter(), row, c, selected, resp.hovered(), pos == 0, last, &p, dark);
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                if !selected {
                                    asks.select_commit = Some(idx);
                                }
                                focus_detail = true;
                            }
                        }
                        ui.add_space(6.0);
                        if !q_trim.is_empty() && q_trim != h.active_query {
                            if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::MAGNIFYING_GLASS), t("Search full history"), true).clicked() {
                                asks.reload = true;
                            }
                        } else if h.has_more {
                            if h.loading_more {
                                ui.horizontal(|ui| {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(t("Loading more commits…")).size(style::SMALL).color(p.text_faint));
                                });
                            } else if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::CARET_DOWN), t("Load more commits"), true).clicked() {
                                asks.load_more = true;
                            }
                        }
                        ui.add_space(8.0);
                    });
                }
            });
        }

        self.apply_history_asks(asks);
        if focus_detail && let Some(proj) = self.project_mut(pid) {
            proj.open_stage_tool(crate::project::StageTool::HistoryDetail);
        }
    }

    /// Full-width History detail view rendered directly inside the unified Center Stage:
    /// commit card + files + diff, PR review comments & Fix failing CI, or Issue + Fix in worktree.
    pub fn history_stage_detail(&mut self, ui: &mut Ui, pid: tc_core::ProjectId) {
        let body = ui.max_rect();
        let p = style::pal(ui);
        if self.history.as_ref().is_none_or(|h| h.project != pid) {
            centered(ui.painter(), body, t("Loading commit history…"), p.text_muted);
            return;
        }
        let Some(h) = self.history.as_ref() else { return };
        let tab = h.tab;
        let selected = h.selected;
        let loading = h.loading;
        let err = h.error.clone();
        let has_commit = h.commits.get(selected).is_some();
        let mut asks = Asks::default();

        match tab {
            HistoryTab::PullRequests => {
                self.history_prs_tab(ui, None, Some(body), "", &mut asks);
            }
            HistoryTab::Issues => {
                self.history_issues_tab(ui, None, Some(body), "", &mut asks);
            }
            HistoryTab::Commits => {
                if has_commit {
                    self.history_commit(ui, body, selected, body.width() >= 640.0, false, &mut asks);
                } else if loading {
                    centered(ui.painter(), body, t("Loading commit history…"), p.text_muted);
                } else if let Some(err) = err {
                    centered(ui.painter(), body, &err, p.err);
                } else {
                    kit::empty_state_at(ui, body, icons::GIT_COMMIT, t("Select a commit"), t("Choose a commit from the History panel on the right to inspect its files and diff."), None);
                }
            }
        }
        self.apply_history_asks(asks);
    }

    /// History in the expanded two-column panel (`⇧⌘E`): the forge card, filter and commits beside
    /// the selected commit/PR/issue detail.
    pub fn history_drawer(&mut self, ui: &mut Ui) {
        let body = ui.max_rect();
        let p = style::pal(ui);
        let Some(h) = self.history.as_ref() else { return };
        let pid = h.project;
        let tab = h.tab;
        let wide = body.width() >= review::WIDE_W;
        let list_collapsed = h.list_collapsed;
        let detail_collapsed = !list_collapsed && h.detail_collapsed;
        let mut list_width = h.list_width;
        let mut list_ratio = h.list_ratio;
        let list_lo = 200.0_f32.min(body.width() * 0.45);
        let list_hi = (body.width() - 240.0).max(list_lo);
        let mut asks = Asks::default();

        let (list_col, detail, split_pos) = if list_collapsed {
            let bar = Rect::from_min_size(body.min, vec2(body.width(), COLLAPSED_BAR_H.min(body.height())));
            ui.painter().rect_filled(bar, CornerRadius::ZERO, p.hover);
            ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.border));
            let (icon, label) = match tab {
                HistoryTab::Commits => (icons::GIT_COMMIT, crate::i18n::count(h.commits.len(), t("1 commit"), t("{} commits"))),
                HistoryTab::PullRequests => (icons::GIT_PULL_REQUEST, crate::i18n::count(h.open_prs.len(), t("1 pull request"), t("{} pull requests"))),
                HistoryTab::Issues => (icons::BUG, crate::i18n::count(h.open_issues.len(), t("1 issue"), t("{} issues"))),
            };
            let bar_resp = ui.interact(bar, egui::Id::new(("history-restore-list-bar", pid)), Sense::click());
            let inner = Rect::from_min_max(pos2(bar.left() + 10.0, bar.top()), pos2(bar.right() - 8.0, bar.bottom()));
            let mut restore = bar_resp.clicked();
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                kit::icon(ui, icon, 13.0, p.text_muted);
                ui.label(RichText::new(label).font(style::medium(style::SMALL)).color(p.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = kit::button_ex(
                        ui,
                        kit::Kind::Ghost,
                        Some(if wide { icons::SIDEBAR_SIMPLE } else { icons::CARET_DOWN }),
                        t("Show list"),
                        true,
                    );
                    #[cfg(debug_assertions)]
                    crate::devtest::record("history-toggle-list", btn.rect);
                    if btn.clicked() {
                        restore = true;
                    }
                });
            });
            if bar_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if restore {
                asks.toggle_list_collapsed = true;
            }
            (None, Some(Rect::from_min_max(pos2(body.left(), bar.bottom()), body.max)), None)
        } else if detail_collapsed {
            let bar = Rect::from_min_max(pos2(body.left(), (body.bottom() - COLLAPSED_BAR_H).max(body.top())), body.max);
            ui.painter().rect_filled(bar, CornerRadius::ZERO, p.hover);
            ui.painter().hline(bar.x_range(), bar.top() + 0.5, Stroke::new(1.0, p.border));
            let label = match tab {
                HistoryTab::Commits => h
                    .commits
                    .get(h.selected)
                    .map(|c| format!("{} · {}", c.short, clip_history_text(&c.subject, 64)))
                    .unwrap_or_else(|| t("Commit detail").to_string()),
                HistoryTab::PullRequests => h
                    .open_prs
                    .get(h.selected_pr)
                    .map(|pr| format!("#{} · {}", pr.number, clip_history_text(&pr.title, 64)))
                    .unwrap_or_else(|| t("Pull request detail").to_string()),
                HistoryTab::Issues => h
                    .open_issues
                    .get(h.selected_issue)
                    .map(|iss| format!("#{} · {}", iss.number, clip_history_text(&iss.title, 64)))
                    .unwrap_or_else(|| t("Issue detail").to_string()),
            };
            let bar_resp = ui.interact(bar, egui::Id::new(("history-restore-detail-bar", pid)), Sense::click());
            let inner = Rect::from_min_max(pos2(bar.left() + 10.0, bar.top()), pos2(bar.right() - 8.0, bar.bottom()));
            let mut restore = bar_resp.clicked();
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(egui::Label::new(RichText::new(label).size(style::SMALL).color(p.text_muted)).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = kit::button_ex(ui, kit::Kind::Ghost, Some(icons::CARET_UP), t("Show detail"), true);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("history-toggle-detail", btn.rect);
                    if btn.clicked() {
                        restore = true;
                    }
                });
            });
            if bar_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if restore {
                asks.toggle_detail_collapsed = true;
            }
            (Some(Rect::from_min_max(body.min, pos2(body.right(), bar.top()))), None, None)
        } else if wide {
            let col_w = list_width.clamp(list_lo, list_hi).round();
            let col = Rect::from_min_max(body.min, pos2(body.left() + col_w, body.bottom()));
            let det = Rect::from_min_max(pos2(col.right(), body.top()), body.max);
            (Some(col), Some(det), Some(col.right()))
        } else {
            let y = body.top() + stacked_split_h_with(body.height(), list_ratio);
            (
                Some(Rect::from_min_max(body.min, pos2(body.right(), y))),
                Some(Rect::from_min_max(pos2(body.left(), y + 1.0), body.max)),
                Some(y),
            )
        };
        let keys_id = egui::Id::new("history-keys");
        let filter_id = egui::Id::new(("history-filter", pid));

        // ----- the forge, tabs (Commits | PRs | Issues), the filter -------------------------
        let (list_rect, filter_rect, filter_focused, q) = if let Some(list_col) = list_col {
            let pad = 12.0;
            let x0 = list_col.left() + pad;
            let w = (list_col.width() - pad * 2.0).max(40.0);
            let card_bottom = self.history_forge_card(ui, pos2(x0, list_col.top() + pad), w, &mut asks);
            let Some(h) = self.history.as_ref() else { return };
            let prs_lbl = if h.open_prs.is_empty() {
                t("PRs").to_string()
            } else {
                format!("{}  {}", t("PRs"), h.open_prs.len())
            };
            let issues_lbl = if h.open_issues.is_empty() {
                t("Issues").to_string()
            } else {
                format!("{}  {}", t("Issues"), h.open_issues.len())
            };
            let tab_opts = [
                kit::Seg::new(t("Commits"), t("Git commit history")).icon(icons::GIT_COMMIT),
                kit::Seg::new(&prs_lbl, t("Open Pull Requests & review comments")).icon(icons::GIT_PULL_REQUEST),
                kit::Seg::new(&issues_lbl, t("Open Issues · 1-click Fix in worktree")).icon(icons::BUG),
            ];
            let tab_on = match tab {
                HistoryTab::Commits => 0,
                HistoryTab::PullRequests => 1,
                HistoryTab::Issues => 2,
            };
            let tab_rect = Rect::from_min_size(pos2(x0, card_bottom + 8.0), vec2(w, kit::SEGMENTED_H));
            ui.scope_builder(egui::UiBuilder::new().max_rect(tab_rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                let sw = kit::segmented_width(ui, &tab_opts).min((tab_rect.width() - 28.0).max(80.0));
                let (sr, _) = ui.allocate_exact_size(vec2(sw, kit::SEGMENTED_H), Sense::hover());
                #[cfg(debug_assertions)]
                for (r, name) in kit::segment_rects(sr, 3).into_iter().zip(["history-tab:commits", "history-tab:prs", "history-tab:issues"]) {
                    crate::devtest::record(name, r);
                }
                if let Some(i) = kit::segmented_in(ui, sr, egui::Id::new(("history-tabs", pid)), &tab_opts, tab_on) {
                    let next = match i {
                        0 => HistoryTab::Commits,
                        1 => HistoryTab::PullRequests,
                        _ => HistoryTab::Issues,
                    };
                    if next != tab {
                        asks.switch_tab = Some(next);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let min_btn = kit::icon_button_ex(
                        ui,
                        if wide { icons::SIDEBAR_SIMPLE } else { icons::CARET_UP },
                        t("Minimize list (maximize detail)"),
                        false,
                        22.0,
                    );
                    #[cfg(debug_assertions)]
                    crate::devtest::record("history-toggle-list", min_btn.rect);
                    if min_btn.clicked() {
                        asks.toggle_list_collapsed = true;
                    }
                });
            });
            let filter_rect = Rect::from_min_size(pos2(x0, tab_rect.bottom() + 8.0), vec2(w, 28.0));
            let filter_hint = match tab {
                HistoryTab::Commits => t("Filter commits"),
                HistoryTab::PullRequests => t("Filter pull requests"),
                HistoryTab::Issues => t("Filter issues"),
            };
            let mut q = h.query.clone();
            let filter_resp = ui
                .scope_builder(egui::UiBuilder::new().max_rect(filter_rect), |ui| {
                    kit::filter_field(ui, filter_id, &mut q, Some(icons::MAGNIFYING_GLASS), filter_hint, filter_rect.width())
                })
                .inner;
            if q != h.query {
                let cleared = q.trim().is_empty() && !h.active_query.is_empty();
                asks.query = Some(q.clone());
                if tab == HistoryTab::Commits && cleared {
                    asks.reload = true;
                }
            }
            // `TextEdit::singleline` consumes Enter and gives up the keyboard in the same frame.
            if tab == HistoryTab::Commits && filter_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                asks.reload = true;
            }
            if filter_resp.has_focus() {
                ui.memory_mut(|m| m.set_focus_lock_filter(filter_id, egui::EventFilter { escape: true, ..Default::default() }));
            }
            if filter_resp.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                if !q.is_empty() {
                    let cleared = !h.active_query.is_empty();
                    q.clear();
                    asks.query = Some(String::new());
                    if tab == HistoryTab::Commits && cleared {
                        asks.reload = true;
                    }
                } else {
                    ui.memory_mut(|m| m.request_focus(keys_id));
                }
            }
            let lr = Rect::from_min_max(
                pos2(list_col.left() + pad, (filter_rect.bottom() + 10.0).min(list_col.bottom())),
                pos2(list_col.right() - pad, (list_col.bottom() - 4.0).max(filter_rect.bottom() + 10.0)),
            );
            (Some(lr), filter_rect, filter_resp.has_focus(), q)
        } else {
            let q = self.history.as_ref().map(|h| h.query.clone()).unwrap_or_default();
            (None, Rect::NOTHING, false, q)
        };

        let Some(h) = self.history.as_ref() else { return };
        let q_trim = q.trim().to_string();
        let q_low = q_trim.to_ascii_lowercase();

        if tab == HistoryTab::PullRequests {
            self.history_prs_tab(ui, list_rect, detail, &q_low, &mut asks);
        } else if tab == HistoryTab::Issues {
            self.history_issues_tab(ui, list_rect, detail, &q_low, &mut asks);
        } else {
            // ----- the commits ------------------------------------------------------------------
            let server_filtered = !h.active_query.is_empty() && q_trim == h.active_query;
            let visible: Vec<usize> = h
                .commits
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    q_low.is_empty()
                        || server_filtered
                        || c.subject.to_ascii_lowercase().contains(&q_low)
                        || c.body.to_ascii_lowercase().contains(&q_low)
                        || c.author.to_ascii_lowercase().contains(&q_low)
                        || c.hash.to_ascii_lowercase().starts_with(&q_low)
                        || c.refs.iter().any(|r| r.to_ascii_lowercase().contains(&q_low))
                })
                .map(|(i, _)| i)
                .collect();
            // The selection follows the filter.
            if !visible.is_empty() && !visible.contains(&h.selected) {
                asks.select_commit = Some(visible[0]);
            }

            // Keys (j / k / ↑ / ↓ / Esc) once History has been clicked.
            let click_in_body = ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|pt| body.contains(pt) && !filter_rect.contains(pt)));
            if click_in_body && !self.overlay_open() {
                ui.memory_mut(|m| m.request_focus(keys_id));
            }
            let mut scroll_selected = false;
            if ui.memory(|m| m.has_focus(keys_id)) && !filter_focused && !self.overlay_open() {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(keys_id, egui::EventFilter { escape: true, vertical_arrows: true, ..Default::default() });
                });
                let mut step = 0i32;
                let mut esc = false;
                ui.input_mut(|i| {
                    if i.consume_key(egui::Modifiers::NONE, Key::J) || i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                        step += 1;
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::K) || i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                        step -= 1;
                    }
                    if i.consume_key(egui::Modifiers::NONE, Key::Escape) {
                        esc = true;
                    }
                });
                if esc {
                    ui.memory_mut(|m| m.surrender_focus(keys_id));
                    asks.to_terminal = true;
                } else if step != 0 && !visible.is_empty() {
                    let at = visible.iter().position(|&idx| idx == h.selected);
                    let next = match at {
                        Some(pos) => (pos as i32 + step).clamp(0, visible.len() as i32 - 1) as usize,
                        None => 0,
                    };
                    if visible[next] != h.selected {
                        asks.select_commit = Some(visible[next]);
                        scroll_selected = true;
                    }
                }
            }

            let dark = ui.visuals().dark_mode;
            if let Some(list_rect) = list_rect {
                ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
                    ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
                    if h.loading && h.commits.is_empty() {
                        centered(ui.painter(), list_rect, t("Loading commit history…"), p.text_muted);
                    } else if let Some(err) = &h.error {
                        centered(ui.painter(), list_rect, err, p.err);
                    } else if h.commits.is_empty() && h.active_query.is_empty() && q_trim.is_empty() {
                        kit::empty_state_at(ui, list_rect, icons::GIT_COMMIT, t("No commits yet"), t("Make the first one from Changes."), None);
                    } else if visible.is_empty() {
                        let msg = t("No matching commits.");
                        ui.vertical_centered(|ui| {
                            ui.add_space(((list_rect.height() - 48.0) / 2.0).max(16.0));
                            ui.label(RichText::new(msg).size(style::BODY).color(p.text_muted));
                            if !q_trim.is_empty() && q_trim != h.active_query {
                                ui.add_space(6.0);
                                if kit::button_ex(ui, kit::Kind::Secondary, Some(icons::MAGNIFYING_GLASS), t("Search full history"), true).clicked() {
                                    asks.reload = true;
                                }
                            }
                        });
                    } else {
                        egui::ScrollArea::vertical().id_salt(("history-commits", pid)).auto_shrink([false, false]).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let count = visible.len();
                            let sel = asks.select_commit.unwrap_or(h.selected);
                            for (pos, &idx) in visible.iter().enumerate() {
                                let c = &h.commits[idx];
                                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), COMMIT_ROW_H), Sense::click());
                                if scroll_selected && idx == sel {
                                    ui.scroll_to_rect(row, Some(egui::Align::Center));
                                }
                                if !ui.is_rect_visible(row) {
                                    continue;
                                }
                                let selected = idx == sel;
                                let last = pos + 1 == count && !h.has_more;
                                paint_commit_row(ui.painter(), row, c, selected, resp.hovered(), pos == 0, last, &p, dark);
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() && !selected {
                                    asks.select_commit = Some(idx);
                                }
                            }
                            ui.add_space(6.0);
                            if !q_trim.is_empty() && q_trim != h.active_query {
                                if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::MAGNIFYING_GLASS), t("Search full history"), true).clicked() {
                                    asks.reload = true;
                                }
                            } else if h.has_more {
                                if h.loading_more {
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        ui.label(RichText::new(t("Loading more commits…")).size(style::SMALL).color(p.text_faint));
                                    });
                                } else if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::CARET_DOWN), t("Load more commits"), true).clicked() {
                                    asks.load_more = true;
                                }
                            }
                            ui.add_space(8.0);
                        });
                    }
                });
            }

            // ----- the commit ---------------------------------------------------------------------
            if let Some(detail) = detail {
                let active = asks.select_commit.unwrap_or(h.selected);
                let commit = if visible.is_empty() && !q_low.is_empty() { None } else { h.commits.get(active) };
                match commit {
                    Some(_) => self.history_commit(ui, detail, active, wide, true, &mut asks),
                    None => {
                        if !h.loading && h.error.is_none() {
                            let msg = if !q_low.is_empty() { t("No matching commits.") } else { t("Select a commit to inspect its changes.") };
                            centered(ui.painter(), detail, msg, p.text_muted);
                        }
                    }
                }
            }
        }

        // Draggable divider between the list and detail pane (drawn on top so it captures drags cleanly).
        if let Some(pos) = split_pos {
            if wide {
                #[cfg(debug_assertions)]
                crate::devtest::record("history-vsplit", Rect::from_min_max(pos2(pos - 4.0, body.top()), pos2(pos + 4.0, body.bottom())));
                let (changed, _) = kit::vsplit_px(ui, ("history-vsplit", pid), pos, body.y_range(), body.left(), &mut list_width, list_lo, list_hi, LIST_W, false);
                if changed {
                    asks.set_list_width = Some(list_width);
                }
            } else {
                #[cfg(debug_assertions)]
                crate::devtest::record("history-hsplit", Rect::from_min_max(pos2(body.left(), pos - 4.0), pos2(body.right(), pos + 4.0)));
                let (changed, _) = kit::hsplit_ratio(ui, ("history-hsplit", pid), body.x_range(), pos, body.top(), body.bottom(), &mut list_ratio, 0.14, 0.86, 0.42);
                if changed {
                    asks.set_list_ratio = Some(list_ratio);
                }
            }
        }

        self.apply_history_asks(asks);
    }

    /// The forge card at `at`, `width` wide: GitHub or GitLab and the repository, ahead / behind,
    /// Fetch; its pull requests and pipelines, the open ones (listed when unfolded). A remote of
    /// another kind, or none: its name and Fetch. Returns its bottom.
    fn history_forge_card(&mut self, ui: &mut Ui, at: egui::Pos2, width: f32, asks: &mut Asks) -> f32 {
        let p = style::pal(ui);
        let Some(h) = self.history.as_ref() else { return at.y };
        let pid = h.project;
        let facts = self.ship.get(&pid).and_then(|s| s.facts.clone());
        let remote = facts.as_ref().and_then(|f| f.remote.clone());
        let web = remote.as_ref().and_then(|r| r.web.clone());
        let branch_pr = self.ship.get(&pid).and_then(|s| s.pr.clone());
        let ahead = facts.as_ref().map_or(0, |f| f.unpushed);
        let behind = facts.as_ref().map_or(0, |f| f.behind);
        let has_cli = self.ship.get(&pid).is_some_and(|s| crate::ship::cli_for(web.as_ref(), &s.gh, &s.glab).is_some());
        let prs_open = h.prs_expanded && !h.open_prs.is_empty() && web.is_some();
        let list_h = if prs_open { 8.0 + (h.open_prs.len() as f32 * 26.0).min(132.0) } else { 0.0 };
        let height = if web.is_some() { 10.0 + 24.0 + 8.0 + 24.0 + list_h + 10.0 } else { 10.0 + 24.0 + 10.0 };
        let card = Rect::from_min_size(at, vec2(width, height));
        ui.painter().rect(card, CornerRadius::same(style::RADIUS_CARD), p.hover, Stroke::new(1.0, p.border), StrokeKind::Inside);
        let row1 = Rect::from_min_size(pos2(card.left() + 10.0, card.top() + 10.0), vec2(card.width() - 20.0, 24.0));
        let painter = ui.painter().clone();
        let cy = row1.center().y;

        // Row 1, from the right: Fetch (a spinner while it fetches), ahead / behind.
        let fetch_r = Rect::from_min_size(pos2(row1.right() - 24.0, row1.top()), vec2(24.0, 24.0));
        let has_remote = remote.is_some();
        if has_remote {
            if h.fetching {
                super::status::paint_spinner(&painter, fetch_r.center(), 14.0, p.info);
            } else if place(ui, fetch_r, |ui| kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Fetch from remote"), false, 24.0)).clicked() {
                asks.fetch = true;
            }
        }
        let mut right = if has_remote { fetch_r.left() - 8.0 } else { row1.right() };
        if web.is_some() && (ahead > 0 || behind > 0) {
            let c = if ahead > 0 { p.warn } else { p.text_faint };
            let g = painter.layout_no_wrap(format!("↑{ahead} ↓{behind}"), style::mono(style::DATA), c);
            right -= g.size().x;
            painter.galley(pos2(right, cy - g.size().y / 2.0), g, c);
            right -= 8.0;
        }
        match &web {
            Some(web) => {
                let is_gitlab = web.forge == Forge::GitLab;
                // The forge's badge, then the repository (a click opens it).
                let label = web.forge.label();
                let g = painter.layout_no_wrap(label.to_string(), style::medium(style::SMALL), p.text);
                let icon_w = if is_gitlab { 0.0 } else { 13.0 + 5.0 };
                let badge = Rect::from_min_size(pos2(row1.left(), cy - 10.0), vec2(7.0 + icon_w + g.size().x + 7.0, 20.0));
                painter.rect_filled(badge, CornerRadius::same(5), p.subtle);
                if !is_gitlab {
                    painter.text(pos2(badge.left() + 7.0 + 6.5, cy), Align2::CENTER_CENTER, icons::GITHUB_LOGO, style::icon_font(13.0), p.text);
                }
                painter.galley(pos2(badge.left() + 7.0 + icon_w, cy - g.size().y / 2.0), g, p.text);
                let sx = badge.right() + 8.0;
                let mut job = egui::text::LayoutJob::simple_singleline(web.repo.clone(), style::mono(style::MONO), p.text_muted);
                job.wrap = egui::text::TextWrapping::truncate_at_width((right - sx).max(20.0));
                let sg = painter.layout_job(job);
                let slug = Rect::from_min_size(pos2(sx, cy - sg.size().y / 2.0), sg.size());
                let resp = ui.interact(slug.expand(2.0), egui::Id::new(("history-repo", pid)), Sense::click());
                painter.galley(slug.min, sg, if resp.hovered() { p.text } else { p.text_muted });
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text(tf("Open repository on {}", &[web.forge.label()])).clicked() {
                    asks.open_url = Some(web.url());
                }

                // Row 2: the forge's pull requests and pipelines; at the right the open ones (or
                // how to see them). Adapt labels compactly inside the slim right navigator rail.
                let row2 = Rect::from_min_size(pos2(card.left() + 10.0, row1.bottom() + 8.0), vec2(card.width() - 20.0, 24.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row2).layout(egui::Layout::left_to_right(egui::Align::Center)));
                child.set_clip_rect(row2.intersect(child.clip_rect()));
                child.spacing_mut().item_spacing.x = 4.0;
                let slim = width < 320.0;
                let (prs_label, prs_tip) = if is_gitlab {
                    (if slim { t("MRs") } else { t("Merge requests") }, t("Open Merge Requests on GitLab"))
                } else {
                    (if slim { t("PRs") } else { t("Pull requests") }, t("Open Pull Requests on GitHub"))
                };
                if kit::button_ex(&mut child, kit::Kind::Ghost, Some(icons::GIT_PULL_REQUEST), prs_label, true).on_hover_text(prs_tip).clicked() {
                    asks.open_url = Some(web.prs_url());
                }
                let ci_label = if is_gitlab { t("Pipelines") } else { t("Actions") };
                let ci_btn_label = if slim && is_gitlab { t("CI") } else { ci_label };
                if kit::button_ex(&mut child, kit::Kind::Ghost, Some(icons::LIGHTNING), ci_btn_label, true).on_hover_text(tf("Open {} on {}", &[ci_label, web.forge.label()])).clicked() {
                    asks.open_url = Some(web.actions_url());
                }
                child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !h.open_prs.is_empty() {
                        let lbl = tf("{} open", &[&h.open_prs.len().to_string()]);
                        if kit::button_full(ui, kit::Kind::Secondary, None, &lbl, true, h.prs_expanded).clicked() {
                            asks.toggle_prs = true;
                        }
                    } else if h.prs_signed_out {
                        let cli = web.forge.cli_name();
                        let cmd = if is_gitlab && web.host != "gitlab.com" {
                            format!("glab auth login --hostname {}", crate::ship::quote(&web.host))
                        } else if !is_gitlab && web.host != "github.com" {
                            format!("gh auth login --hostname {}", crate::ship::quote(&web.host))
                        } else {
                            format!("{cli} auth login")
                        };
                        if kit::button_ex(ui, kit::Kind::Secondary, Some(icons::KEY), &tf("Sign in ({})", &[cli]), true).on_hover_text(&cmd).clicked() {
                            asks.run_in_term = Some(cmd);
                        }
                    } else if let Some(pr) = &branch_pr {
                        let badge = format!("{}{}", web.forge.request_prefix(), pr.number);
                        if kit::button_ex(ui, kit::Kind::Secondary, Some(icons::GIT_PULL_REQUEST), &badge, true).clicked() {
                            asks.open_url = Some(pr.url.clone());
                        }
                    } else if !has_cli {
                        ui.label(RichText::new(tf("Install {} CLI for live list", &[web.forge.cli_name()])).size(style::SMALL).color(p.text_faint));
                    }
                });

                // The open pull requests, unfolded.
                if prs_open {
                    let list = Rect::from_min_max(pos2(card.left() + 6.0, row2.bottom() + 8.0), pos2(card.right() - 6.0, card.bottom() - 8.0));
                    painter.hline(card.x_range().shrink(10.0), row2.bottom() + 4.5, Stroke::new(1.0, p.border));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list).layout(egui::Layout::top_down(egui::Align::Min)));
                    child.set_clip_rect(list.intersect(child.clip_rect()));
                    egui::ScrollArea::vertical().id_salt(("history-open-prs", pid)).auto_shrink([false, false]).show(&mut child, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for pr in &h.open_prs {
                            let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(rr, CornerRadius::same(5), p.hover);
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let cy = rr.center().y;
                            let mut rx = rr.left() + 6.0;
                            let (icon, color, fill) = match pr.checks {
                                Checks::Passed => (icons::CHECK_CIRCLE, p.ok, true),
                                Checks::Failed => (icons::X_CIRCLE, p.err, true),
                                Checks::Pending => (icons::CIRCLE_NOTCH, p.info, false),
                                Checks::None => (icons::GIT_PULL_REQUEST, if pr.state == PrState::Draft { p.text_faint } else { p.accent_text }, false),
                            };
                            ui.painter().text(pos2(rx + 6.0, cy), Align2::CENTER_CENTER, icon, if fill { style::icon_fill(12.0) } else { style::icon_font(12.0) }, color);
                            rx += 18.0;
                            let ng = ui.painter().layout_no_wrap(format!("{}{}", web.forge.request_prefix(), pr.number), style::mono(style::DATA), p.text_muted);
                            let nw = ng.size().x;
                            ui.painter().galley(pos2(rx, cy - ng.size().y / 2.0), ng, p.text_muted);
                            rx += nw + 6.0;
                            let mut tj = egui::text::LayoutJob::simple_singleline(pr.title.clone(), egui::FontId::proportional(style::SMALL), p.text);
                            tj.wrap = egui::text::TextWrapping::truncate_at_width((rr.right() - 6.0 - rx).max(24.0));
                            let tg = ui.painter().layout_job(tj);
                            ui.painter().galley(pos2(rx, cy - tg.size().y / 2.0), tg, p.text);
                            if resp.on_hover_text(format!("{} · {} ({})", pr.title, pr.branch, pr.author)).clicked() {
                                asks.open_url = Some(pr.url.clone());
                            }
                        }
                    });
                }
            }
            None => {
                // A local repository, or a remote of another kind: its name.
                painter.text(pos2(row1.left() + 6.5, cy), Align2::CENTER_CENTER, icons::GIT_BRANCH, style::icon_font(13.0), p.text_faint);
                let label = remote.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| t("Local repository").to_string());
                let mut job = egui::text::LayoutJob::simple_singleline(label, style::medium(style::SMALL), p.text_muted);
                job.wrap = egui::text::TextWrapping::truncate_at_width((right - row1.left() - 21.0).max(20.0));
                let g = painter.layout_job(job);
                painter.galley(pos2(row1.left() + 21.0, cy - g.size().y / 2.0), g, p.text_muted);
            }
        }
        card.bottom()
    }

    /// The selected commit in `rect`: its card (subject, message, who and when, where it is),
    /// the files it changed and the selected file's diff.
    fn history_commit(&mut self, ui: &mut Ui, rect: Rect, idx: usize, wide: bool, drawer_controls: bool, asks: &mut Asks) {
        let p = style::pal(ui);
        let Some(h) = self.history.as_ref() else { return };
        let Some(commit) = h.commits.get(idx) else { return };
        let pid = h.project;
        let web = self.ship.get(&pid).and_then(|s| s.facts.as_ref()).and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone());

        // The card, at most a part of the height (a long message scrolls).
        let max_h = (rect.height() * if wide { 0.36 } else { 0.45 }).max(96.0);
        let area = Rect::from_min_max(rect.min, pos2(rect.right(), (rect.top() + max_h).min(rect.bottom())));
        let card_bottom = ui
            .scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.set_clip_rect(area.intersect(ui.clip_rect()));
                egui::Frame::NONE
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width((area.width() - 32.0).max(80.0));
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let mut buttons = |ui: &mut Ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            // Right to left: the commit's id (copies it), then the forge.
                            if kit::button_ex(ui, kit::Kind::Ghost, Some(icons::COPY), &commit.short, true).on_hover_text(t("Copy full commit hash")).clicked() {
                                asks.copy_sha = Some(commit.hash.clone());
                            }
                            if let Some(web) = &web
                                && kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_SQUARE_OUT), web.forge.label(), true).on_hover_text(tf("Open commit on {}", &[web.forge.label()])).clicked()
                            {
                                asks.open_url = Some(web.commit_url(&commit.hash));
                            }
                        };
                        let subject_short = clip_history_text(&commit.subject, 512);
                        let title = RichText::new(subject_short.as_ref()).font(style::semibold(style::TITLE)).color(p.text);
                        if area.width() >= 380.0 {
                            egui::Sides::new().spacing(10.0).shrink_left().show(
                                ui,
                                |ui| {
                                    ui.add(egui::Label::new(title).wrap());
                                },
                                |ui| buttons(ui),
                            );
                        } else {
                            ui.add(egui::Label::new(title).wrap());
                            ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| buttons(ui)));
                        }
                        if !commit.body.is_empty() {
                            let body_short = clip_history_text(&commit.body, 16_000);
                            egui::ScrollArea::vertical().id_salt(("history-commit-body", pid, idx)).max_height(64.0).auto_shrink([false, true]).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(body_short.as_ref()).size(style::SMALL).color(p.text_muted)).wrap());
                            });
                        }
                        // Who and when, a merge, where it is, not pushed.
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 4.0);
                            if !commit.author.is_empty() {
                                ui.label(RichText::new(&commit.author).font(style::medium(style::SMALL)).color(p.text));
                            }
                            if commit.time > 0 {
                                ui.label(RichText::new(format_commit_time(commit.time)).font(style::mono(style::DATA)).color(p.text_faint));
                            }
                            if commit.parents.len() > 1 {
                                outline_pill(ui, t("Merge"), p.info);
                            }
                            for raw in filtered_refs(&commit.refs, None, false) {
                                let (label, c) = format_ref_pill(raw, &p);
                                outline_pill(ui, &label, c);
                            }
                            if commit.unpushed {
                                outline_pill(ui, t("Not pushed"), p.warn);
                            }
                        });
                    })
                    .response
                    .rect
                    .bottom()
            })
            .inner;
        ui.painter().hline(rect.x_range(), card_bottom + 0.5, Stroke::new(1.0, p.border));

        // The files bar: how many changed, + −; Open in editor, Unified | Split.
        let content = Rect::from_min_max(pos2(rect.left(), (card_bottom + 1.0).min(rect.bottom())), rect.max);
        let (adds, dels): (u32, u32) = h.files.iter().fold((0, 0), |(a, d), f| (a + f.additions.unwrap_or(0), d + f.deletions.unwrap_or(0)));
        let bar = Rect::from_min_size(content.min, vec2(content.width(), 40.0_f32.min(content.height())));
        let files_collapsed = h.files_collapsed;
        let list_collapsed = h.list_collapsed;
        let files_on_left = content.width() >= COMMIT_FILES_SIDE_MIN_W;
        let files_lo = 160.0_f32.min(content.width() * 0.38);
        let files_hi = (content.width() - 260.0).min(440.0).max(files_lo);
        let mut files_w = h.files_width.clamp(files_lo, files_hi).round();
        let show_left_col = files_on_left && !files_collapsed && !h.files.is_empty();
        let diff_avail_w = if show_left_col { (content.width() - files_w - 1.0).max(0.0) } else { content.width() };
        let split_ok = diff_avail_w >= SPLIT_MIN_W;
        let split = h.split && split_ok;
        let selected_f = h.files.get(h.selected_file);
        let inner = Rect::from_min_max(pos2(bar.left() + 12.0, bar.top()), pos2((bar.right() - 12.0).max(bar.left() + 12.0), bar.bottom()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            egui::Sides::new().spacing(8.0).shrink_left().show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if h.files_loading {
                        ui.label(RichText::new(t("Loading changed files…")).size(style::SMALL).color(p.text_faint));
                    } else {
                        if !h.files.is_empty() {
                            let toggle_icon = if files_on_left {
                                icons::SIDEBAR_SIMPLE
                            } else if files_collapsed {
                                icons::CARET_RIGHT
                            } else {
                                icons::CARET_DOWN
                            };
                            let chev = kit::icon_button_ex(
                                ui,
                                toggle_icon,
                                if files_collapsed { t("Show changed files list") } else { t("Hide changed files list") },
                                files_on_left && !files_collapsed,
                                20.0,
                            );
                            #[cfg(debug_assertions)]
                            crate::devtest::record("history-toggle-files", chev.rect);
                            if chev.clicked() {
                                asks.toggle_files_collapsed = true;
                            }
                        }
                        let count = crate::i18n::count(h.files.len(), t("1 file changed"), t("{} files changed"));
                        ui.label(RichText::new(count).font(style::medium(style::SMALL)).color(p.text));
                        ui.label(RichText::new(format!("+{adds}")).font(style::mono(style::DATA)).color(p.ok));
                        ui.label(RichText::new(format!("−{dels}")).font(style::mono(style::DATA)).color(p.err));
                    }
                },
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if drawer_controls {
                        if !list_collapsed {
                            let min_d = kit::icon_button_ex(ui, icons::CARET_DOWN, t("Minimize commit detail"), false, 22.0);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("history-toggle-detail", min_d.rect);
                            if min_d.clicked() {
                                asks.toggle_detail_collapsed = true;
                            }
                        }
                        let max_d = kit::icon_button_ex(
                            ui,
                            if list_collapsed { icons::ARROWS_IN_SIMPLE } else { icons::ARROWS_OUT_SIMPLE },
                            if list_collapsed { t("Restore commit list") } else { t("Maximize commit detail") },
                            list_collapsed,
                            22.0,
                        );
                        #[cfg(debug_assertions)]
                        crate::devtest::record("history-max-detail", max_d.rect);
                        if max_d.clicked() {
                            asks.toggle_list_collapsed = true;
                        }
                    }
                    if let Some(f) = selected_f
                        && f.kind != ChangeKind::Deleted
                        && kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_SQUARE_OUT), t("Open in editor"), true).on_hover_text(t("Open selected file in editor")).clicked()
                    {
                        asks.open_file = Some(h.root.join(&f.path));
                    }
                    if split_ok {
                        let options = [kit::Seg::new(t("Unified"), ""), kit::Seg::new(t("Split"), "")];
                        let w = kit::segmented_width(ui, &options);
                        let (sr, _) = ui.allocate_exact_size(vec2(w, kit::SEGMENTED_H), Sense::hover());
                        if let Some(i) = kit::segmented_in(ui, sr, egui::Id::new("history-split"), &options, h.split as usize) {
                            asks.split = Some(i == 1);
                        }
                    }
                },
            );
        });
        ui.painter().hline(content.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.border));

        // The changed files list: left column beside the diff when wide enough, stacked above when narrow.
        let lower = Rect::from_min_max(pos2(content.left(), bar.bottom()), content.max);
        let avail = lower.height().max(0.0);
        let row_h = review::FILE_ROW_H + 1.0;
        let natural_h = if h.files.is_empty() || avail < 24.0 {
            0.0
        } else {
            (h.files.len() as f32 * row_h + 4.0).min((avail * 0.30).clamp(row_h * 2.0 + 4.0, 180.0)).min(avail * 0.5)
        };
        let min_files_h = row_h.min(avail * 0.45);
        let max_files_h = (avail - 48.0).max(min_files_h);
        let (files_rect, diff_rect, split_y_opt, split_x_opt) = if files_on_left {
            if show_left_col {
                let col = Rect::from_min_max(lower.min, pos2(lower.left() + files_w, lower.bottom()));
                let inner_files = Rect::from_min_max(pos2(col.left() + 6.0, col.top() + 6.0), pos2((col.right() - 6.0).max(col.left() + 6.0), (col.bottom() - 6.0).max(col.top() + 6.0)));
                let dr = Rect::from_min_max(pos2(col.right() + 1.0, lower.top()), lower.max);
                ui.painter().vline(col.right() + 0.5, lower.y_range(), Stroke::new(1.0, p.border));
                (Some(inner_files), dr, None, Some(col.right()))
            } else {
                (None, lower, None, None)
            }
        } else {
            let files_h = if files_collapsed || h.files.is_empty() || avail < 24.0 {
                0.0
            } else if h.files_ratio > 0.0 {
                (avail * h.files_ratio).clamp(min_files_h, max_files_h)
            } else {
                natural_h
            };
            if files_h > 0.0 {
                let fr = Rect::from_min_size(pos2(lower.left() + 6.0, lower.top() + 4.0), vec2((lower.width() - 12.0).max(0.0), (files_h - 4.0).max(0.0)));
                let sy = lower.top() + files_h + 3.0;
                let dr = Rect::from_min_max(pos2(lower.left(), lower.top() + files_h + 6.0), lower.max);
                (Some(fr), dr, Some(sy), None)
            } else {
                (None, lower, None, None)
            }
        };

        if let Some(files) = files_rect {
            ui.scope_builder(egui::UiBuilder::new().max_rect(files), |ui| {
                ui.set_clip_rect(files.intersect(ui.clip_rect()));
                egui::ScrollArea::vertical().id_salt(("history-commit-files", pid, h.selected)).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (fi, f) in h.files.iter().enumerate() {
                        let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), review::FILE_ROW_H), Sense::click());
                        if !ui.is_rect_visible(rr) {
                            continue;
                        }
                        let on = fi == h.selected_file;
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let (folder, name) = match f.path.rsplit_once('/') {
                            Some((d, n)) => (d.to_string(), n.to_string()),
                            None => (String::new(), f.path.clone()),
                        };
                        let sub = match &f.old_path {
                            Some(old) => format!("← {old}"),
                            None => folder,
                        };
                        review::paint_file_row(
                            ui.painter(),
                            rr,
                            &review::FileRow {
                                kind: f.kind,
                                name: &name,
                                sub: &sub,
                                adds: f.additions,
                                dels: f.deletions,
                                binary: f.binary,
                                check: None,
                                box_slot: false,
                                agent: None,
                                comments: 0,
                                selected: on,
                                hovered: resp.hovered(),
                                loose: false,
                                indent: 0.0,
                            },
                            &p,
                        );
                        if resp.clicked() && !on {
                            asks.select_file = Some(fi);
                        }
                    }
                });
            });
        }

        // The diff.
        let diff_clone = h.diff.clone();
        let diff_err = h.diff_error.clone();
        let files_err = h.files_error.clone();
        let files_loading = h.files_loading;
        let files_empty = h.files.is_empty();
        let sel_idx = h.selected;
        let sel_file_idx = h.selected_file;
        let sel_path = selected_f.map(|f| f.path.clone());
        let saved_files_ratio = h.files_ratio;
        if let Some(err) = &files_err {
            centered(ui.painter(), diff_rect, err, p.err);
        } else if files_loading {
            centered(ui.painter(), diff_rect, t("Loading the diff…"), p.text_muted);
        } else if files_empty {
            centered(ui.painter(), diff_rect, t("No file changes in this commit."), p.text_muted);
        } else if let Some(path) = sel_path {
            match (&diff_clone, &diff_err) {
                (_, Some(e)) => centered(ui.painter(), diff_rect, e, p.err),
                (None, None) => centered(ui.painter(), diff_rect, t("Loading the diff…"), p.text_muted),
                (Some(d), None) if d.binary => centered(ui.painter(), diff_rect, t("Binary file: no text diff."), p.text_muted),
                (Some(d), None) if d.hunks.is_empty() => centered(ui.painter(), diff_rect, t("No text changes in this file."), p.text_muted),
                (Some(d), None) => {
                    review::diff_view(
                        ui,
                        diff_rect,
                        ("history-diff", pid, sel_idx, sel_file_idx),
                        d,
                        &path,
                        split,
                        Some(&mut self.diff_split_ratio),
                        None,
                        None,
                        None,
                    );
                }
            }
        }
        if let Some(split_x) = split_x_opt {
            #[cfg(debug_assertions)]
            crate::devtest::record("history-files-vsplit", Rect::from_min_max(pos2(split_x - 4.0, lower.top()), pos2(split_x + 4.0, lower.bottom())));
            let (changed, _) = kit::vsplit_px(
                ui,
                ("history-files-vsplit", pid),
                split_x,
                lower.y_range(),
                lower.left(),
                &mut files_w,
                files_lo,
                files_hi,
                COMMIT_FILES_W,
                false,
            );
            if changed {
                asks.set_files_width = Some(files_w);
            }
        } else if let Some(split_y) = split_y_opt
            && avail >= 56.0
        {
            let def_r = (natural_h / avail.max(1.0)).clamp(0.10, 0.70);
            let mut cur_r = if saved_files_ratio > 0.0 { saved_files_ratio } else { def_r };
            #[cfg(debug_assertions)]
            crate::devtest::record("history-files-hsplit", Rect::from_min_max(pos2(lower.left(), split_y - 4.0), pos2(lower.right(), split_y + 4.0)));
            let (changed, _) = kit::hsplit_ratio(
                ui,
                ("history-files-hsplit", pid),
                lower.x_range(),
                split_y,
                lower.top(),
                lower.bottom(),
                &mut cur_r,
                0.08,
                0.85,
                def_r,
            );
            if changed {
                asks.set_files_ratio = Some(if (cur_r - def_r).abs() < 0.001 && saved_files_ratio > 0.0 { 0.0 } else { cur_r });
            }
        }
    }

    fn apply_history_asks(&mut self, a: Asks) {
        if let Some(q) = a.query
            && let Some(h) = self.history.as_mut()
        {
            h.query = q;
        }
        if a.toggle_prs
            && let Some(h) = self.history.as_mut()
        {
            h.prs_expanded = !h.prs_expanded;
        }
        if let Some(s) = a.split {
            self.review_split = s;
            if let Some(h) = self.history.as_mut() {
                h.split = s;
            }
        }
        if a.fetch {
            self.history_fetch();
        }
        if a.reload {
            self.history_reload(false);
        }
        if a.load_more {
            self.history_reload(true);
        }
        if let Some(idx) = a.select_commit {
            self.history_select_commit(idx);
        }
        if let Some(idx) = a.select_file {
            self.history_select_file(idx);
        }
        if let Some(url) = a.open_url {
            self.actions.push(Action::OpenWeb(url));
        }
        if let Some(cmd) = a.run_in_term {
            self.actions.push(Action::TypeInTerminal(cmd));
        }
        if let Some(path) = a.open_file {
            if path.is_file() {
                self.actions.push(Action::OpenFile(path, None));
            } else {
                self.toast(t("File no longer exists in the working tree.").to_string());
            }
        }
        if let Some(sha) = a.copy_sha {
            self.ctx.copy_text(sha);
            self.toast(t("Copied.").to_string());
        }
        if let Some(tab) = a.switch_tab {
            let mut want_pr = None;
            let mut want_issue = None;
            let mut load_prs = false;
            let mut load_issues = false;
            if let Some(h) = self.history.as_mut() {
                h.tab = tab;
                match tab {
                    HistoryTab::PullRequests => {
                        if h.open_prs.is_empty() && !h.prs_loading {
                            load_prs = true;
                        } else if !h.open_prs.is_empty() && h.pr_detail.is_none() && !h.pr_detail_loading {
                            want_pr = Some(h.selected_pr.min(h.open_prs.len() - 1));
                        }
                    }
                    HistoryTab::Issues => {
                        if h.open_issues.is_empty() && !h.issues_loading {
                            load_issues = true;
                        } else if !h.open_issues.is_empty() && h.issue_detail.is_none() && !h.issue_detail_loading {
                            want_issue = Some(h.selected_issue.min(h.open_issues.len() - 1));
                        }
                    }
                    HistoryTab::Commits => {}
                }
            }
            if load_prs {
                self.history_load_open_prs();
            }
            if load_issues {
                self.history_load_open_issues();
            }
            if let Some(idx) = want_pr {
                self.history_select_pr(idx);
            }
            if let Some(idx) = want_issue {
                self.history_select_issue(idx);
            }
        }
        if let Some(idx) = a.select_pr {
            self.history_select_pr(idx);
        }
        if let Some(idx) = a.select_issue {
            self.history_select_issue(idx);
        }
        if let Some((slug, base, prompt)) = a.fix_in_worktree
            && let Some(pid) = self.history.as_ref().map(|h| h.project)
        {
            self.history_fix_in_worktree(pid, slug, base, prompt);
        }
        if let Some((pr_num, pr_title, pr_branch)) = a.fix_pr_ci
            && let Some(pid) = self.history.as_ref().map(|h| h.project)
        {
            self.ship_fix_failing_ci(pid, Some(pr_branch), Some((pr_num, pr_title)));
        }
        if a.to_terminal {
            if let Some(pid) = self.active
                && let Some(p) = self.project_mut(pid)
            {
                p.stage_view = crate::project::StageView::Terminal;
                p.prune_inactive_stage_tools();
            }
            self.focus_request = self.current_pane();
        }
        if let Some(h) = self.history.as_mut() {
            if a.toggle_list_collapsed {
                h.list_collapsed = !h.list_collapsed;
                if h.list_collapsed {
                    h.detail_collapsed = false;
                }
            }
            if a.toggle_detail_collapsed {
                h.detail_collapsed = !h.detail_collapsed;
                if h.detail_collapsed {
                    h.list_collapsed = false;
                }
            }
            if a.toggle_files_collapsed {
                h.files_collapsed = !h.files_collapsed;
            }
            if let Some(w) = a.set_list_width {
                h.list_width = w;
            }
            if let Some(r) = a.set_list_ratio {
                h.list_ratio = r;
            }
            if let Some(w) = a.set_files_width {
                h.files_width = w;
            }
            if let Some(r) = a.set_files_ratio {
                h.files_ratio = r;
            }
        }
    }

    /// Renders the `PRs` tab list and selected PR detail (with inline review comments + 1-click
    /// "Fix review comments in worktree").
    fn history_prs_tab(&mut self, ui: &mut Ui, list_rect: Option<Rect>, detail: Option<Rect>, q_low: &str, asks: &mut Asks) {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let Some(h) = self.history.as_ref() else { return };
        let pid = h.project;
        let web = self.ship.get(&pid).and_then(|s| s.facts.as_ref()).and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone());
        let has_cli = self.ship.get(&pid).is_some_and(|s| crate::ship::cli_for(web.as_ref(), &s.gh, &s.glab).is_some());

        let visible: Vec<usize> = h
            .open_prs
            .iter()
            .enumerate()
            .filter(|(_, pr)| {
                q_low.is_empty()
                    || pr.title.to_ascii_lowercase().contains(q_low)
                    || pr.branch.to_ascii_lowercase().contains(q_low)
                    || pr.author.to_ascii_lowercase().contains(q_low)
                    || pr.number.to_string().contains(q_low)
            })
            .map(|(i, _)| i)
            .collect();

        if let Some(list_rect) = list_rect {
            ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
            ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
            if web.is_none() {
                kit::empty_state_at(
                    ui,
                    list_rect,
                    icons::GIT_PULL_REQUEST,
                    t("No GitHub or GitLab remote"),
                    t("Add a GitHub or GitLab origin to browse Pull Requests and review comments."),
                    None,
                );
            } else if h.prs_signed_out {
                let cli = web.as_ref().map_or("gh", |w| w.forge.cli_name());
                if kit::empty_state_at(
                    ui,
                    list_rect,
                    icons::KEY,
                    &tf("Sign in to {} CLI", &[cli]),
                    t("Authenticate once to inspect PR review comments and fix them in a worktree."),
                    Some((Some(icons::KEY), &tf("Run {} auth login", &[cli]), None)),
                )
                .is_some_and(|r| r.clicked())
                {
                    asks.run_in_term = Some(format!("{cli} auth login"));
                }
            } else if !has_cli {
                let cli = web.as_ref().map_or("gh", |w| w.forge.cli_name());
                kit::empty_state_at(
                    ui,
                    list_rect,
                    icons::GIT_PULL_REQUEST,
                    &tf("Install {} CLI", &[cli]),
                    t("TernaryCode uses your local gh / glab CLI to fetch PRs and review comments."),
                    None,
                );
            } else if h.prs_loading && h.open_prs.is_empty() {
                centered(ui.painter(), list_rect, t("Loading open pull requests…"), p.text_muted);
            } else if visible.is_empty() {
                kit::empty_state_at(ui, list_rect, icons::CHECK_CIRCLE, t("No open pull requests"), t("Open PRs on this repository appear here."), None);
            } else {
                egui::ScrollArea::vertical().id_salt(("history-prs-list", pid)).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let prefix = web.as_ref().map_or("#", |w| w.forge.request_prefix());
                    for &idx in &visible {
                        let pr = &h.open_prs[idx];
                        let selected = idx == h.selected_pr;
                        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("history-pr:{}", pr.number), row);
                        if !ui.is_rect_visible(row) {
                            continue;
                        }
                        if selected {
                            ui.painter().rect_filled(row, CornerRadius::same(8), p.accent_tint);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(row, CornerRadius::same(8), p.hover);
                        }
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let (icon, color, fill) = match pr.checks {
                            Checks::Passed => (icons::CHECK_CIRCLE, p.ok, true),
                            Checks::Failed => (icons::X_CIRCLE, p.err, true),
                            Checks::Pending => (icons::CIRCLE_NOTCH, p.info, false),
                            Checks::None => (icons::GIT_PULL_REQUEST, if pr.state == PrState::Draft { p.text_faint } else { p.accent_text }, false),
                        };
                        ui.painter().text(pos2(row.left() + 14.0, row.top() + 17.0), Align2::CENTER_CENTER, icon, if fill { style::icon_fill(13.0) } else { style::icon_font(13.0) }, color);
                        let num_s = format!("{prefix}{}", pr.number);
                        let ng = ui.painter().layout_no_wrap(num_s, style::mono(style::DATA), p.accent_text);
                        let nw = ng.size().x;
                        ui.painter().galley(pos2(row.left() + 28.0, row.top() + 17.0 - ng.size().y / 2.0), ng, p.accent_text);
                        let tx = row.left() + 28.0 + nw + 6.0;
                        let mut tj = egui::text::LayoutJob::simple_singleline(pr.title.clone(), style::medium(style::SMALL), p.text);
                        tj.wrap = egui::text::TextWrapping::truncate_at_width((row.right() - 10.0 - tx).max(24.0));
                        let tg = ui.painter().layout_job(tj);
                        ui.painter().galley(pos2(tx, row.top() + 17.0 - tg.size().y / 2.0), tg, p.text);
                        let meta = if pr.author.is_empty() {
                            pr.branch.clone()
                        } else {
                            format!("{} · @{}", pr.branch, pr.author)
                        };
                        let mut mj = egui::text::LayoutJob::simple_singleline(meta, style::mono(style::DATA), p.text_faint);
                        mj.wrap = egui::text::TextWrapping::truncate_at_width((row.right() - 10.0 - (row.left() + 28.0)).max(24.0));
                        let mg = ui.painter().layout_job(mj);
                        ui.painter().galley(pos2(row.left() + 28.0, row.bottom() - 15.0 - mg.size().y / 2.0), mg, p.text_faint);
                        if resp.clicked() {
                            asks.select_pr = Some(idx);
                        }
                    }
                });
            }
        });
        }

        // Right detail pane for selected PR.
        if let Some(detail) = detail {
        ui.scope_builder(egui::UiBuilder::new().max_rect(detail), |ui| {
            ui.set_clip_rect(detail.intersect(ui.clip_rect()));
            if h.pr_detail_loading {
                centered(ui.painter(), detail, t("Loading pull request & review comments…"), p.text_muted);
            } else if let Some(err) = &h.pr_detail_error {
                centered(ui.painter(), detail, err, p.err);
            } else if let Some(pr) = &h.pr_detail {
                egui::ScrollArea::vertical().id_salt(("history-pr-detail", pid, pr.number)).auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((detail.width() - 32.0).max(160.0));
                            ui.spacing_mut().item_spacing.y = 10.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("#{}", pr.number)).font(style::mono_semibold(style::TITLE)).color(p.accent_text));
                                ui.label(RichText::new(&pr.title).font(style::semibold(style::TITLE)).color(p.text));
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if !pr.branch.is_empty() {
                                    ui.label(RichText::new(format!("{} → {}", pr.branch, pr.base)).font(style::mono(style::DATA)).color(p.text_muted));
                                }
                                if !pr.author.is_empty() {
                                    ui.label(RichText::new(format!("@{}", pr.author)).size(style::SMALL).color(p.text_faint));
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let total_comments = pr.review_comments.len() + pr.comments.len();
                                let cta = if total_comments > 0 {
                                    t("Fix review comments in worktree")
                                } else {
                                    t("Work on PR in worktree")
                                };
                                let fix = kit::button_ex(ui, kit::Kind::Primary, Some(icons::GIT_FORK), cta, false);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("history-pr-fix-wt", fix.rect);
                                if fix.clicked() {
                                    let slug = crate::history::slugify_worktree_topic("pr", pr.number, &pr.title);
                                    let prompt = crate::history::format_pr_comments_worktree_prompt(pr);
                                    let base = (!pr.branch.is_empty()).then(|| pr.branch.clone());
                                    asks.fix_in_worktree = Some((slug, base, prompt));
                                }
                                let pr_ci_failed = h
                                    .open_prs
                                    .iter()
                                    .find(|item| item.number == pr.number)
                                    .is_some_and(|item| item.checks == Checks::Failed);
                                if pr_ci_failed && has_cli && !pr.branch.is_empty() {
                                    let ci_btn = kit::button_ex(
                                        ui,
                                        kit::Kind::DangerFilled,
                                        Some(icons::WRENCH),
                                        t("Fix failing CI in worktree"),
                                        false,
                                    );
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record("history-pr-fix-ci", ci_btn.rect);
                                    if ci_btn.clicked() {
                                        asks.fix_pr_ci = Some((pr.number, pr.title.clone(), pr.branch.clone()));
                                    }
                                }
                                if !pr.url.is_empty()
                                    && kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_SQUARE_OUT), t("Open"), false).clicked()
                                {
                                    asks.open_url = Some(pr.url.clone());
                                }
                            });

                            if !pr.review_comments.is_empty() {
                                ui.label(
                                    RichText::new(tf("Inline review comments ({})", &[&pr.review_comments.len().to_string()]))
                                        .font(style::semibold(style::BODY))
                                        .color(p.text),
                                );
                                for c in &pr.review_comments {
                                    egui::Frame::new()
                                        .fill(style::tint(p.accent, dark))
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(style::RADIUS))
                                        .inner_margin(egui::Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width((detail.width() - 56.0).max(140.0));
                                                let loc = match c.line {
                                                    Some(n) => format!("{}:{n}", c.path),
                                                    None => c.path.clone(),
                                                };
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(RichText::new(loc).font(style::mono_semibold(style::DATA)).color(p.accent_text));
                                                    if !c.author.is_empty() {
                                                        ui.label(RichText::new(format!("@{}", c.author)).size(style::SMALL).color(p.text_faint));
                                                    }
                                                });
                                                ui.add_space(4.0);
                                                ui.add(egui::Label::new(RichText::new(clip_history_text(&c.body, 2_000).as_ref()).size(style::SMALL).color(p.text)).wrap());
                                            });
                                        });
                                }
                            }
                            if !pr.comments.is_empty() {
                                ui.label(
                                    RichText::new(tf("Discussion ({})", &[&pr.comments.len().to_string()]))
                                        .font(style::semibold(style::BODY))
                                        .color(p.text),
                                );
                                for c in &pr.comments {
                                    egui::Frame::new()
                                        .fill(p.surface)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(style::RADIUS))
                                        .inner_margin(egui::Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width((detail.width() - 56.0).max(140.0));
                                                if !c.author.is_empty() {
                                                    ui.label(RichText::new(format!("@{}", c.author)).font(style::medium(style::DATA)).color(p.text_muted));
                                                    ui.add_space(2.0);
                                                }
                                                ui.add(egui::Label::new(RichText::new(clip_history_text(&c.body, 2_000).as_ref()).size(style::SMALL).color(p.text)).wrap());
                                            });
                                        });
                                }
                            }
                            if !pr.body.trim().is_empty() {
                                ui.label(RichText::new(t("Description")).font(style::semibold(style::BODY)).color(p.text));
                                egui::Frame::new()
                                    .fill(p.inset)
                                    .corner_radius(CornerRadius::same(style::RADIUS))
                                    .inner_margin(egui::Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width((detail.width() - 56.0).max(140.0));
                                            ui.add(egui::Label::new(RichText::new(clip_history_text(pr.body.trim(), 6_000).as_ref()).size(style::SMALL).color(p.text_muted)).wrap());
                                        });
                                    });
                            }
                        });
                    });
                });
            } else {
                centered(ui.painter(), detail, t("Select a pull request to inspect review comments."), p.text_muted);
            }
        });
        }
    }

    /// Renders the `Issues` tab list and selected Issue detail (with 1-click "Fix in worktree").
    fn history_issues_tab(&mut self, ui: &mut Ui, list_rect: Option<Rect>, detail: Option<Rect>, q_low: &str, asks: &mut Asks) {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let Some(h) = self.history.as_ref() else { return };
        let pid = h.project;
        let web = self.ship.get(&pid).and_then(|s| s.facts.as_ref()).and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone());
        let has_cli = self.ship.get(&pid).is_some_and(|s| crate::ship::cli_for(web.as_ref(), &s.gh, &s.glab).is_some());

        let visible: Vec<usize> = h
            .open_issues
            .iter()
            .enumerate()
            .filter(|(_, iss)| {
                q_low.is_empty()
                    || iss.title.to_ascii_lowercase().contains(q_low)
                    || iss.author.to_ascii_lowercase().contains(q_low)
                    || iss.number.to_string().contains(q_low)
                    || iss.labels.iter().any(|l| l.to_ascii_lowercase().contains(q_low))
            })
            .map(|(i, _)| i)
            .collect();

        if let Some(list_rect) = list_rect {
        ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
            ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
            if web.is_none() {
                kit::empty_state_at(
                    ui,
                    list_rect,
                    icons::BUG,
                    t("No GitHub or GitLab remote"),
                    t("Add a GitHub or GitLab origin to browse Issues and launch Fix in worktree."),
                    None,
                );
            } else if h.issues_signed_out {
                let cli = web.as_ref().map_or("gh", |w| w.forge.cli_name());
                if kit::empty_state_at(
                    ui,
                    list_rect,
                    icons::KEY,
                    &tf("Sign in to {} CLI", &[cli]),
                    t("Authenticate once to load issues and fix them in an isolated worktree."),
                    Some((Some(icons::KEY), &tf("Run {} auth login", &[cli]), None)),
                )
                .is_some_and(|r| r.clicked())
                {
                    asks.run_in_term = Some(format!("{cli} auth login"));
                }
            } else if !has_cli {
                let cli = web.as_ref().map_or("gh", |w| w.forge.cli_name());
                kit::empty_state_at(
                    ui,
                    list_rect,
                    icons::BUG,
                    &tf("Install {} CLI", &[cli]),
                    t("TernaryCode uses your local gh / glab CLI to fetch repository issues."),
                    None,
                );
            } else if h.issues_loading && h.open_issues.is_empty() {
                centered(ui.painter(), list_rect, t("Loading open issues…"), p.text_muted);
            } else if visible.is_empty() {
                kit::empty_state_at(ui, list_rect, icons::CHECK_CIRCLE, t("No open issues"), t("Open issues on this repository appear here."), None);
            } else {
                egui::ScrollArea::vertical().id_salt(("history-issues-list", pid)).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for &idx in &visible {
                        let iss = &h.open_issues[idx];
                        let selected = idx == h.selected_issue;
                        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("history-issue:{}", iss.number), row);
                        if !ui.is_rect_visible(row) {
                            continue;
                        }
                        if selected {
                            ui.painter().rect_filled(row, CornerRadius::same(8), p.accent_tint);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(row, CornerRadius::same(8), p.hover);
                        }
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        ui.painter().text(pos2(row.left() + 14.0, row.top() + 17.0), Align2::CENTER_CENTER, icons::BUG, style::icon_font(13.0), p.ok);
                        let num_s = format!("#{}", iss.number);
                        let ng = ui.painter().layout_no_wrap(num_s, style::mono(style::DATA), p.accent_text);
                        let nw = ng.size().x;
                        ui.painter().galley(pos2(row.left() + 28.0, row.top() + 17.0 - ng.size().y / 2.0), ng, p.accent_text);
                        let tx = row.left() + 28.0 + nw + 6.0;
                        let mut tj = egui::text::LayoutJob::simple_singleline(iss.title.clone(), style::medium(style::SMALL), p.text);
                        tj.wrap = egui::text::TextWrapping::truncate_at_width((row.right() - 10.0 - tx).max(24.0));
                        let tg = ui.painter().layout_job(tj);
                        ui.painter().galley(pos2(tx, row.top() + 17.0 - tg.size().y / 2.0), tg, p.text);
                        let mut sub = Vec::new();
                        if !iss.labels.is_empty() {
                            sub.push(iss.labels.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
                        }
                        if !iss.author.is_empty() {
                            sub.push(format!("@{}", iss.author));
                        }
                        let meta = sub.join(" · ");
                        if !meta.is_empty() {
                            let mut mj = egui::text::LayoutJob::simple_singleline(meta, style::mono(style::DATA), p.text_faint);
                            mj.wrap = egui::text::TextWrapping::truncate_at_width((row.right() - 10.0 - (row.left() + 28.0)).max(24.0));
                            let mg = ui.painter().layout_job(mj);
                            ui.painter().galley(pos2(row.left() + 28.0, row.bottom() - 15.0 - mg.size().y / 2.0), mg, p.text_faint);
                        }
                        if resp.clicked() {
                            asks.select_issue = Some(idx);
                        }
                    }
                });
            }
        });
        }

        // Right detail pane for selected Issue.
        if let Some(detail) = detail {
        ui.scope_builder(egui::UiBuilder::new().max_rect(detail), |ui| {
            ui.set_clip_rect(detail.intersect(ui.clip_rect()));
            if h.issue_detail_loading {
                centered(ui.painter(), detail, t("Loading issue details…"), p.text_muted);
            } else if let Some(err) = &h.issue_detail_error {
                centered(ui.painter(), detail, err, p.err);
            } else if let Some(iss) = &h.issue_detail {
                egui::ScrollArea::vertical().id_salt(("history-issue-detail", pid, iss.number)).auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((detail.width() - 32.0).max(160.0));
                            ui.spacing_mut().item_spacing.y = 10.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("#{}", iss.number)).font(style::mono_semibold(style::TITLE)).color(p.ok));
                                ui.label(RichText::new(&iss.title).font(style::semibold(style::TITLE)).color(p.text));
                            });
                            if !iss.labels.is_empty() || !iss.author.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    for lbl in &iss.labels {
                                        egui::Frame::new()
                                            .fill(style::tint(p.accent, dark))
                                            .corner_radius(CornerRadius::same(4))
                                            .inner_margin(egui::Margin::symmetric(6, 2))
                                            .show(ui, |ui| {
                                                ui.label(RichText::new(lbl).font(style::mono(style::DATA)).color(p.accent_text));
                                            });
                                    }
                                    if !iss.author.is_empty() {
                                        ui.label(RichText::new(format!("@{}", iss.author)).size(style::SMALL).color(p.text_faint));
                                    }
                                });
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let fix = kit::button_ex(ui, kit::Kind::Primary, Some(icons::GIT_FORK), t("Fix in worktree"), false);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("history-issue-fix-wt", fix.rect);
                                if fix.clicked() {
                                    let slug = crate::history::slugify_worktree_topic("issue", iss.number, &iss.title);
                                    let prompt = crate::history::format_issue_worktree_prompt(iss);
                                    asks.fix_in_worktree = Some((slug, None, prompt));
                                }
                                if !iss.url.is_empty()
                                    && kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_SQUARE_OUT), t("Open"), false).clicked()
                                {
                                    asks.open_url = Some(iss.url.clone());
                                }
                            });

                            ui.label(RichText::new(t("Description")).font(style::semibold(style::BODY)).color(p.text));
                            egui::Frame::new()
                                .fill(p.inset)
                                .corner_radius(CornerRadius::same(style::RADIUS))
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width((detail.width() - 56.0).max(140.0));
                                        let body = if iss.body.trim().is_empty() {
                                            t("No description provided.")
                                        } else {
                                            iss.body.trim()
                                        };
                                        ui.add(egui::Label::new(RichText::new(clip_history_text(body, 6_000).as_ref()).size(style::SMALL).color(p.text)).wrap());
                                    });
                                });

                            if !iss.comments.is_empty() {
                                ui.label(
                                    RichText::new(tf("Comments ({})", &[&iss.comments.len().to_string()]))
                                        .font(style::semibold(style::BODY))
                                        .color(p.text),
                                );
                                for c in &iss.comments {
                                    egui::Frame::new()
                                        .fill(p.surface)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(CornerRadius::same(style::RADIUS))
                                        .inner_margin(egui::Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width((detail.width() - 56.0).max(140.0));
                                                if !c.author.is_empty() {
                                                    ui.label(RichText::new(format!("@{}", c.author)).font(style::medium(style::DATA)).color(p.text_muted));
                                                    ui.add_space(2.0);
                                                }
                                                ui.add(egui::Label::new(RichText::new(clip_history_text(&c.body, 2_000).as_ref()).size(style::SMALL).color(p.text)).wrap());
                                            });
                                        });
                                }
                            }
                        });
                    });
                });
            } else {
                centered(ui.painter(), detail, t("Select an issue to inspect or fix in a worktree."), p.text_muted);
            }
        });
        }
    }
}

/// One commit on the rail (56 high): its dot (HEAD filled in the accent, not pushed an amber ring,
/// others a quiet ring), the subject and how long ago, then its id, where it is, "local" and who.
#[allow(clippy::too_many_arguments)]
fn paint_commit_row(painter: &egui::Painter, row: Rect, c: &tc_git::history::CommitEntry, selected: bool, hovered: bool, first: bool, last: bool, p: &style::Palette, dark: bool) {
    if selected {
        painter.rect_filled(row, CornerRadius::same(8), p.accent_tint);
    } else if hovered {
        painter.rect_filled(row, CornerRadius::same(8), p.hover);
    }
    // The rail, broken around the dot.
    let rx = row.left() + 6.0 + 7.5;
    let dot = pos2(rx, row.top() + 18.5);
    let stroke = Stroke::new(1.0, p.border_strong);
    if !first {
        painter.vline(rx, row.top()..=(dot.y - 6.5), stroke);
    }
    if !last {
        painter.vline(rx, (dot.y + 6.5)..=row.bottom(), stroke);
    }
    let head = c.refs.iter().any(|r| r == "HEAD" || r.starts_with("HEAD -> "));
    match (head, c.unpushed) {
        (true, true) => {
            painter.circle_filled(dot, 4.5, p.accent);
            painter.circle_stroke(dot, 4.5, Stroke::new(2.0, p.warn));
        }
        (true, false) => {
            painter.circle_filled(dot, 4.5, p.accent);
        }
        (false, true) => {
            painter.circle_stroke(dot, 3.5, Stroke::new(2.0, p.warn));
        }
        (false, false) => {
            painter.circle_stroke(dot, 3.75, Stroke::new(1.5, p.border_heavy));
        }
    }
    // Line 1: the subject, how long ago.
    let x = row.left() + 6.0 + 16.0 + 8.0;
    let right = row.right() - 10.0;
    let y1 = row.top() + 10.0 + 8.0;
    let age = painter.layout_no_wrap(short_age(c.time), style::mono(style::DATA), p.text_faint);
    let aw = age.size().x;
    painter.galley(pos2(right - aw, y1 - age.size().y / 2.0), age, p.text_faint);
    let font = if selected { style::medium(style::SMALL) } else { egui::FontId::proportional(style::SMALL) };
    let mut job = egui::text::LayoutJob::simple_singleline(c.subject.clone(), font, p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - aw - 8.0 - x).max(20.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x, y1 - g.size().y / 2.0), g, p.text);
    // Line 2: the id, where it is (two at most), local, who.
    let y2 = y1 + 16.0 + 4.0;
    let mono = style::mono(style::DATA);
    let sha = painter.layout_no_wrap(c.short.clone(), mono.clone(), p.accent_text);
    let mut bx = x + sha.size().x + 6.0;
    painter.galley(pos2(x, y2 - sha.size().y / 2.0), sha, p.accent_text);
    let head_branch = c.refs.iter().find_map(|r| r.strip_prefix("HEAD -> "));
    let mut pills: Vec<(String, Color32)> = filtered_refs(&c.refs, head_branch, true).into_iter().take(2).map(|r| format_ref_pill(r, p)).collect();
    if c.unpushed {
        pills.push((t("local").to_string(), p.warn));
    }
    for (label, col) in pills {
        let max_w = (right - 24.0 - bx).min(120.0);
        if max_w < 28.0 {
            break;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(label, mono.clone(), col);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_w - 10.0);
        let g = painter.layout_job(job);
        let r = Rect::from_min_size(pos2(bx, y2 - 8.0), vec2(g.size().x + 10.0, 16.0));
        painter.rect_filled(r, CornerRadius::same(4), style::tint(col, dark));
        painter.galley(pos2(r.left() + 5.0, y2 - g.size().y / 2.0), g, col);
        bx = r.right() + 6.0;
    }
    if right - bx > 24.0 && !c.author.is_empty() {
        let mut job = egui::text::LayoutJob::simple_singleline(c.author.clone(), egui::FontId::proportional(style::SMALL), p.text_faint);
        job.wrap = egui::text::TextWrapping::truncate_at_width(right - bx);
        let g = painter.layout_job(job);
        painter.galley(pos2(bx, y2 - g.size().y / 2.0), g, p.text_faint);
    }
}

/// A word in an outline the colour of its text (Not pushed, Merge, a branch): 18 high.
fn outline_pill(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), style::mono(style::DATA), color);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 18.0), Sense::hover());
    ui.painter().rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0, color), StrokeKind::Inside);
    ui.painter().galley(pos2(rect.left() + 6.0, rect.center().y - g.size().y / 2.0), g, color);
    resp
}

/// `add` in a child of `ui` over `rect`, a place already taken (the parent's layout is left
/// alone).
fn place<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    add(&mut child)
}

/// "45s", "9m", "2h", "3d" since a Unix time: the short age of the commit list.
fn short_age(t: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let s = (now - t).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86_400)
    }
}

/// Leaves out the noisy `origin/HEAD` / `*/HEAD -> ...` refs (and in a row, `origin/<head>`).
fn filtered_refs<'a>(refs: &'a [String], head_branch: Option<&str>, compact: bool) -> Vec<&'a str> {
    refs.iter()
        .map(String::as_str)
        .filter(|r| {
            if r.ends_with("/HEAD") || r.contains("/HEAD -> ") {
                return false;
            }
            if compact
                && let Some(b) = head_branch
                && let Some((_, tail)) = r.split_once('/')
                && tail == b
            {
                return false;
            }
            true
        })
        .collect()
}

/// A wrapped message in the middle of `rect`.
fn centered(painter: &egui::Painter, rect: Rect, text: &str, color: Color32) {
    let g = painter.layout(text.to_string(), egui::FontId::proportional(style::BODY), color, (rect.width() - 28.0).max(60.0));
    let sz = g.size();
    painter.with_clip_rect(rect.intersect(painter.clip_rect())).galley(pos2(rect.center().x - sz.x / 2.0, rect.center().y - sz.y / 2.0), g, color);
}

/// A git ref (`HEAD -> main`, `HEAD`, `origin/main`, `tag: v0.2.3`) as a pill's word and colour:
/// branches in the accent, remotes blue, tags amber.
fn format_ref_pill(raw: &str, p: &style::Palette) -> (String, Color32) {
    if raw == "HEAD" {
        ("HEAD".to_string(), p.accent_text)
    } else if let Some(branch) = raw.strip_prefix("HEAD -> ") {
        (branch.to_string(), p.accent_text)
    } else if let Some(tag) = raw.strip_prefix("tag: ") {
        (tag.to_string(), p.warn)
    } else if raw.contains('/') {
        (raw.to_string(), p.info)
    } else {
        (raw.to_string(), p.accent_text)
    }
}

/// When a commit was made: "Today 14:03 · 2 min ago", "Yesterday 09:12 · 1 d ago", else
/// "2026-11-20 14:03 · 3 d ago".
fn format_commit_time(unix: i64) -> String {
    let age = tf("{} ago", &[&review::unix_age(unix)]);
    let Some(dt) = chrono::DateTime::from_timestamp(unix, 0) else { return age };
    let local = dt.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let day = local.date_naive();
    let when = if day == today {
        tf("Today {}", &[&local.format("%H:%M").to_string()])
    } else if today.pred_opt() == Some(day) {
        tf("Yesterday {}", &[&local.format("%H:%M").to_string()])
    } else {
        local.format("%Y-%m-%d %H:%M").to_string()
    };
    format!("{when} · {age}")
}

/// Height of the top commit list when History is stacked vertically in a narrow panel.
fn stacked_split_h_with(body_h: f32, ratio: f32) -> f32 {
    let body_h = body_h.max(0.0);
    let hi = (body_h - 90.0).max(80.0).min(body_h);
    let lo = 120.0_f32.min(body_h * 0.5).min(hi);
    (body_h * ratio.clamp(0.14, 0.86)).clamp(lo, hi)
}

#[cfg(test)]
fn stacked_split_h(body_h: f32) -> f32 {
    stacked_split_h_with(body_h, 0.46)
}

#[cfg(test)]
mod tests {
    use super::{stacked_split_h, stacked_split_h_with};

    #[test]
    fn stacked_split_never_panics_across_heights() {
        for h in [0.0, 1.0, 50.0, 120.0, 180.0, 200.0, 250.0, 350.0, 400.0, 420.0, 600.0, 1200.0] {
            let y = stacked_split_h(h);
            assert!(y >= 0.0 && y <= h, "height={h} produced y={y}");
            for r in [0.0, 0.14, 0.42, 0.86, 1.0] {
                let y2 = stacked_split_h_with(h, r);
                assert!(y2 >= 0.0 && y2 <= h, "height={h} ratio={r} produced y={y2}");
            }
        }
    }
}
