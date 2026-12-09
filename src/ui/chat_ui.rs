//! Modern minimalist Hybrid Agent Chat UI (egui native — Linear × T3 Code × Codex Desktop).
//!
//! Zero AI-slop cards, zero colored left accent stripes, zero native boxy dropdowns:
//! - Razor-clean animated sliding pill switch (`[Chat | Terminal]`) in the Center Stage strip.
//! - Pixel-aligned centered editorial feed with snug measured user bubbles, collapsible hairline
//!   activity timeline & inline diffs, clean Markdown (headings, lists, code frames), and crisp
//!   legibility across Obsidian Dark, Warm Paper Light, Tokyo Night, and Glass/Wallpaper themes.
//! - Sculptural floating composer dock with fused upper Approval / Question tray
//!   (keyboard-first `1` / `2` / `3` / `Esc`), focused Model selector popover for the pane's agent,
//!   monochrome 4-bar hairline effort meter + sliding popover, quiet mode selector, and circular
//!   Send/Stop button.
//! - Monochrome frosted Mid-Turn Switch Confirmation Sheet when switching while an agent is busy.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, Layout, Margin,
    Order, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, pos2,
    vec2,
};
use tc_chat::{
    ApprovalDecision, ChatAttachment, ChatItem, ContextUsage, PendingApproval, PendingQuestion,
    PlanStepStatus, QuestionSubmitMode, ToolKind, ToolStatus, TurnMetrics, TurnState,
    effort_full_label, effort_meter_level, effort_short_label, format_cost_usd, format_duration_ms,
    format_tokens, terminal_handoff_command,
};
use tc_core::PaneId;
use tc_core::agent::AgentKind;
use tc_core::model::PaneMode;

use crate::actions::Action;
use crate::app::App;
use crate::chat::{ChatPopover, ChatSession};
use crate::i18n::t;
use crate::ui::chat_autocomplete::{
    self, CommandCandidate, ComposerTrigger, FileCandidate, ResolvedLink,
};
use crate::ui::{agent_logo, icons, style};

const MAX_COL_W: f32 = 720.0;

/// Calibrated elevated dock fill: stays legible and crisp even over textured Glass/Image wallpapers.
fn dock_surface_fill(p: &style::Palette) -> Color32 {
    let dark = p.is_dark();
    if style::is_translucent() {
        let base = style::opaque_palette(dark).surface;
        let alpha = if dark { 232 } else { 244 };
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha)
    } else {
        p.surface
    }
}

/// Calibrated user-bubble fill: calm neutral pill on solid themes, crisp frosted charcoal/stone on wallpapers.
fn user_bubble_fill(p: &style::Palette) -> Color32 {
    let dark = p.is_dark();
    if style::is_translucent() {
        if dark {
            Color32::from_rgba_unmultiplied(36, 37, 44, 212)
        } else {
            Color32::from_rgba_unmultiplied(234, 232, 226, 226)
        }
    } else if dark {
        Color32::from_rgb(
            p.surface.r().saturating_add(7),
            p.surface.g().saturating_add(7),
            p.surface.b().saturating_add(9),
        )
    } else {
        p.inset
    }
}

/// Calibrated code/diff block fill so code stays sharply legible over Glass/Image wallpapers.
fn code_surface_fill(p: &style::Palette) -> Color32 {
    let dark = p.is_dark();
    if style::is_translucent() {
        let base = style::opaque_palette(dark).inset;
        let alpha = if dark { 218 } else { 236 };
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha)
    } else {
        p.inset
    }
}

impl App {
    /// Renders a pure Agent Chat pane inside `rect` (Center Stage or split pane).
    pub(crate) fn chat_pane_ui(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        rect: Rect,
        is_focused: bool,
    ) {
        // Lazily initialize ChatSession & spawn driver on first view.
        self.ensure_chat_session(pane_id);
        if self
            .chats
            .get(&pane_id)
            .is_some_and(|c| c.driver.is_none() && c.last_error.is_none() && !c.handoff_syncing)
        {
            self.ensure_chat_driver(pane_id);
        }

        let p = style::pal(ui);
        let dark = p.is_dark();

        // Click anywhere in pane to focus it.
        if ui.input(|i| i.pointer.primary_pressed())
            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| rect.contains(pos))
            && !is_focused
        {
            self.actions.push(Action::FocusPane(pane_id));
        }

        // Handle keyboard shortcuts for Approval / Question cards.
        let composer_id = Id::new(("chat-composer", pane_id));
        let composer_focused = ui.ctx().memory(|m| m.has_focus(composer_id));
        let composer_empty = self
            .chats
            .get(&pane_id)
            .is_none_or(|c| c.composer_text.is_empty());

        let body = rect;

        // Handle OS drag-and-drop of images or workspace files onto this Chat pane.
        let is_dragging_files = ui.input(|i| !i.raw.hovered_files.is_empty());
        let dropped_paths: Vec<std::path::PathBuf> = if is_focused
            || ui.input(|i| i.pointer.hover_pos().is_some_and(|pos| rect.contains(pos)))
        {
            ui.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            })
        } else {
            Vec::new()
        };
        if !dropped_paths.is_empty() {
            self.chat_attach_paths(pane_id, dropped_paths);
        }

        // Compute centered column geometry in pure f32 (used identically by feed, card & composer!).
        let max_inner = (body.width() - 16.0).max(120.0);
        let col_w = (body.width() - 40.0).clamp(120.0, MAX_COL_W).min(max_inner);
        let side_pad = ((body.width() - col_w) * 0.5).max(0.0);
        let col_left = body.left() + side_pad;
        let col_right = col_left + col_w;

        // Measure composer input height, optional attachment chip strip & optional floating Action Card.
        let (approval, question, input_height, has_attachments, has_img_attachments, has_handoff) = self
            .chats
            .get(&pane_id)
            .map(|c| {
                let wrap_w = (col_w - 32.0).max(88.0);
                let text_for_measure = if c.composer_text.is_empty() {
                    "A".to_string()
                } else {
                    c.composer_text.clone()
                };
                let g = ui
                    .painter()
                    .layout(text_for_measure, FontId::proportional(14.0), p.text, wrap_w);
                let ih = (g.size().y + 6.0).clamp(24.0, 144.0);
                (
                    c.pending_approval.clone(),
                    c.pending_question.clone(),
                    ih,
                    !c.attachments.is_empty(),
                    c.attachments.iter().any(|a| a.is_image),
                    c.pending_handoff.is_some(),
                )
            })
            .unwrap_or((None, None, 39.0, false, false, false));

        // Sleek, spacious composer framing — automatically switches toolbar to 2 tidy rows in narrow split panes!
        let narrow_bar = (col_w - 24.0) < 340.0;
        let bar_h = if narrow_bar { 58.0 } else { 30.0 };
        let chips_h = if has_img_attachments {
            50.0
        } else if has_attachments {
            34.0
        } else {
            0.0
        };
        let min_composer_h = if narrow_bar { 106.0 } else { 78.0 };
        let composer_h = (11.0 + chips_h + input_height + 3.0 + bar_h + 8.0)
            .clamp(min_composer_h, (body.height() * 0.52).max(min_composer_h));
        let bottom_margin = 14.0;

        let composer_rect = Rect::from_min_max(
            pos2(col_left, (body.bottom() - bottom_margin - composer_h).max(body.top() + 40.0)),
            pos2(col_right, body.bottom() - bottom_margin),
        );

        // Optional stacked floating trays cleanly above composer:
        //   [Plan Checklist] -> [Approval / Question Card] -> [Queued Prompts] -> [Handover Strip] -> [Composer]
        let card_gap = 8.0;
        let (has_queued, queued_count, has_plan, plan_collapsed, plan_len, active_q_step) = self
            .chats
            .get(&pane_id)
            .map(|c| {
                (
                    !c.queued_prompts.is_empty(),
                    c.queued_prompts.len(),
                    !c.plan.is_empty(),
                    c.plan_collapsed,
                    c.plan.len(),
                    c.question_draft.active_step,
                )
            })
            .unwrap_or((false, 0, false, false, 0, 0));

        let mut stack_top = composer_rect.top();

        // 0. Subtle cross-provider Handover Context strip right above the composer
        let handoff_rect = if has_handoff && stack_top - 32.0 > body.top() + 24.0 {
            let hh = 26.0;
            let h_gap = 5.0;
            let inset_x = 8.0_f32.min((col_w - 140.0).max(0.0) * 0.5);
            let r = Rect::from_min_max(
                pos2(col_left + inset_x, stack_top - h_gap - hh),
                pos2(col_right - inset_x, stack_top - h_gap),
            );
            stack_top = r.top();
            Some(r)
        } else {
            None
        };

        // A. Queued prompts shelf (tucked sleekly right above the composer when non-empty)
        let queued_rect = if has_queued {
            let visible_rows = queued_count.min(3) as f32;
            let qh = (22.0 + visible_rows * 26.0 + 6.0).min((body.height() * 0.22).max(54.0));
            let q_gap = 4.0;
            let inset_x = 10.0_f32.min((col_w - 160.0).max(0.0) * 0.5);
            let top = (stack_top - q_gap - qh).max(body.top() + 20.0);
            let r = Rect::from_min_max(
                pos2(col_left + inset_x, top),
                pos2(col_right - inset_x, stack_top - q_gap),
            );
            stack_top = r.top();
            Some(r)
        } else {
            None
        };

        // B. Independent floating Approval / Question card (self-measured height — zero clipping!)
        let card_key_and_est: Option<(Id, f32)> = if let Some(ref app) = approval {
            let cmd_wrap_w = (col_w - 32.0 - 28.0).max(120.0);
            let cmd_g = ui
                .painter()
                .layout(format!("$ {}", app.detail.trim()), style::mono(12.0), p.text, cmd_wrap_w);
            let est = (16.0 + 22.0 + 10.0 + (cmd_g.size().y.ceil() + 22.0).clamp(40.0, 100.0) + 12.0 + 32.0 + 16.0)
                .clamp(146.0, 260.0);
            Some((Id::new(("chat-card-h-app", pane_id, &app.request_id)), est))
        } else if let Some(ref q) = question {
            let step = active_q_step.min(q.questions.len().saturating_sub(1));
            let opt_n = q.questions.get(step).map_or(1, |qi| qi.options.len().clamp(1, 6));
            let extra_chrome = if q.questions.len() > 1 { 82.0 } else if q.questions.get(step).is_some_and(|qi| qi.multi_select) { 52.0 } else { 10.0 };
            let est = (32.0 + 26.0 + extra_chrome + opt_n as f32 * 44.0).clamp(160.0, 420.0);
            Some((Id::new(("chat-card-h-q", pane_id, &q.request_id, step)), est))
        } else {
            None
        };

        let mut card_max_h = 260.0_f32;
        let card_rect = card_key_and_est.map(|(cid, est)| {
            let measured = ui.ctx().data(|d| d.get_temp::<f32>(cid)).unwrap_or(est);
            let max_card_h = (stack_top - body.top() - card_gap - 36.0).max(140.0);
            card_max_h = max_card_h;
            let h = measured.min(max_card_h);
            let top = (stack_top - card_gap - h).max(body.top() + 16.0);
            let r = Rect::from_min_max(pos2(col_left, top), pos2(col_right, stack_top - card_gap));
            stack_top = r.top();
            r
        });

        // C. Live Plan / Task Checklist card (collapses to 1-line pill when approval/question is open)
        let plan_rect = if has_plan {
            let forced_by_card = card_rect.is_some();
            let compact_only = plan_collapsed || forced_by_card;
            let ph = if compact_only {
                34.0
            } else {
                let rows = plan_len.min(6) as f32;
                (34.0 + rows * 23.0 + 10.0).min((stack_top - body.top() - 48.0).max(34.0))
            };
            if stack_top - card_gap - ph > body.top() + 36.0 {
                let r = Rect::from_min_max(
                    pos2(col_left, stack_top - card_gap - ph),
                    pos2(col_right, stack_top - card_gap),
                );
                stack_top = r.top();
                Some((r, forced_by_card))
            } else {
                None
            }
        } else {
            None
        };

        let bottom_dock_top = stack_top;
        let feed_rect = Rect::from_min_max(
            pos2(body.left(), body.top()),
            pos2(body.right(), (bottom_dock_top - 10.0).max(body.top() + 20.0)),
        );
        #[cfg(debug_assertions)]
        {
            crate::devtest::record("chat-dock", composer_rect);
            if let Some(cr) = card_rect {
                crate::devtest::record("chat-action-card", cr);
            }
            if let Some(qr) = queued_rect {
                crate::devtest::record("chat-queued-card", qr);
            }
            if let Some((pr, _)) = plan_rect {
                crate::devtest::record("chat-plan-card", pr);
            }
            crate::devtest::record(
                "chat-feed-col",
                Rect::from_min_max(pos2(col_left, feed_rect.top()), pos2(col_right, feed_rect.bottom())),
            );
        }

        // 2. Editorial Message Feed (pixel-aligned to `col_left..col_right`!)
        self.render_chat_feed(ui, pane_id, feed_rect, side_pad, col_w);

        // 2b. Floating Inline Search Bar (`⌘F`) at top-right of the Chat feed
        if self.chats.get(&pane_id).is_some_and(|c| c.search_open) {
            self.render_chat_search_bar(ui, pane_id, feed_rect);
        }

        // 3. Docked Live Plan Checklist, Floating Action Card, and Queued Prompts Strip
        if let Some((pr, force_compact)) = plan_rect {
            self.render_plan_card(ui, pane_id, pr, force_compact);
        }
        if let (Some(app), Some(cr), Some((cid, _))) = (approval.as_ref(), card_rect, card_key_and_est) {
            self.render_approval_card(ui, pane_id, cr, cid, app);
        } else if let (Some(q), Some(cr), Some((cid, _))) = (question.as_ref(), card_rect, card_key_and_est) {
            let kb_nav = is_focused
                && !self.overlay_open()
                && self
                    .chats
                    .get(&pane_id)
                    .is_some_and(|c| c.active_popover == ChatPopover::None && !c.search_open)
                && (!composer_focused || composer_empty);
            self.render_question_card(ui, pane_id, cr, cid, q, kb_nav, !composer_focused);
        }
        if let Some(qr) = queued_rect {
            self.render_queued_card(ui, pane_id, qr);
        }
        if let Some(hr) = handoff_rect {
            self.render_handoff_banner(ui, pane_id, hr);
        }

        // 4. Independent Floating Composer Dock (with `@` file & `/` skill autocomplete keyboard handling)
        let mut triggers = ComposerTriggerRects::default();
        let active_ac = self.render_chat_dock(
            ui,
            pane_id,
            composer_rect,
            composer_id,
            is_focused,
            is_dragging_files,
            &mut triggers,
        );

        // 5. Floating "Jump to bottom" control when user scrolled up (compact circle when idle,
        //    informative "Streaming…" capsule while a turn is actively running).
        let jump_state = self
            .chats
            .get(&pane_id)
            .filter(|c| c.scrolled_up && !c.items.is_empty())
            .map(|c| c.turn_state.is_busy());
        if let Some(is_streaming) = jump_state
            && active_ac.is_none()
        {
            let jump_c = pos2(composer_rect.center().x, bottom_dock_top - 22.0);
            if is_streaming {
                let lbl = t("Streaming…");
                let g = ui
                    .painter()
                    .layout_no_wrap(lbl.to_string(), style::medium(style::SMALL), p.text);
                let pill_w = (10.0 + 13.0 + 6.0 + g.size().x + 8.0 + 6.0 + 10.0)
                    .min((composer_rect.width() - 24.0).max(32.0));
                let jump_r = Rect::from_center_size(jump_c, vec2(pill_w, 30.0));
                let jr = ui.interact(jump_r, Id::new(("chat-jump-bottom", pane_id)), Sense::click());
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-jump-bottom", jump_r);
                if jr.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let radius = CornerRadius::same(15);
                ui.painter().rect_filled(
                    jump_r.translate(vec2(0.0, 2.0)),
                    radius,
                    Color32::from_black_alpha(if dark { 76 } else { 20 }),
                );
                ui.painter().rect_filled(
                    jump_r,
                    radius,
                    if jr.hovered() { p.subtle } else { dock_surface_fill(&p) },
                );
                ui.painter().rect_stroke(
                    jump_r,
                    radius,
                    Stroke::new(1.25, p.accent),
                    StrokeKind::Inside,
                );
                let cy = jump_r.center().y;
                ui.painter().text(
                    pos2(jump_r.left() + 16.5, cy),
                    Align2::CENTER_CENTER,
                    icons::ARROW_DOWN,
                    style::icon_font(12.5),
                    p.text,
                );
                let gw = g.size().x;
                let gx = jump_r.left() + 10.0 + 13.0 + 6.0;
                if gx + gw <= jump_r.right() - 16.0 {
                    ui.painter().galley(pos2(gx, cy - g.size().y * 0.5), g, p.text);
                }
                let pulse = 0.55 + 0.45 * ((ui.input(|i| i.time) * 4.2).sin() as f32 * 0.5 + 0.5);
                ui.painter().circle_filled(
                    pos2(jump_r.right() - 13.0, cy),
                    2.8,
                    style::soft(p.accent_text, pulse),
                );
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                if jr.on_hover_text(t("Jump to latest (streaming…)")).clicked()
                    && let Some(c) = self.chats.get_mut(&pane_id)
                {
                    c.jump_to_bottom();
                }
            } else {
                let jump_r = Rect::from_center_size(jump_c, vec2(32.0, 32.0));
                let jr = ui.interact(jump_r, Id::new(("chat-jump-bottom", pane_id)), Sense::click());
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-jump-bottom", jump_r);
                if jr.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                ui.painter().circle_filled(
                    pos2(jump_c.x, jump_c.y + 1.5),
                    16.0,
                    Color32::from_black_alpha(if dark { 76 } else { 20 }),
                );
                ui.painter().circle_filled(
                    jump_c,
                    15.5,
                    if jr.hovered() { p.subtle } else { dock_surface_fill(&p) },
                );
                let stroke_col = if jr.hovered() { p.text_muted } else { p.border_strong };
                ui.painter().circle_stroke(jump_c, 15.5, Stroke::new(1.0, stroke_col));
                ui.painter().text(
                    jump_c,
                    Align2::CENTER_CENTER,
                    icons::ARROW_DOWN,
                    style::icon_font(13.5),
                    if jr.hovered() { p.text } else { p.text_muted },
                );
                if jr.on_hover_text(t("Jump to latest")).clicked()
                    && let Some(c) = self.chats.get_mut(&pane_id)
                {
                    c.jump_to_bottom();
                }
            }
        }

        // 6. Floating Autocomplete Popover (`@` files, `/` commands & skills, `$` Codex skills)
        let had_autocomplete = active_ac.is_some();
        if let Some(ac_state) = active_ac {
            self.render_chat_autocomplete(ui, pane_id, composer_rect, composer_id, ac_state);
        }

        // 7. Floating Glass Popovers (`+` Attach, Model, Effort, Mode) anchored cleanly above triggers
        self.render_chat_popovers(ui, pane_id, composer_rect, composer_id, &triggers);

        // 8. Tray keyboard shortcuts (Esc / 1-6) run last with strict priority so overlays,
        //    popovers, and autocomplete always consume Escape before approval/question/stop!
        if is_focused && !self.overlay_open() && !had_autocomplete {
            self.handle_chat_tray_keys(ui, pane_id, composer_focused, composer_empty);
        }
        let _ = card_max_h;
    }

    fn handle_chat_tray_keys(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        composer_focused: bool,
        composer_empty: bool,
    ) {
        let Some(chat) = self.chats.get(&pane_id) else {
            return;
        };
        if chat.active_popover != ChatPopover::None {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
                && let Some(c) = self.chats.get_mut(&pane_id)
            {
                c.active_popover = ChatPopover::None;
            }
            return;
        }
        if chat.search_open {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
                && let Some(c) = self.chats.get_mut(&pane_id)
            {
                c.search_open = false;
                c.search_focus = false;
                c.search_scroll_item = None;
                c.focus_composer = true;
            }
            return;
        }
        if let Some(app) = chat.pending_approval.clone() {
            if !composer_focused && ui.input(|i| i.key_pressed(Key::Num1)) {
                let opt = app.options.iter().find(|o| o.decision == ApprovalDecision::AllowOnce);
                self.actions.push(Action::ChatResolveApproval {
                    pane: pane_id,
                    request_id: app.request_id,
                    decision: ApprovalDecision::AllowOnce,
                    option_id: opt.map(|o| o.id.clone()),
                });
            } else if !composer_focused && ui.input(|i| i.key_pressed(Key::Num2)) {
                let opt = app.options.iter().find(|o| o.decision == ApprovalDecision::AllowSession);
                if opt.is_some() {
                    self.actions.push(Action::ChatResolveApproval {
                        pane: pane_id,
                        request_id: app.request_id,
                        decision: ApprovalDecision::AllowSession,
                        option_id: opt.map(|o| o.id.clone()),
                    });
                }
            } else if (!composer_focused || composer_empty)
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
            {
                let opt = app.options.iter().find(|o| o.decision == ApprovalDecision::Deny);
                self.actions.push(Action::ChatResolveApproval {
                    pane: pane_id,
                    request_id: app.request_id,
                    decision: ApprovalDecision::Deny,
                    option_id: opt.map(|o| o.id.clone()),
                });
            }
        } else if let Some(q) = chat.pending_question.clone()
            && q.submit_mode == QuestionSubmitMode::ReplyMessage
            && (!composer_focused || composer_empty)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            self.actions.push(Action::ChatDismissQuestion(pane_id));
        }
    }

    /// Floating inline Search bar (`⌘F`) at the top-right of a Chat pane.
    fn render_chat_search_bar(&mut self, ui: &mut Ui, pane_id: PaneId, feed_rect: Rect) {
        let p = style::pal(ui);
        let dark = p.is_dark();
        let Some(matches) = self.chats.get_mut(&pane_id).map(|c| c.cached_search_match_ids().to_vec()) else {
            return;
        };
        let bar_w = 296.0_f32.min((feed_rect.width() - 24.0).max(180.0));
        let bar_h = 34.0;
        let bar_rect = Rect::from_min_size(
            pos2(feed_rect.right() - bar_w - 14.0, feed_rect.top() + 10.0),
            vec2(bar_w, bar_h),
        );
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-search-bar", bar_rect);

        ui.painter().rect_filled(
            bar_rect.translate(vec2(0.0, 2.0)),
            CornerRadius::same(10),
            Color32::from_black_alpha(if dark { 80 } else { 18 }),
        );
        ui.painter().rect_filled(bar_rect, CornerRadius::same(10), dock_surface_fill(&p));
        ui.painter().rect_stroke(
            bar_rect,
            CornerRadius::same(10),
            Stroke::new(1.0, p.border_strong),
            StrokeKind::Inside,
        );

        let search_id = Id::new(("chat-search-input", pane_id));
        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        if chat.search_focus {
            chat.search_focus = false;
            ui.ctx().memory_mut(|m| m.request_focus(search_id));
        }

        let inner = bar_rect.shrink2(vec2(10.0, 4.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(icons::MAGNIFYING_GLASS)
                        .font(style::icon_font(12.5))
                        .color(p.text_faint),
                );
                let mut enter_step: i32 = 0;
                if ui.ctx().memory(|m| m.has_focus(search_id)) {
                    ui.input_mut(|i| {
                        if i.consume_key(egui::Modifiers::SHIFT, Key::Enter) {
                            enter_step = -1;
                        } else if i.consume_key(egui::Modifiers::NONE, Key::Enter) {
                            enter_step = 1;
                        }
                    });
                }
                let total = matches.len();
                if total > 0 {
                    chat.search_cursor %= total;
                } else {
                    chat.search_cursor = 0;
                }
                let count_txt = if chat.search_query.trim().is_empty() {
                    String::new()
                } else if total == 0 {
                    "0/0".to_string()
                } else {
                    format!("{}/{}", chat.search_cursor + 1, total)
                };
                let count_w = if count_txt.is_empty() {
                    0.0
                } else {
                    ui.painter()
                        .layout_no_wrap(count_txt.clone(), style::mono(10.5), p.text_faint)
                        .size()
                        .x
                        + 6.0
                };
                let input_w = (inner.width() - 22.0 - count_w - 68.0).max(60.0);
                let resp = ui.add(
                    TextEdit::singleline(&mut chat.search_query)
                        .id(search_id)
                        .frame(egui::Frame::NONE)
                        .desired_width(input_w)
                        .font(FontId::proportional(12.5))
                        .hint_text(RichText::new(t("Find in chat…")).color(p.text_faint)),
                );
                if resp.changed() {
                    chat.search_cursor = 0;
                    let fresh = chat.search_match_ids();
                    chat.search_scroll_item = fresh.first().copied();
                }

                if !count_txt.is_empty() {
                    ui.label(
                        RichText::new(count_txt)
                            .font(style::mono(10.5))
                            .color(if total == 0 { p.err } else { p.text_faint }),
                    );
                }

                let prev_r = ui
                    .add(
                        egui::Button::new(RichText::new(icons::CARET_UP).font(style::icon_font(11.0)).color(p.text_muted))
                            .frame(false),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                let next_r = ui
                    .add(
                        egui::Button::new(RichText::new(icons::CARET_DOWN).font(style::icon_font(11.0)).color(p.text_muted))
                            .frame(false),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                let close_r = ui
                    .add(
                        egui::Button::new(RichText::new(icons::X).font(style::icon_font(11.0)).color(p.text_faint))
                            .frame(false),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if (prev_r.clicked() || enter_step < 0) && total > 0 {
                    chat.search_cursor = if chat.search_cursor == 0 { total - 1 } else { chat.search_cursor - 1 };
                    chat.search_scroll_item = matches.get(chat.search_cursor).copied();
                } else if (next_r.clicked() || enter_step > 0) && total > 0 {
                    chat.search_cursor = (chat.search_cursor + 1) % total;
                    chat.search_scroll_item = matches.get(chat.search_cursor).copied();
                }
                if close_r.clicked() {
                    chat.search_open = false;
                    chat.search_scroll_item = None;
                    chat.focus_composer = true;
                }
            });
        });
    }

    fn render_chat_feed(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        feed_rect: Rect,
        side_pad: f32,
        col_w: f32,
    ) {
        let p = style::pal(ui);
        let is_empty = self.chats.get(&pane_id).is_some_and(|c| c.items.is_empty());

        if is_empty {
            let cwd_label = self
                .panes
                .get(&pane_id)
                .map(|pn| shorten_home(&pn.cwd))
                .unwrap_or_default();
            let Some(chat) = self.chats.get_mut(&pane_id) else {
                return;
            };
            // Calm, distraction-free empty studio state centered in the feed.
            let center = feed_rect.center();
            let logo_rect = Rect::from_center_size(pos2(center.x, center.y - 26.0), vec2(26.0, 26.0));
            if !agent_logo::paint(ui.painter(), logo_rect, chat.agent, p.text_muted, false) {
                ui.painter().text(
                    logo_rect.center(),
                    Align2::CENTER_CENTER,
                    chat.agent.mark(),
                    style::mono(13.0),
                    p.text_muted,
                );
            }
            ui.painter().text(
                pos2(center.x, center.y + 6.0),
                Align2::CENTER_CENTER,
                chat.agent.label(),
                style::semibold(15.0),
                p.text,
            );
            let sub = if chat.handoff_syncing {
                format!("Resuming conversation… · {cwd_label}")
            } else if chat.turn_state == TurnState::Connecting {
                format!("Connecting via {} · {cwd_label}", chat.capabilities.protocol_label)
            } else {
                format!("{} · {cwd_label}", chat.capabilities.protocol_label)
            };
            ui.painter().text(
                pos2(center.x, center.y + 26.0),
                Align2::CENTER_CENTER,
                sub,
                style::mono(11.0),
                p.text_faint,
            );
            if chat.turn_state == TurnState::Connecting || chat.handoff_syncing {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            return;
        }

        // Only gather image thumbnails when the conversation actually has attached images.
        let has_images = self.chats.get(&pane_id).is_some_and(|c| {
            c.items.iter().any(|it| match it {
                ChatItem::User { attachments, .. } => attachments.iter().any(|a| a.is_image),
                _ => false,
            })
        });
        let mut feed_thumbs: std::collections::HashMap<std::path::PathBuf, (egui::TextureId, [usize; 2])> =
            std::collections::HashMap::new();
        if has_images {
            let feed_img_paths: Vec<std::path::PathBuf> = self
                .chats
                .get(&pane_id)
                .map(|c| {
                    c.items
                        .iter()
                        .flat_map(|it| match it {
                            ChatItem::User { attachments, .. } => attachments.as_slice(),
                            _ => &[],
                        })
                        .filter(|a| a.is_image)
                        .map(|a| a.path.clone())
                        .collect()
                })
                .unwrap_or_default();
            for img_p in feed_img_paths {
                if let Some(info) = self.chat_image_thumb(ui.ctx(), &img_p) {
                    feed_thumbs.insert(img_p, info);
                }
            }
        }

        let (has_profile_support, has_multi_profiles, fallback_prof_id) = self
            .chats
            .get(&pane_id)
            .map(|c| {
                let agent = c.agent;
                let supported = crate::profiles::supports_profile(agent);
                let profs = self.effective_profiles();
                let multi = supported && profs.iter().filter(|pr| pr.agent == agent && pr.enabled).count() > 1;
                let prof_id = self
                    .panes
                    .get(&pane_id)
                    .and_then(|pn| self.resolved_pane_profile_id(pn, agent, &profs))
                    .or_else(|| {
                        profs
                            .iter()
                            .find(|pr| pr.agent == agent && pr.enabled)
                            .map(|pr| pr.id.clone())
                    });
                (supported, multi, prof_id)
            })
            .unwrap_or((false, false, None));

        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return;
        };
        let user_scrolling_up = ui.rect_contains_pointer(feed_rect)
            && ui.input(|i| i.smooth_scroll_delta.y > 0.5);
        if user_scrolling_up {
            chat.scrolled_up = true;
            chat.scroll_to_bottom = false;
            chat.scroll_snap_frames = 0;
        }
        let stick = chat.scroll_to_bottom && !chat.scrolled_up;
        chat.scroll_to_bottom = false;
        if stick {
            chat.scroll_snap_frames = chat.scroll_snap_frames.max(2);
        }
        let mut feed_actions = FeedActions::default();

        ui.scope_builder(UiBuilder::new().max_rect(feed_rect), |ui| {
            ui.set_clip_rect(feed_rect.intersect(ui.clip_rect()));
            ui.spacing_mut().scroll.fade.strength = 0.0;
            let scroll = ScrollArea::vertical()
                .id_salt(("chat-feed-scroll", pane_id))
                .auto_shrink([false, false])
                .animated(!stick)
                .stick_to_bottom(!chat.scrolled_up);
            let scroll_out = scroll.show_viewport(ui, |ui, vp| {
                ui.add_space(24.0);
                // Pure f32 centering (never `Margin { left: side as i8 }` which clips at 127px!).
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(side_pad);
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.set_max_width(col_w);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        render_chat_items(
                            ui,
                            chat,
                            col_w,
                            vp.min.y,
                            vp.max.y,
                            stick,
                            has_profile_support,
                            has_multi_profiles,
                            &p,
                            &feed_thumbs,
                            &mut feed_actions,
                        );
                    });
                });
                ui.add_space(28.0);
                if stick {
                    let (bot, _) = ui.allocate_exact_size(vec2(1.0, 1.0), Sense::hover());
                    ui.scroll_to_rect_animation(
                        bot,
                        Some(Align::BOTTOM),
                        egui::style::ScrollAnimation::none(),
                    );
                }
            });
            let max_scroll = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
            let dist_from_bottom = (max_scroll - scroll_out.state.offset.y).max(0.0);
            let pointer_dragging =
                ui.input(|i| i.pointer.primary_down()) && ui.rect_contains_pointer(feed_rect);

            if max_scroll <= 0.0 {
                chat.scrolled_up = false;
                chat.scroll_snap_frames = 0;
            } else if user_scrolling_up {
                chat.scrolled_up = true;
                chat.scroll_snap_frames = 0;
            } else if stick {
                chat.scrolled_up = false;
            } else if chat.scroll_snap_frames > 0 && !pointer_dragging {
                chat.scroll_snap_frames -= 1;
                chat.scrolled_up = false;
                if dist_from_bottom > 4.0 {
                    chat.scroll_to_bottom = true;
                } else {
                    chat.scroll_snap_frames = 0;
                }
            } else {
                chat.scrolled_up = dist_from_bottom > 16.0;
                if !chat.scrolled_up && !pointer_dragging && dist_from_bottom > 0.5 {
                    chat.scroll_to_bottom = true;
                }
            }
        });

        if let Some(item_id) = feed_actions.refresh_usage {
            self.actions.push(Action::ChatRefreshUsage { pane: pane_id, item_id });
        }
        if feed_actions.clicked_retry {
            self.actions.push(Action::ChatRetry(pane_id));
        }
        if let Some(qa) = feed_actions.quota_action {
            match qa {
                QuotaCardAction::SwitchModel => {
                    if let Some(c) = self.chats.get_mut(&pane_id) {
                        c.model_filter.clear();
                        c.active_popover = ChatPopover::AgentModel;
                    }
                }
                QuotaCardAction::CheckQuota => {
                    self.chat_send_prompt(pane_id, "/usage".to_string());
                }
                QuotaCardAction::SwitchAccount => {
                    self.monitor_popover = true;
                }
                QuotaCardAction::Retry => {
                    self.actions.push(Action::ChatRetry(pane_id));
                }
            }
        }
        if let Some(sa) = feed_actions.system_note_action {
            match sa {
                SystemNoteAction::SignIn => {
                    if let Some(id) = fallback_prof_id {
                        self.actions.push(Action::LoginProfile(id));
                    } else {
                        self.monitor_popover = true;
                    }
                }
                SystemNoteAction::SwitchAccount => {
                    self.monitor_popover = true;
                }
            }
        }
        if let Some((reuse_text, reuse_atts)) = feed_actions.reuse_prompt
            && let Some(c) = self.chats.get_mut(&pane_id)
        {
            load_prompt_into_composer(c, reuse_text, reuse_atts);
        }
        if let Some((ap, is_img)) = feed_actions.open_att {
            if is_img || is_image_attachment_path(&ap) {
                self.chat_image_preview = Some(ap);
                ui.ctx().memory_mut(|m| {
                    if let Some(f) = m.focused() {
                        m.surrender_focus(f);
                    }
                });
            } else {
                self.open_file_in_active(ap, None);
            }
        }
        if let Some(url) = feed_actions.clicked_link {
            let cwd = self
                .panes
                .get(&pane_id)
                .map(|pn| pn.cwd.clone())
                .unwrap_or_default();
            if let Some(resolved) = chat_autocomplete::resolve_markdown_link(&url, &cwd) {
                match resolved {
                    ResolvedLink::OpenFile { path, line } => {
                        if line.is_none() && is_image_attachment_path(&path) {
                            self.chat_image_preview = Some(path);
                            ui.ctx().memory_mut(|m| {
                                if let Some(f) = m.focused() {
                                    m.surrender_focus(f);
                                }
                            });
                        } else {
                            self.actions.push(Action::OpenFile(path, line));
                        }
                    }
                    ResolvedLink::OpenUrl(web) => {
                        crate::platform::open_url(&web);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_chat_dock(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        dock_rect: Rect,
        composer_id: Id,
        is_focused: bool,
        is_dragging_files: bool,
        triggers: &mut ComposerTriggerRects,
    ) -> Option<ActiveAutocomplete> {
        let p = style::pal(ui);
        let dark = p.is_dark();
        let composer_focused = ui.ctx().memory(|m| m.has_focus(composer_id));

        // Sculptural floating composer container with soft depth, hairline edge, & drag-drop highlight.
        let dock_r = CornerRadius::same(18);
        let painter = ui.painter();
        let shadow_rect = dock_rect.translate(vec2(0.0, 4.0)).expand(1.5);
        painter.rect_filled(
            shadow_rect,
            CornerRadius::same(20),
            Color32::from_black_alpha(if dark { 52 } else { 14 }),
        );
        painter.rect_filled(dock_rect, dock_r, dock_surface_fill(&p));
        let border_col = if is_dragging_files {
            p.accent
        } else if composer_focused {
            if dark {
                Color32::from_rgba_unmultiplied(255, 255, 255, 58)
            } else {
                p.border_strong
            }
        } else {
            p.border
        };
        painter.rect_stroke(
            dock_rect,
            dock_r,
            Stroke::new(if is_dragging_files { 1.5 } else { 1.0 }, border_col),
            StrokeKind::Inside,
        );
        // Subtle 1px top inner specular sheen on dark themes for native macOS/Linear depth.
        if dark {
            painter.hline(
                (dock_rect.left() + 18.0)..=(dock_rect.right() - 18.0),
                dock_rect.top() + 1.0,
                Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, if composer_focused { 24 } else { 15 }),
                ),
            );
        }

        let composer_rect = dock_rect;
        let att_paths: Vec<(bool, std::path::PathBuf)> = self
            .chats
            .get(&pane_id)
            .map(|c| c.attachments.iter().map(|a| (a.is_image, a.path.clone())).collect())
            .unwrap_or_default();
        let has_attachments = !att_paths.is_empty();
        let has_img_attachments = att_paths.iter().any(|(is_img, _)| *is_img);
        let att_thumbs: Vec<Option<(egui::TextureId, [usize; 2])>> = att_paths
            .iter()
            .map(|(is_img, path)| is_img.then(|| self.chat_image_thumb(ui.ctx(), path)).flatten())
            .collect();
        let chips_h = if has_img_attachments {
            50.0
        } else if has_attachments {
            34.0
        } else {
            0.0
        };

        // Optional removable Attachment Chips strip at top of composer dock (crisp rounded image cards + Material file chips!)
        let mut remove_att_idx: Option<usize> = None;
        let mut open_att_path: Option<(std::path::PathBuf, bool)> = None;
        if has_attachments
            && let Some(chat) = self.chats.get(&pane_id)
        {
            let strip_h = if has_img_attachments { 44.0 } else { 28.0 };
            let chips_rect = Rect::from_min_max(
                pos2(composer_rect.left() + 14.0, composer_rect.top() + 9.0),
                pos2(composer_rect.right() - 14.0, composer_rect.top() + 9.0 + strip_h),
            );
            ui.scope_builder(UiBuilder::new().max_rect(chips_rect), |ui| {
                ScrollArea::horizontal()
                    .id_salt(("chat-attach-chips", pane_id))
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            for (idx, att) in chat.attachments.iter().enumerate() {
                                let thumb = att_thumbs.get(idx).copied().flatten();
                                if let Some((tid, [tw, th])) = thumb {
                                    // Sleek aspect-preserving rounded image thumbnail tile with corner dismiss button
                                    let tile_h = 40.0_f32;
                                    let aspect = (tw.max(1) as f32) / (th.max(1) as f32);
                                    let tile_w = (tile_h * aspect).clamp(40.0, 74.0);
                                    let (cr, _) = ui.allocate_exact_size(vec2(tile_w, tile_h), Sense::hover());
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("chat-attach-chip-{idx}"), cr);
                                    let xr = Rect::from_center_size(pos2(cr.right() - 8.5, cr.top() + 8.5), vec2(15.0, 15.0));
                                    let bresp = ui
                                        .interact(cr, Id::new(("chat-att-open", pane_id, idx)), Sense::click())
                                        .on_hover_text(format!("{}\n{}", att.display_name, att.path.display()));
                                    let xresp = ui.interact(xr, Id::new(("chat-att-rm", pane_id, idx)), Sense::click());
                                    if bresp.hovered() || xresp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    paint_rounded_image(ui.painter(), cr, tid, CornerRadius::same(8));
                                    ui.painter().rect_stroke(
                                        cr,
                                        CornerRadius::same(8),
                                        Stroke::new(1.0, if bresp.hovered() { p.border_strong } else { p.border }),
                                        StrokeKind::Inside,
                                    );
                                    // Crisp dark-glass circular close badge at top-right corner
                                    let badge_bg = if xresp.hovered() {
                                        Color32::from_rgba_unmultiplied(15, 16, 20, 235)
                                    } else {
                                        Color32::from_rgba_unmultiplied(15, 16, 20, 175)
                                    };
                                    ui.painter().circle_filled(xr.center(), 6.8, badge_bg);
                                    ui.painter().circle_stroke(
                                        xr.center(),
                                        6.8,
                                        Stroke::new(0.8, Color32::from_rgba_unmultiplied(255, 255, 255, 55)),
                                    );
                                    ui.painter().text(
                                        xr.center(),
                                        Align2::CENTER_CENTER,
                                        icons::X,
                                        style::icon_font(8.5),
                                        Color32::WHITE,
                                    );
                                    if xresp.clicked() {
                                        remove_att_idx = Some(idx);
                                    } else if bresp.clicked() {
                                        open_att_path = Some((att.path.clone(), att.is_image));
                                    }
                                } else {
                                    let lbl = truncate_line(&att.display_name, 26);
                                    let g = ui.painter().layout_no_wrap(lbl.clone(), style::medium(11.0), p.text_muted);
                                    let cw = 7.0 + 14.0 + 6.0 + g.size().x + 6.0 + 16.0 + 4.0;
                                    let (cr, _) = ui.allocate_exact_size(vec2(cw, 26.0), Sense::hover());
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("chat-attach-chip-{idx}"), cr);
                                    ui.painter().rect_filled(cr, CornerRadius::same(8), p.hover);
                                    ui.painter().rect_stroke(cr, CornerRadius::same(8), Stroke::new(1.0, p.border_strong), StrokeKind::Inside);

                                    let xr = Rect::from_center_size(pos2(cr.right() - 11.0, cr.center().y), vec2(16.0, 16.0));
                                    let body_r = Rect::from_min_max(cr.min, pos2(xr.left() - 2.0, cr.max.y));
                                    let bresp = ui
                                        .interact(body_r, Id::new(("chat-att-open", pane_id, idx)), Sense::click())
                                        .on_hover_text(att.path.display().to_string());
                                    if bresp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    if bresp.clicked() {
                                        open_att_path = Some((att.path.clone(), att.is_image));
                                    }
                                    icons::paint_entry_icon(
                                        ui.painter(),
                                        pos2(cr.left() + 7.0 + 7.0, cr.center().y),
                                        13.0,
                                        &att.display_name,
                                        false,
                                        false,
                                        false,
                                        false,
                                        &p,
                                    );
                                    ui.painter().galley(
                                        pos2(cr.left() + 7.0 + 14.0 + 6.0, cr.center().y - g.size().y * 0.5),
                                        g,
                                        if bresp.hovered() { p.text } else { p.text_muted },
                                    );
                                    let xresp = ui.interact(xr, Id::new(("chat-att-rm", pane_id, idx)), Sense::click());
                                    if xresp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                        ui.painter().circle_filled(xr.center(), 7.0, p.subtle);
                                    }
                                    ui.painter().text(
                                        xr.center(),
                                        Align2::CENTER_CENTER,
                                        icons::X,
                                        style::icon_font(9.5),
                                        if xresp.hovered() { p.text } else { p.text_faint },
                                    );
                                    if xresp.clicked() {
                                        remove_att_idx = Some(idx);
                                    }
                                }
                            }
                        });
                    });
            });
        }
        if let Some((ap, is_img)) = open_att_path {
            if is_img || is_image_attachment_path(&ap) {
                self.chat_image_preview = Some(ap);
                ui.ctx().memory_mut(|m| {
                    if let Some(f) = m.focused() {
                        m.surrender_focus(f);
                    }
                });
            } else {
                self.open_file_in_active(ap, None);
            }
        }
        if let Some(idx) = remove_att_idx
            && let Some(chat) = self.chats.get_mut(&pane_id)
            && idx < chat.attachments.len()
        {
            chat.attachments.remove(idx);
        }

        // Composer layout: tight, balanced framing (16px horizontal, 11px top + chips, 8px bottom).
        // Responsive: switches bottom bar into 2 tidy non-overlapping rows when pane is narrow!
        let narrow_bar = (composer_rect.width() - 24.0) < 340.0;
        let bar_h = if narrow_bar { 58.0 } else { 30.0 };
        let input_zone = Rect::from_min_max(
            pos2(composer_rect.left() + 16.0, composer_rect.top() + 11.0 + chips_h),
            pos2(
                composer_rect.right() - 16.0,
                (composer_rect.bottom() - 8.0 - bar_h - 3.0).max(composer_rect.top() + 24.0 + chips_h),
            ),
        );
        let bar_rect = Rect::from_min_max(
            pos2(composer_rect.left() + 12.0, composer_rect.bottom() - 8.0 - bar_h),
            pos2(composer_rect.right() - 12.0, composer_rect.bottom() - 8.0),
        );
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-composer", input_zone);

        let click_zone = Rect::from_min_max(
            pos2(composer_rect.left(), composer_rect.top() + chips_h),
            pos2(composer_rect.right(), bar_rect.top()),
        );
        if ui.input(|i| i.pointer.hover_pos().is_some_and(|pos| click_zone.contains(pos))) {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }

        // Compute live `@` file / `/` command / `$` skill autocomplete BEFORE TextEdit consumes keys!
        let mut active_ac: Option<ActiveAutocomplete> = self.compute_active_autocomplete(pane_id);
        let mut accept_ac_now = false;

        let mut submitted_text: Option<String> = None;
        let mut steer_text: Option<String> = None;
        let mut queue_text: Option<String> = None;
        let mut paste_clipboard_now = false;
        let mut shift_tab_cycle_mode = false;
        let (is_running, supports_steer) = self
            .chats
            .get(&pane_id)
            .map(|c| (c.turn_state == TurnState::Running, c.capabilities.supports_steer))
            .unwrap_or((false, false));

        // Auto-focus composer once right after entering Chat mode (when no modal/dialog is open).
        let no_overlay = !self.overlay_open();
        if is_focused
            && no_overlay
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            if chat.focus_composer {
                chat.focus_composer = false;
                ui.ctx().memory_mut(|m| m.request_focus(composer_id));
            }
            if chat.cursor_to_end {
                chat.cursor_to_end = false;
                let char_len = chat.composer_text.chars().count();
                set_composer_cursor_end(ui.ctx(), composer_id, char_len);
            }
        }

        // Spacious, scrollable, frameless multiline TextEdit filling the entire input_zone.
        let mut text_interacted = false;
        if let Some(chat) = self.chats.get_mut(&pane_id) {
            ui.scope_builder(UiBuilder::new().max_rect(input_zone), |ui| {
                ui.set_clip_rect(input_zone.intersect(ui.clip_rect()));
                // Ensure zero raw dark TextEdit box & crisp high-contrast cursor/selection.
                {
                    let vis = ui.visuals_mut();
                    vis.extreme_bg_color = Color32::TRANSPARENT;
                    vis.override_text_color = Some(p.text);
                    vis.text_cursor.stroke = Stroke::new(1.8, p.text);
                }

                let focused_now = no_overlay && ui.ctx().memory(|m| m.has_focus(composer_id));

                // 1. Autocomplete keyboard control (ArrowUp / ArrowDown / Tab / Enter / Escape)
                if focused_now && let Some(ref ac) = active_ac {
                    let count = ac.len();
                    if count > 0 {
                        chat.ac_selected = chat.ac_selected.min(count - 1);
                    } else {
                        chat.ac_selected = 0;
                    }
                    let mut dismissed = false;
                    ui.input_mut(|i| {
                        if count > 0 && i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                            chat.ac_selected = (chat.ac_selected + 1) % count;
                        } else if count > 0 && i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                            chat.ac_selected = if chat.ac_selected == 0 { count - 1 } else { chat.ac_selected - 1 };
                        } else if count > 0
                            && (i.consume_key(egui::Modifiers::NONE, Key::Tab)
                                || (!i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, Key::Enter)))
                        {
                            accept_ac_now = true;
                        } else if i.consume_key(egui::Modifiers::NONE, Key::Escape) {
                            dismissed = true;
                        }
                    });
                    if dismissed {
                        chat.ac_dismissed_token = Some(ac.trigger.raw_token().to_string());
                        active_ac = None;
                    }
                } else if focused_now {
                    // 2. Shift+Tab cycles execution mode (including Plan mode) — matches all 4 TUIs!
                    if chat.capabilities.supports_modes
                        && chat.modes.len() > 1
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::Tab))
                    {
                        shift_tab_cycle_mode = true;
                    }

                    // 3. Clipboard image / file paste (Cmd+V / Ctrl+V when clipboard has no text)
                    let has_text_paste = ui.input(|i| {
                        i.events
                            .iter()
                            .any(|e| matches!(e, egui::Event::Paste(s) if !s.is_empty()))
                    });
                    if !has_text_paste
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::V))
                    {
                        paste_clipboard_now = true;
                    }

                    // 3. Single-line Prompt History recall (ArrowUp / ArrowDown)
                    let single_line = !chat.composer_text.contains('\n');
                    if single_line && !chat.prompt_history.is_empty() {
                        if (chat.composer_text.is_empty() || chat.history_cursor.is_some())
                            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp))
                        {
                            let next_idx = match chat.history_cursor {
                                None => {
                                    chat.history_draft = chat.composer_text.clone();
                                    chat.prompt_history.len() - 1
                                }
                                Some(cur) => cur.saturating_sub(1),
                            };
                            chat.history_cursor = Some(next_idx);
                            chat.composer_text = chat.prompt_history[next_idx].clone();
                            chat.cursor_to_end = true;
                        } else if let Some(cur) = chat.history_cursor
                            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
                        {
                            if cur + 1 < chat.prompt_history.len() {
                                chat.history_cursor = Some(cur + 1);
                                chat.composer_text = chat.prompt_history[cur + 1].clone();
                            } else {
                                chat.history_cursor = None;
                                chat.composer_text = std::mem::take(&mut chat.history_draft);
                            }
                            chat.cursor_to_end = true;
                        }
                    }

                    // 4. Submit on Enter / Cmd+Enter (Shift+Enter inserts newline)
                    let submit_pressed = ui.input_mut(|i| {
                        let cmd_enter = i.consume_key(egui::Modifiers::COMMAND, Key::Enter);
                        let plain_enter =
                            !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, Key::Enter);
                        cmd_enter || plain_enter
                    });
                    if submit_pressed && (!chat.composer_text.trim().is_empty() || !chat.attachments.is_empty()) {
                        let is_local_cmd = chat.attachments.is_empty()
                            && crate::chat::is_local_chat_command(&chat.composer_text);
                        if is_running && !is_local_cmd {
                            if supports_steer
                                && chat.attachments.is_empty()
                                && !chat.composer_text.trim().is_empty()
                            {
                                steer_text = Some(chat.composer_text.clone());
                            } else {
                                queue_text = Some(chat.composer_text.clone());
                            }
                        } else {
                            submitted_text = Some(chat.composer_text.clone());
                        }
                    }
                }

                ScrollArea::vertical()
                    .id_salt(("chat-composer-scroll", pane_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let min_h = (input_zone.height() - 2.0).max(20.0);
                        let edit = TextEdit::multiline(&mut chat.composer_text)
                            .id(composer_id)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_rows(1)
                            .min_size(vec2(input_zone.width(), min_h))
                            .desired_width(input_zone.width())
                            .font(FontId::proportional(14.0))
                            .hint_text(
                                RichText::new(t("Ask anything…  @ files, / skills"))
                                    .color(p.text_faint)
                                    .font(FontId::proportional(14.0)),
                            );
                        let resp = ui.add(edit);
                        if resp.changed() {
                            chat.history_cursor = None;
                            chat.ac_selected = 0;
                        }
                        text_interacted = resp.hovered() || resp.clicked() || resp.has_focus();
                        if resp.gained_focus() && !is_focused {
                            self.actions.push(Action::FocusPane(pane_id));
                        }
                    });
            });
        }

        if accept_ac_now
            && let Some(ac) = active_ac.take()
        {
            let sel = self.chats.get(&pane_id).map_or(0, |c| c.ac_selected);
            self.accept_autocomplete_item(pane_id, composer_id, ui.ctx(), &ac, sel);
        }
        if paste_clipboard_now {
            self.actions.push(Action::ChatPasteClipboard(pane_id));
        }

        // Clicking the 16px outer padding around the text input focuses composer AFTER TextEdit
        // ran so TextEdit's `clicked_elsewhere()` can never cancel our focus request.
        if !text_interacted
            && ui.input(|i| {
                i.pointer.primary_clicked()
                    && i.pointer.interact_pos().is_some_and(|pos| click_zone.contains(pos))
            })
        {
            ui.ctx().memory_mut(|m| m.request_focus(composer_id));
            if !is_focused {
                self.actions.push(Action::FocusPane(pane_id));
            }
        }

        if let Some(txt) = submitted_text {
            self.actions.push(Action::ChatSend { pane: pane_id, text: txt });
        } else if let Some(txt) = steer_text {
            self.actions.push(Action::ChatSteer { pane: pane_id, text: txt });
        } else if let Some(txt) = queue_text {
            self.actions.push(Action::ChatQueuePrompt { pane: pane_id, text: txt });
        }

        // Composer bottom control strip: resolve pane account tag + informative hover tooltip
        let (active_prof_tag, prof_tip_info) = self
            .panes
            .get(&pane_id)
            .and_then(|pn| {
                let agent = self.chats.get(&pane_id).map(|c| c.agent)?;
                let profs = self.effective_profiles();
                let pid = self.resolved_pane_profile_id(pn, agent, &profs)?;
                let first = profs.iter().find(|pr| pr.agent == agent && pr.enabled)?;
                let tag = (first.id != pid).then(|| pid.clone());
                let prof = profs.iter().find(|pr| pr.id == pid)?;
                let rt = self.profiles_rt.get(&pid);
                let ident = rt.and_then(|r| self.profile_display_identity(prof, r));
                let plan = rt.and_then(|r| self.profile_display_plan(prof, r));
                let detail = rt.and_then(|r| self.profile_status_detail(r, std::time::Instant::now()));
                Some((tag, Some((pid, ident, plan, detail))))
            })
            .unwrap_or((None, None));

        let Some(chat) = self.chats.get_mut(&pane_id) else {
            return active_ac;
        };

        let mut click_attach = false;
        let mut click_model = false;
        let mut click_effort = false;
        let mut shift_click_effort = false;
        let mut click_mode = false;
        let mut click_send = false;
        let mut click_steer = false;
        let mut click_queue = false;

        let model_lbl = chat.current_model_label();
        let compact_model_lbl = model_lbl.strip_prefix("OpenCode/").unwrap_or(&model_lbl);
        let model_tip = match &prof_tip_info {
            Some((pid, ident, plan, detail)) => format_model_trigger_tooltip(
                compact_model_lbl,
                Some(pid.as_str()),
                ident.as_deref(),
                plan.as_deref(),
                detail.as_deref(),
            ),
            None => compact_model_lbl.to_string(),
        };
        let has_effort_btn = chat.capabilities.supports_effort && !chat.efforts.is_empty();
        let has_mode_btn = chat.capabilities.supports_modes && !chat.modes.is_empty();
        let can_send = !chat.composer_text.trim().is_empty() || !chat.attachments.is_empty();

        // Pre-compute Effort & Mode metadata once for both wide (1-row) and narrow (2-row) layouts.
        let effort_meta = has_effort_btn.then(|| {
            let cur_eff = chat
                .effort
                .as_deref()
                .or_else(|| {
                    chat.efforts
                        .iter()
                        .find(|e| e.eq_ignore_ascii_case("medium"))
                        .map(String::as_str)
                })
                .or_else(|| chat.efforts.first().map(String::as_str))
                .unwrap_or("medium");
            let total_bars = if chat.efforts.len() >= 5 { 5 } else { 4 };
            let lvl = effort_meter_level(&chat.efforts, cur_eff);
            let short = effort_short_label(cur_eff);
            (lvl, total_bars, short)
        });
        let mode_meta = has_mode_btn.then(|| {
            let mode_lbl = chat.current_mode_label();
            let mode_id = chat.mode.as_deref().unwrap_or("");
            let dot_col = if mode_id.contains("plan") {
                p.accent
            } else if tc_chat::is_bypass_mode(chat.agent, Some(mode_id)) {
                p.warn
            } else if mode_id == "auto" || mode_id == "never" || mode_id == "yolo" {
                p.ok
            } else {
                p.text_faint
            };
            (dot_col, mode_lbl)
        });

        let bar_w = bar_rect.width().max(120.0);
        let tight_config = narrow_bar && bar_w < 245.0;

        if narrow_bar {
            // Responsive 2-row layout for narrow split panes — zero overlapping pills, Send always visible!
            let row1 = Rect::from_min_max(bar_rect.min, pos2(bar_rect.right(), bar_rect.top() + 26.0));
            let row2 = Rect::from_min_max(pos2(bar_rect.left(), bar_rect.bottom() - 30.0), bar_rect.max);

            // Row 1: Model + Effort + Mode cleanly budgeted inside `bar_w`
            ui.scope_builder(UiBuilder::new().max_rect(row1), |ui| {
                ui.set_clip_rect(row1.intersect(ui.clip_rect()));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let eff_est = effort_meta.as_ref().map_or(0.0, |(_, tb, short)| {
                        if tight_config {
                            if *tb >= 5 { 28.0 } else { 26.0 }
                        } else {
                            let gw = ui.painter().layout_no_wrap((*short).to_string(), style::medium(11.5), p.text_muted).size().x;
                            (14.0 + if *tb >= 5 { 16.5 } else { 14.0 } + 5.0 + gw).min(70.0)
                        }
                    });
                    let mode_est = mode_meta.as_ref().map_or(0.0, |(_, lbl)| {
                        let gw = ui.painter().layout_no_wrap(truncate_line(lbl, 12), style::medium(11.5), p.text_muted).size().x;
                        (24.0 + gw).min(if tight_config { 68.0 } else { 96.0 })
                    });
                    let gaps = (if has_effort_btn { 2.0 } else { 0.0 }) + (if has_mode_btn { 2.0 } else { 0.0 });
                    let max_model_w = (bar_w - eff_est - mode_est - gaps).clamp(52.0, 220.0);
                    let am_resp = paint_model_trigger(
                        ui,
                        chat.agent,
                        compact_model_lbl,
                        active_prof_tag.as_deref(),
                        chat.active_popover == ChatPopover::AgentModel,
                        max_model_w,
                        &p,
                    );
                    triggers.agent_model = am_resp.rect;
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-trigger-model", am_resp.rect);
                    if am_resp.on_hover_text(&model_tip).clicked() {
                        click_model = true;
                    }

                    if let Some((lvl, total_bars, short)) = effort_meta {
                        let ef_resp = paint_effort_trigger(
                            ui,
                            lvl,
                            total_bars,
                            short,
                            tight_config,
                            chat.active_popover == ChatPopover::Effort,
                            &p,
                        );
                        triggers.effort = ef_resp.rect;
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-trigger-effort", ef_resp.rect);
                        if ef_resp
                            .on_hover_text(format!("{short} · {}", t("Reasoning effort (Shift+Click to cycle)")))
                            .clicked()
                        {
                            if ui.input(|i| i.modifiers.shift) {
                                shift_click_effort = true;
                            } else {
                                click_effort = true;
                            }
                        }
                    }

                    if let Some((dot_col, ref mode_lbl)) = mode_meta {
                        let max_mode_w = ui.available_width().clamp(36.0, if tight_config { 68.0 } else { 110.0 });
                        let md_resp = paint_mode_trigger(
                            ui,
                            dot_col,
                            mode_lbl,
                            max_mode_w,
                            chat.active_popover == ChatPopover::Mode,
                            &p,
                        );
                        triggers.mode = md_resp.rect;
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-trigger-mode", md_resp.rect);
                        if md_resp
                            .on_hover_text(format!("{mode_lbl} · {}", t("Execution mode (Shift+Tab to cycle)")))
                            .clicked()
                        {
                            click_mode = true;
                        }
                    }
                });
            });

            // Row 2: `+` on left, Context Ring + Queue/Steer + Send/Stop cleanly right-aligned
            ui.scope_builder(UiBuilder::new().max_rect(row2), |ui| {
                ui.set_clip_rect(row2.intersect(ui.clip_rect()));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let plus_r = ghost_icon_btn(ui, icons::PLUS, 13.5, &p);
                    triggers.attach = plus_r.rect;
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-btn-plus", plus_r.rect);
                    if plus_r
                        .on_hover_text(t("Attach file, mention (@), or run skill (/)"))
                        .clicked()
                    {
                        click_attach = true;
                    }

                    if chat.context_usage.has_data() && ui.available_width() > 96.0 {
                        let _ctx_r = paint_context_usage_ring(
                            ui,
                            &chat.context_usage,
                            chat.agent,
                            chat.capabilities.protocol_label,
                            &p,
                        );
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-context-ring", _ctx_r.rect);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let send_r = paint_send_circle(ui, is_running, can_send, &p, dark);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-send", send_r.rect);
                        if send_r
                            .on_hover_text(if is_running { t("Stop turn") } else { t("Send (Enter)") })
                            .clicked()
                        {
                            click_send = true;
                        }

                        if is_running && can_send && ui.available_width() > 54.0 {
                            if supports_steer && chat.attachments.is_empty() && !chat.composer_text.trim().is_empty() {
                                if quiet_pill_btn(ui, "Steer ↵", p.text_muted, p.subtle).clicked() {
                                    click_steer = true;
                                }
                            } else {
                                let qr = quiet_pill_btn(ui, "Queue ↵", p.accent_text, p.accent_tint);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("chat-btn-queue", qr.rect);
                                if qr.on_hover_text(t("Queue message to send when turn finishes")).clicked() {
                                    click_queue = true;
                                }
                            }
                        }
                    });
                });
            });
        } else {
            ui.scope_builder(UiBuilder::new().max_rect(bar_rect), |ui| {
                ui.set_clip_rect(bar_rect.intersect(ui.clip_rect()));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;

                    // Clean `+` button opening Attach / Insert menu (`@` file, `/` skills, attach image/file, new chat)
                    let plus_r = ghost_icon_btn(ui, icons::PLUS, 13.5, &p);
                    triggers.attach = plus_r.rect;
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-btn-plus", plus_r.rect);
                    if plus_r
                        .on_hover_text(t("Attach file, mention (@), or run skill (/)"))
                        .clicked()
                    {
                        click_attach = true;
                    }

                    // Hairline divider
                    let sep = ui.allocate_exact_size(vec2(5.0, 14.0), Sense::hover()).0;
                    ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0, p.border));

                    // Exact sibling reservation so left controls NEVER collide with right-aligned controls.
                    let eff_w = effort_meta.as_ref().map_or(0.0, |(_, tb, short)| {
                        let gw = ui.painter().layout_no_wrap((*short).to_string(), style::medium(12.0), p.text_muted).size().x;
                        12.0 + if *tb >= 5 { 16.5 } else { 14.0 } + 5.0 + gw + 2.0
                    });
                    let mode_w = mode_meta.as_ref().map_or(0.0, |(_, lbl)| {
                        let gw = ui.painter().layout_no_wrap(truncate_line(lbl, 18), style::medium(12.0), p.text_muted).size().x;
                        22.0 + gw + 2.0
                    });
                    let right_w = 34.0
                        + (if chat.context_usage.has_data() { 68.0 } else { 0.0 })
                        + (if is_running && can_send { 76.0 } else { 0.0 });
                    let max_model_w = (ui.available_width() - eff_w - mode_w - right_w).clamp(64.0, 240.0);

                    // 1. Focused Model Trigger
                    let am_resp = paint_model_trigger(
                        ui,
                        chat.agent,
                        compact_model_lbl,
                        active_prof_tag.as_deref(),
                        chat.active_popover == ChatPopover::AgentModel,
                        max_model_w,
                        &p,
                    );
                    triggers.agent_model = am_resp.rect;
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-trigger-model", am_resp.rect);
                    if am_resp.on_hover_text(&model_tip).clicked() {
                        click_model = true;
                    }

                    // 2. Monochrome hairline Effort trigger
                    if let Some((lvl, total_bars, short)) = effort_meta {
                        let ef_resp = paint_effort_trigger(
                            ui,
                            lvl,
                            total_bars,
                            short,
                            false,
                            chat.active_popover == ChatPopover::Effort,
                            &p,
                        );
                        triggers.effort = ef_resp.rect;
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-trigger-effort", ef_resp.rect);
                        if ef_resp
                            .on_hover_text(t("Reasoning effort (Shift+Click to cycle)"))
                            .clicked()
                        {
                            if ui.input(|i| i.modifiers.shift) {
                                shift_click_effort = true;
                            } else {
                                click_effort = true;
                            }
                        }
                    }

                    // 3. Quiet Mode trigger
                    if let Some((dot_col, ref mode_lbl)) = mode_meta {
                        let max_mode_w = (ui.available_width() - right_w).clamp(48.0, 148.0);
                        let md_resp = paint_mode_trigger(
                            ui,
                            dot_col,
                            mode_lbl,
                            max_mode_w,
                            chat.active_popover == ChatPopover::Mode,
                            &p,
                        );
                        triggers.mode = md_resp.rect;
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-trigger-mode", md_resp.rect);
                        if md_resp
                            .on_hover_text(t("Execution mode (Shift+Tab to cycle)"))
                            .clicked()
                        {
                            click_mode = true;
                        }
                    }

                    // Right side: Circular Send/Stop button + optional Steer pill + live SDK Context Ring
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let send_r = paint_send_circle(ui, is_running, can_send, &p, dark);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-send", send_r.rect);
                        if send_r
                            .on_hover_text(if is_running { t("Stop turn") } else { t("Send (Enter)") })
                            .clicked()
                        {
                            click_send = true;
                        }

                        if is_running && can_send {
                            if supports_steer && chat.attachments.is_empty() && !chat.composer_text.trim().is_empty() {
                                if quiet_pill_btn(ui, "Steer ↵", p.text_muted, p.subtle).clicked() {
                                    click_steer = true;
                                }
                            } else {
                                let qr = quiet_pill_btn(ui, "Queue ↵", p.accent_text, p.accent_tint);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("chat-btn-queue", qr.rect);
                                if qr.on_hover_text(t("Queue message to send when turn finishes")).clicked() {
                                    click_queue = true;
                                }
                            }
                        }

                        if chat.context_usage.has_data() && ui.available_width() >= 58.0 {
                            let _ctx_r = paint_context_usage_ring(
                                ui,
                                &chat.context_usage,
                                chat.agent,
                                chat.capabilities.protocol_label,
                                &p,
                            );
                            #[cfg(debug_assertions)]
                            crate::devtest::record("chat-context-ring", _ctx_r.rect);
                        }
                    });
                });
            });
        }

        if shift_tab_cycle_mode && !chat.modes.is_empty() {
            let cur = chat.mode.as_deref().unwrap_or("");
            let idx = chat
                .modes
                .iter()
                .position(|m| m.id.eq_ignore_ascii_case(cur))
                .unwrap_or(0);
            let next = chat.modes[(idx + 1) % chat.modes.len()].id.clone();
            self.actions.push(Action::ChatSelectMode { pane: pane_id, mode: next });
        }

        if click_attach {
            chat.active_popover = if chat.active_popover == ChatPopover::Attach {
                ChatPopover::None
            } else {
                ChatPopover::Attach
            };
        } else if click_model {
            chat.active_popover = if chat.active_popover == ChatPopover::AgentModel {
                ChatPopover::None
            } else {
                chat.model_filter.clear();
                ChatPopover::AgentModel
            };
        } else if shift_click_effort && !chat.efforts.is_empty() {
            let cur = chat.effort.as_deref().unwrap_or("");
            let idx = chat
                .efforts
                .iter()
                .position(|e| e.eq_ignore_ascii_case(cur))
                .unwrap_or(0);
            let next = chat.efforts[(idx + 1) % chat.efforts.len()].clone();
            self.actions.push(Action::ChatSelectEffort { pane: pane_id, effort: next });
        } else if click_effort {
            chat.active_popover = if chat.active_popover == ChatPopover::Effort {
                ChatPopover::None
            } else {
                ChatPopover::Effort
            };
        } else if click_mode {
            chat.active_popover = if chat.active_popover == ChatPopover::Mode {
                ChatPopover::None
            } else {
                ChatPopover::Mode
            };
        }

        if click_steer {
            let txt = chat.composer_text.clone();
            self.actions.push(Action::ChatSteer { pane: pane_id, text: txt });
        } else if click_queue {
            let txt = chat.composer_text.clone();
            self.actions.push(Action::ChatQueuePrompt { pane: pane_id, text: txt });
        } else if click_send {
            if is_running {
                self.actions.push(Action::ChatStop(pane_id));
            } else if !chat.composer_text.trim().is_empty() || !chat.attachments.is_empty() {
                let txt = chat.composer_text.clone();
                self.actions.push(Action::ChatSend { pane: pane_id, text: txt });
            }
        }

        active_ac
    }

    /// Lazily decodes and caches a crisp aspect-preserving thumbnail texture for an attached image file.
    fn chat_image_thumb(
        &mut self,
        ctx: &egui::Context,
        path: &std::path::Path,
    ) -> Option<(egui::TextureId, [usize; 2])> {
        if let Some(entry) = self.chat_thumbs.get(path) {
            return entry.as_ref().map(|h| (h.id(), h.size()));
        }
        if self.chat_thumbs.len() >= 64 {
            // Bounded partial eviction (drop 16 entries instead of clearing all 64 GPU textures at once).
            let drop_keys: Vec<std::path::PathBuf> = self.chat_thumbs.keys().take(16).cloned().collect();
            for k in drop_keys {
                self.chat_thumbs.remove(&k);
            }
        }
        let handle = std::fs::metadata(path)
            .ok()
            .filter(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
            .and_then(|_| image::open(path).ok())
            .map(|img| {
                let thumb = img.thumbnail(320, 320).to_rgba8();
                let (w, h) = thumb.dimensions();
                let ci = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    thumb.as_raw(),
                );
                ctx.load_texture(
                    format!("chat-thumb:{}", path.display()),
                    ci,
                    egui::TextureOptions::LINEAR,
                )
            });
        let info = handle.as_ref().map(|h| (h.id(), h.size()));
        self.chat_thumbs.insert(path.to_path_buf(), handle);
        info
    }

    /// Subtle dismissible banner above the composer indicating cross-provider conversation handover
    /// context is armed and will attach automatically on the next prompt.
    fn render_handoff_banner(&mut self, ui: &mut Ui, pane_id: PaneId, rect: Rect) {
        let Some((from_agent, from_profile, has_file)) = self.chats.get(&pane_id).and_then(|c| {
            c.pending_handoff
                .as_ref()
                .map(|h| (h.from_agent, h.from_profile.clone(), h.handoff_path.is_some()))
        }) else {
            return;
        };
        let p = style::pal(ui);
        let dark = p.is_dark();
        let rad = CornerRadius::same(9);
        let fill = style::over(dock_surface_fill(&p), p.accent, if dark { 0.08 } else { 0.055 });
        let border = style::soft(p.accent, if dark { 0.28 } else { 0.24 });
        ui.painter().rect_filled(rect, rad, fill);
        ui.painter().rect_stroke(rect, rad, Stroke::new(1.0, border), StrokeKind::Inside);

        let cy = rect.center().y;
        let xr = Rect::from_center_size(pos2(rect.right() - 13.0, cy), vec2(18.0, 18.0));
        let xresp = ui
            .interact(xr, Id::new(("chat-handoff-dismiss", pane_id)), Sense::click())
            .on_hover_text(t("Discard handed-over context and start clean"));
        if xresp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            ui.painter().circle_filled(xr.center(), 7.5, p.hover);
        }
        ui.painter().text(
            xr.center(),
            Align2::CENTER_CENTER,
            icons::X,
            style::icon_font(10.0),
            if xresp.hovered() { p.text } else { p.text_faint },
        );

        let icon_r = Rect::from_center_size(pos2(rect.left() + 14.0, cy), vec2(12.0, 12.0));
        if !agent_logo::paint(ui.painter(), icon_r, from_agent, p.accent_text, false) {
            ui.painter().text(
                icon_r.center(),
                Align2::CENTER_CENTER,
                icons::ARROWS_CLOCKWISE,
                style::icon_font(11.5),
                p.accent_text,
            );
        }

        let label_left = rect.left() + 26.0;
        let label_avail = (xr.left() - 6.0 - label_left).max(20.0);
        let text = if label_avail < 180.0 {
            format!("Handover: {}", from_profile)
        } else {
            format!(
                "Context from {} ({}) · attaches on next message",
                from_agent.label(),
                from_profile
            )
        };
        let mut job = egui::text::LayoutJob::simple_singleline(text, style::medium(11.0), p.text_muted);
        job.wrap = egui::text::TextWrapping::truncate_at_width(label_avail);
        let g = ui.painter().layout_job(job);
        let tip_r = Rect::from_min_max(rect.min, pos2(xr.left() - 2.0, rect.max.y));
        ui.painter().galley(pos2(label_left, cy - g.size().y * 0.5), g, p.text_muted);
        let tip = if has_file {
            format!(
                "Prior conversation from {} ({}) will be handed over cleanly on your next message (full transcript also saved).",
                from_agent.label(),
                from_profile
            )
        } else {
            format!(
                "Prior conversation from {} ({}) will be handed over cleanly on your next message.",
                from_agent.label(),
                from_profile
            )
        };
        ui.interact(tip_r, Id::new(("chat-handoff-tip", pane_id)), Sense::hover())
            .on_hover_text(tip);

        if xresp.clicked()
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            chat.pending_handoff = None;
        }
    }

    /// Docked collapsible Live Plan / Task Checklist Card (ACP `plan`, Codex `turn/plan/updated`,
    /// Claude `TodoWrite`, Antigravity `update_steps`).
    fn render_plan_card(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        rect: Rect,
        force_compact: bool,
    ) {
        let Some((steps, explanation, collapsed)) = self.chats.get(&pane_id).map(|c| {
            (c.plan.clone(), c.plan_explanation.clone(), c.plan_collapsed || force_compact)
        }) else {
            return;
        };
        if steps.is_empty() {
            return;
        }
        let p = style::pal(ui);
        let dark = p.is_dark();
        let rad = CornerRadius::same(12);
        ui.painter().rect_filled(rect, rad, dock_surface_fill(&p));
        ui.painter().rect_stroke(rect, rad, Stroke::new(1.0, p.border), StrokeKind::Inside);

        let total = steps.len();
        let done_n = steps
            .iter()
            .filter(|s| matches!(s.status, PlanStepStatus::Completed | PlanStepStatus::Skipped))
            .count();
        let in_prog = steps.iter().find(|s| s.status == PlanStepStatus::InProgress);
        if in_prog.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }

        let mut toggle_collapse = false;
        let inner = rect.shrink2(vec2(12.0, 6.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.y = 4.0;

            // Header row toggles collapse/expand cleanly; no manual close while plan/job runs.
            let (hr, _) = ui.allocate_exact_size(vec2(inner.width(), 22.0), Sense::hover());
            let cy = hr.center().y;

            let toggle_resp = ui.interact(
                hr,
                Id::new(("chat-plan-toggle", pane_id)),
                if force_compact { Sense::hover() } else { Sense::click() },
            );
            let toggle_hovered = toggle_resp.hovered();
            if toggle_hovered && !force_compact {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if toggle_resp.clicked() && !force_compact {
                toggle_collapse = true;
            }
            if !force_compact {
                toggle_resp.on_hover_text(if collapsed { "Expand plan" } else { "Collapse plan" });
            }

            let mut x = hr.left();
            if in_prog.is_some() {
                let tm = ui.input(|i| i.time);
                let pulse = 0.55 + 0.45 * ((tm * 4.2).sin() as f32 * 0.5 + 0.5);
                ui.painter().circle_filled(pos2(x + 6.0, cy), 3.3, style::soft(p.accent_text, pulse));
            } else {
                ui.painter().text(
                    pos2(x + 6.0, cy),
                    Align2::CENTER_CENTER,
                    icons::CHECKS,
                    style::icon_font(12.5),
                    if done_n == total { p.ok } else { p.text_muted },
                );
            }
            x += 18.0;

            let title_str = if collapsed {
                if let Some(active) = in_prog {
                    format!("Plan · {}", truncate_line(&active.label, 52))
                } else {
                    explanation
                        .as_deref()
                        .map(|e| format!("Plan · {}", truncate_line(e, 52)))
                        .unwrap_or_else(|| "Task plan".to_string())
                }
            } else {
                explanation
                    .as_deref()
                    .map(|e| truncate_line(e, 58))
                    .unwrap_or_else(|| "Task plan".to_string())
            };
            // Right side: expand/collapse caret + `done/total` counter + mini bar.
            let mut rx = hr.right();
            if !force_compact {
                ui.painter().text(
                    pos2(rx - 8.0, cy),
                    Align2::CENTER_CENTER,
                    if collapsed { icons::CARET_UP } else { icons::CARET_DOWN },
                    style::icon_font(10.5),
                    if toggle_hovered { p.text_muted } else { p.text_faint },
                );
                rx -= 20.0;
            }
            let count_s = format!("{done_n}/{total}");
            let cg = ui.painter().layout_no_wrap(count_s, style::mono(10.5), p.text_faint);
            let cw = cg.size().x;
            ui.painter().galley(pos2(rx - cw, cy - cg.size().y * 0.5), cg, p.text_faint);
            rx -= cw + 10.0;

            let bar_w = 46.0;
            let bar_r = Rect::from_min_max(pos2(rx - bar_w, cy - 2.0), pos2(rx, cy + 2.0));
            ui.painter().rect_filled(bar_r, CornerRadius::same(2), p.hover);
            let frac = (done_n as f32 / total.max(1) as f32).clamp(0.0, 1.0);
            if frac > 0.0 {
                let fill_r = Rect::from_min_max(
                    bar_r.min,
                    pos2(bar_r.left() + bar_w * frac, bar_r.max.y),
                );
                ui.painter().rect_filled(
                    fill_r,
                    CornerRadius::same(2),
                    if done_n == total { p.ok } else { p.accent },
                );
            }
            let title_room = (bar_r.left() - x - 8.0).max(20.0);
            let mut tj = egui::text::LayoutJob::simple_singleline(title_str, style::semibold(11.5), p.text);
            tj.wrap = egui::text::TextWrapping::truncate_at_width(title_room);
            let tg = ui.painter().layout_job(tj);
            ui.painter().galley(pos2(x, cy - tg.size().y * 0.5), tg, p.text);

            if !collapsed {
                let avail_h = (inner.bottom() - hr.bottom() - 4.0).max(20.0);
                ScrollArea::vertical()
                    .id_salt(("chat-plan-scroll", pane_id))
                    .max_height(avail_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for step in &steps {
                            let (sr, _) = ui.allocate_exact_size(vec2(inner.width(), 21.0), Sense::hover());
                            let scy = sr.center().y;
                            match step.status {
                                PlanStepStatus::Completed => {
                                    ui.painter().text(
                                        pos2(sr.left() + 8.0, scy),
                                        Align2::CENTER_CENTER,
                                        icons::CHECK_CIRCLE,
                                        style::icon_font(12.0),
                                        p.ok,
                                    );
                                }
                                PlanStepStatus::InProgress => {
                                    let tm = ui.input(|i| i.time);
                                    let pulse = 0.55 + 0.45 * ((tm * 4.2).sin() as f32 * 0.5 + 0.5);
                                    ui.painter().circle_stroke(
                                        pos2(sr.left() + 8.0, scy),
                                        5.0,
                                        Stroke::new(1.3, style::soft(p.accent_text, pulse)),
                                    );
                                    ui.painter().circle_filled(
                                        pos2(sr.left() + 8.0, scy),
                                        2.3,
                                        p.accent_text,
                                    );
                                }
                                PlanStepStatus::Skipped => {
                                    ui.painter().text(
                                        pos2(sr.left() + 8.0, scy),
                                        Align2::CENTER_CENTER,
                                        icons::MINUS_CIRCLE,
                                        style::icon_font(12.0),
                                        p.text_ghost,
                                    );
                                }
                                PlanStepStatus::Failed => {
                                    ui.painter().text(
                                        pos2(sr.left() + 8.0, scy),
                                        Align2::CENTER_CENTER,
                                        icons::X_CIRCLE,
                                        style::icon_font(12.0),
                                        p.err,
                                    );
                                }
                                PlanStepStatus::Pending => {
                                    ui.painter().text(
                                        pos2(sr.left() + 8.0, scy),
                                        Align2::CENTER_CENTER,
                                        icons::CIRCLE,
                                        style::icon_font(11.5),
                                        p.text_ghost,
                                    );
                                }
                            }
                            let (font, col) = match step.status {
                                PlanStepStatus::InProgress => (style::medium(12.0), p.text),
                                PlanStepStatus::Completed | PlanStepStatus::Skipped => {
                                    (FontId::proportional(11.5), p.text_faint)
                                }
                                PlanStepStatus::Failed => (style::medium(11.5), p.err),
                                PlanStepStatus::Pending => (FontId::proportional(11.5), p.text_muted),
                            };
                            let max_chars = ((inner.width() - 28.0) / 6.3) as usize;
                            ui.painter().text(
                                pos2(sr.left() + 22.0, scy),
                                Align2::LEFT_CENTER,
                                truncate_line(&step.label, max_chars.clamp(24, 96)),
                                font,
                                col,
                            );
                        }
                    });
            }
        });

        let _ = dark;
        if toggle_collapse && let Some(c) = self.chats.get_mut(&pane_id) {
            c.plan_collapsed = !c.plan_collapsed;
        }
    }

    /// Sleek nested shelf tucked cleanly above the composer listing queued follow-up prompts.
    fn render_queued_card(&mut self, ui: &mut Ui, pane_id: PaneId, rect: Rect) {
        let Some((queued, is_idle)) = self.chats.get(&pane_id).map(|c| {
            (
                c.queued_prompts.iter().cloned().collect::<Vec<_>>(),
                c.turn_state == TurnState::Idle,
            )
        }) else {
            return;
        };
        if queued.is_empty() {
            return;
        }
        let p = style::pal(ui);
        let dark = p.is_dark();
        let rad = CornerRadius {
            nw: 10,
            ne: 10,
            sw: 4,
            se: 4,
        };
        let shelf_bg = if style::is_translucent() {
            dock_surface_fill(&p)
        } else if dark {
            Color32::from_rgba_unmultiplied(
                p.surface.r().saturating_sub(2),
                p.surface.g().saturating_sub(2),
                p.surface.b().saturating_sub(2),
                255,
            )
        } else {
            p.surface
        };
        ui.painter().rect_filled(rect, rad, shelf_bg);
        ui.painter().rect_stroke(
            rect,
            rad,
            Stroke::new(1.0, style::soft(p.border, 0.9)),
            StrokeKind::Inside,
        );

        let mut edit_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let mut send_now_idx: Option<usize> = None;
        let mut clear_all = false;

        let inner = rect.shrink2(vec2(12.0, 5.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.y = 0.0;

            // Ultra-clean slim header row
            let (hdr_r, _) = ui.allocate_exact_size(vec2(inner.width(), 18.0), Sense::hover());
            let hcy = hdr_r.center().y;
            let mut hx = hdr_r.left() + 2.0;
            ui.painter().text(
                pos2(hx + 5.0, hcy),
                Align2::CENTER_CENTER,
                if is_idle { icons::WARNING_CIRCLE } else { icons::CLOCK },
                style::icon_font(10.5),
                if is_idle { p.warn } else { p.text_faint },
            );
            hx += 15.0;
            let title_str = if is_idle { "Paused · Up next" } else { "Up next" };
            let title_col = if is_idle { p.warn } else { p.text_faint };
            let tg = ui.painter().layout_no_wrap(title_str.to_string(), style::medium(10.5), title_col);
            let tw = tg.size().x;
            ui.painter().galley(pos2(hx, hcy - tg.size().y * 0.5), tg, title_col);
            hx += tw + 6.0;

            // Compact count pill
            let cnt_g = ui.painter().layout_no_wrap(queued.len().to_string(), style::mono(9.5), p.text_muted);
            let cnt_w = (cnt_g.size().x + 9.0).max(16.0);
            let cnt_r = Rect::from_center_size(pos2(hx + cnt_w * 0.5, hcy), vec2(cnt_w, 14.0));
            ui.painter().rect_filled(cnt_r, CornerRadius::same(7), p.subtle);
            ui.painter().galley(
                pos2(cnt_r.center().x - cnt_g.size().x * 0.5, hcy - cnt_g.size().y * 0.5),
                cnt_g,
                p.text_muted,
            );

            if queued.len() > 1 {
                let clr_g = ui.painter().layout_no_wrap("Clear".to_string(), style::medium(10.0), p.text_faint);
                let clr_w = clr_g.size().x + 8.0;
                let clr_r = Rect::from_center_size(pos2(hdr_r.right() - clr_w * 0.5, hcy), vec2(clr_w, 16.0));
                let clr_resp = ui.interact(clr_r, Id::new(("chat-q-clear", pane_id)), Sense::click());
                if clr_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let clr_col = if clr_resp.hovered() { p.text } else { p.text_faint };
                let clr_draw = ui.painter().layout_no_wrap("Clear".to_string(), style::medium(10.0), clr_col);
                ui.painter().galley(pos2(clr_r.left() + 4.0, hcy - clr_draw.size().y * 0.5), clr_draw, clr_col);
                if clr_resp.clicked() {
                    clear_all = true;
                }
            }

            // Borderless hairline-separated rows (no nested box-inside-box!)
            let visible = queued.len().min(3);
            for (ix, qp) in queued.iter().take(visible).enumerate() {
                ui.painter().hline(
                    inner.left()..=inner.right(),
                    ui.cursor().top() + 0.5,
                    Stroke::new(1.0, style::soft(p.border, 0.55)),
                );
                let (rr, row_resp) = ui.allocate_exact_size(vec2(inner.width(), 25.0), Sense::hover());
                let rcy = rr.center().y;
                if row_resp.hovered() {
                    ui.painter().rect_filled(rr.shrink2(vec2(0.0, 2.0)), CornerRadius::same(6), style::soft(p.hover, 0.75));
                }

                let mut rx = rr.right() - 2.0;
                // Remove (`×`)
                let rm_r = Rect::from_center_size(pos2(rx - 10.0, rcy), vec2(20.0, 20.0));
                let rm = ui
                    .interact(rm_r, Id::new(("chat-q-rm", pane_id, ix)), Sense::click())
                    .on_hover_text(t("Remove from queue"));
                if rm.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    ui.painter().rect_filled(rm_r, CornerRadius::same(5), style::soft(p.err, 0.14));
                }
                ui.painter().text(
                    rm_r.center(),
                    Align2::CENTER_CENTER,
                    icons::X,
                    style::icon_font(10.5),
                    if rm.hovered() { p.err } else { p.text_faint },
                );
                if rm.clicked() {
                    remove_idx = Some(ix);
                }
                rx -= 22.0;

                // Edit back into composer (`↩`)
                let ed_r = Rect::from_center_size(pos2(rx - 10.0, rcy), vec2(20.0, 20.0));
                let ed = ui
                    .interact(ed_r, Id::new(("chat-q-ed", pane_id, ix)), Sense::click())
                    .on_hover_text(t("Move back to composer"));
                if ed.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    ui.painter().rect_filled(ed_r, CornerRadius::same(5), p.subtle);
                }
                ui.painter().text(
                    ed_r.center(),
                    Align2::CENTER_CENTER,
                    icons::ARROW_U_UP_LEFT,
                    style::icon_font(10.5),
                    if ed.hovered() { p.text } else { p.text_faint },
                );
                if ed.clicked() {
                    edit_idx = Some(ix);
                }
                rx -= 24.0;

                if is_idle && ix == 0 {
                    let sg = ui.painter().layout_no_wrap("Send".to_string(), style::medium(10.5), p.accent_text);
                    let sw = sg.size().x + 14.0;
                    let sr = Rect::from_center_size(pos2(rx - sw * 0.5, rcy), vec2(sw, 19.0));
                    let sresp = ui.interact(sr, Id::new(("chat-q-send", pane_id, ix)), Sense::click());
                    if sresp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    ui.painter().rect_filled(sr, CornerRadius::same(6), p.accent_tint);
                    ui.painter().galley(
                        pos2(sr.left() + 7.0, rcy - sg.size().y * 0.5),
                        sg,
                        p.accent_text,
                    );
                    if sresp.clicked() {
                        send_now_idx = Some(ix);
                    }
                    rx = sr.left() - 6.0;
                }

                // Leading subtle arrow
                let mut lx = rr.left() + 4.0;
                ui.painter().text(
                    pos2(lx + 4.0, rcy),
                    Align2::CENTER_CENTER,
                    icons::ARROW_RIGHT,
                    style::icon_font(9.5),
                    p.text_faint,
                );
                lx += 14.0;

                // Optional compact attachment badge (`[🖼 1]` / `[📎 2]`)
                if !qp.attachments.is_empty() {
                    let has_img = qp.attachments.iter().any(|a| a.is_image);
                    let badge_txt = format!("{}", qp.attachments.len());
                    let bg_g = ui.painter().layout_no_wrap(badge_txt, style::mono(9.5), p.accent_text);
                    let bw = 14.0 + bg_g.size().x + 7.0;
                    if lx + bw + 24.0 < rx {
                        let br = Rect::from_center_size(pos2(lx + bw * 0.5, rcy), vec2(bw, 16.0));
                        ui.painter().rect_filled(br, CornerRadius::same(5), p.subtle);
                        ui.painter().text(
                            pos2(br.left() + 8.0, rcy),
                            Align2::CENTER_CENTER,
                            if has_img { icons::IMAGE } else { icons::FILE_TEXT },
                            style::icon_font(9.5),
                            p.accent_text,
                        );
                        ui.painter().galley(
                            pos2(br.left() + 14.0, rcy - bg_g.size().y * 0.5),
                            bg_g,
                            p.accent_text,
                        );
                        lx = br.right() + 6.0;
                    }
                }

                let preview = if qp.text.is_empty() {
                    format!(
                        "{} attachment{}",
                        qp.attachments.len(),
                        if qp.attachments.len() == 1 { "" } else { "s" }
                    )
                } else {
                    qp.text.lines().next().unwrap_or(&qp.text).to_string()
                };
                let prev_room = (rx - lx - 6.0).max(20.0);
                let mut pj = egui::text::LayoutJob::simple_singleline(preview, FontId::proportional(11.5), p.text);
                pj.wrap = egui::text::TextWrapping::truncate_at_width(prev_room);
                let pg = ui.painter().layout_job(pj);
                let text_r = Rect::from_min_max(pos2(lx, rr.top()), pos2(rx, rr.bottom()));
                ui.painter().galley(pos2(lx, rcy - pg.size().y * 0.5), pg, p.text);
                if !qp.text.is_empty() {
                    let _ = ui.interact(text_r, Id::new(("chat-q-tip", pane_id, ix)), Sense::hover())
                        .on_hover_text(&qp.text);
                }
            }
        });

        if clear_all && let Some(c) = self.chats.get_mut(&pane_id) {
            c.queued_prompts.clear();
        } else if let Some(ix) = remove_idx
            && let Some(c) = self.chats.get_mut(&pane_id)
        {
            c.queued_prompts.remove(ix);
        } else if let Some(ix) = edit_idx
            && let Some(c) = self.chats.get_mut(&pane_id)
            && let Some(qp) = c.queued_prompts.remove(ix)
        {
            load_prompt_into_composer(c, qp.text, qp.attachments);
        } else if let Some(ix) = send_now_idx {
            let qp = self.chats.get_mut(&pane_id).and_then(|c| c.queued_prompts.remove(ix));
            if let Some(qp) = qp {
                self.chat_send_queued_prompt(pane_id, qp);
            }
        }
    }

    /// Full-resolution in-Chat image attachment lightbox overlay (closes on `Esc`, backdrop click,
    /// or `×`; optional `Open in tab` opens strictly inside the current active project).
    pub(crate) fn chat_image_preview_modal_ui(&mut self, ctx: &egui::Context) {
        let Some(path) = self.chat_image_preview.clone() else {
            if self.chat_image_preview_tex.is_some() {
                self.chat_image_preview_tex = None;
            }
            return;
        };

        let mut close = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut open_in_tab = false;

        // Lazily decode & cache the crisp full-resolution preview texture (max 2048px edge).
        let needs_load = self
            .chat_image_preview_tex
            .as_ref()
            .is_none_or(|(cached, _)| *cached != path);
        if needs_load {
            let loaded = std::fs::metadata(&path)
                .ok()
                .filter(|m| m.is_file() && m.len() <= 32 * 1024 * 1024)
                .and_then(|_| image::open(&path).ok())
                .map(|img| {
                    let orig = [img.width() as usize, img.height() as usize];
                    let scaled = if img.width() > 2048 || img.height() > 2048 {
                        img.thumbnail(2048, 2048)
                    } else {
                        img
                    };
                    let rgba = scaled.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let ci = egui::ColorImage::from_rgba_unmultiplied(
                        [w as usize, h as usize],
                        rgba.as_raw(),
                    );
                    let tex = ctx.load_texture(
                        format!("chat-lightbox:{}", path.display()),
                        ci,
                        egui::TextureOptions::LINEAR,
                    );
                    (tex, orig)
                });
            self.chat_image_preview_tex = Some((path.clone(), loaded));
        }

        let preview_info = self
            .chat_image_preview_tex
            .as_ref()
            .and_then(|(_, opt)| opt.as_ref())
            .map(|(tex, orig)| (tex.id(), *orig));

        let screen = ctx.content_rect();
        egui::Area::new(Id::new("chat-image-lightbox"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let p = style::pal(ui);
                let dark = p.is_dark();
                let (_, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(if dark { 186 } else { 150 }),
                );

                let max_card_w = (screen.width() * 0.86).clamp(320.0, 1240.0);
                let max_card_h = (screen.height() * 0.84).clamp(240.0, 880.0);
                let hdr_h = 44.0;
                let pad = 16.0;
                let max_img_w = (max_card_w - pad * 2.0).max(120.0);
                let max_img_h = (max_card_h - hdr_h - pad * 2.0).max(120.0);

                let (img_size, dims_label) = if let Some((_, [ow, oh])) = preview_info {
                    let ow_f = (ow.max(1)) as f32;
                    let oh_f = (oh.max(1)) as f32;
                    let scale = (max_img_w / ow_f).min(max_img_h / oh_f).min(1.0);
                    (vec2((ow_f * scale).max(120.0), (oh_f * scale).max(80.0)), Some(format!("{ow} × {oh}")))
                } else {
                    (vec2(380.0, 140.0), None)
                };

                let card_w = (img_size.x + pad * 2.0).clamp(340.0, max_card_w);
                let card_h = (hdr_h + img_size.y + pad * 2.0).clamp(180.0, max_card_h);
                let card_r = Rect::from_center_size(screen.center(), vec2(card_w, card_h));
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-lightbox-card", card_r);

                // Click outside the lightbox card closes it immediately.
                if bg_resp.clicked()
                    && ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| !card_r.contains(pos))
                {
                    close = true;
                }

                // Consume clicks inside the card so they don't bubble to backdrop.
                let _ = ui.interact(card_r, Id::new("chat-lightbox-card"), Sense::click());
                ui.painter().rect_filled(card_r, CornerRadius::same(14), p.menu);
                ui.painter().rect_stroke(card_r, CornerRadius::same(14), Stroke::new(1.0, p.border_strong), StrokeKind::Inside);

                // Slim header bar
                let hdr_r = Rect::from_min_size(card_r.min, vec2(card_r.width(), hdr_h));
                ui.painter().hline(
                    (card_r.left() + 1.0)..=(card_r.right() - 1.0),
                    hdr_r.bottom(),
                    Stroke::new(1.0, p.border),
                );
                let hcy = hdr_r.center().y;
                let mut rx = hdr_r.right() - 12.0;

                // Close button (`×`)
                let x_r = Rect::from_center_size(pos2(rx - 13.0, hcy), vec2(26.0, 26.0));
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-lightbox-close", x_r);
                let x_resp = ui
                    .interact(x_r, Id::new("chat-lightbox-close"), Sense::click())
                    .on_hover_text(t("Close (Esc)"));
                if x_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    ui.painter().rect_filled(x_r, CornerRadius::same(7), p.hover);
                }
                ui.painter().text(
                    x_r.center(),
                    Align2::CENTER_CENTER,
                    icons::X,
                    style::icon_font(13.0),
                    if x_resp.hovered() { p.text } else { p.text_muted },
                );
                if x_resp.clicked() {
                    close = true;
                }
                rx = x_r.left() - 8.0;

                // Esc hint chip
                let esc_g = ui.painter().layout_no_wrap("Esc".to_string(), style::mono(10.0), p.text_faint);
                let esc_w = esc_g.size().x + 12.0;
                let esc_r = Rect::from_center_size(pos2(rx - esc_w * 0.5, hcy), vec2(esc_w, 20.0));
                ui.painter().rect_filled(esc_r, CornerRadius::same(5), p.subtle);
                ui.painter().galley(pos2(esc_r.left() + 6.0, hcy - esc_g.size().y * 0.5), esc_g, p.text_faint);
                rx = esc_r.left() - 8.0;

                // Open in tab (current project)
                let tab_g = ui.painter().layout_no_wrap(t("Open in tab").to_string(), style::medium(11.0), p.text_muted);
                let tab_w = 18.0 + tab_g.size().x + 10.0;
                let tab_r = Rect::from_center_size(pos2(rx - tab_w * 0.5, hcy), vec2(tab_w, 24.0));
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-lightbox-tab", tab_r);
                let tab_resp = ui.interact(tab_r, Id::new("chat-lightbox-tab"), Sense::click());
                if tab_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                ui.painter().rect_filled(tab_r, CornerRadius::same(7), if tab_resp.hovered() { p.subtle } else { p.hover });
                let tab_col = if tab_resp.hovered() { p.text } else { p.text_muted };
                ui.painter().text(
                    pos2(tab_r.left() + 11.0, hcy),
                    Align2::CENTER_CENTER,
                    icons::ARROW_SQUARE_OUT,
                    style::icon_font(11.0),
                    tab_col,
                );
                let tab_draw = ui.painter().layout_no_wrap(t("Open in tab").to_string(), style::medium(11.0), tab_col);
                ui.painter().galley(pos2(tab_r.left() + 20.0, hcy - tab_draw.size().y * 0.5), tab_draw, tab_col);
                if tab_resp.clicked() {
                    open_in_tab = true;
                }
                rx = tab_r.left() - 10.0;

                // Left: image icon + filename + dimensions pill
                let mut lx = hdr_r.left() + 14.0;
                ui.painter().text(
                    pos2(lx + 7.0, hcy),
                    Align2::CENTER_CENTER,
                    icons::IMAGE,
                    style::icon_font(14.0),
                    p.accent_text,
                );
                lx += 22.0;

                let dims_w = dims_label.as_ref().map_or(0.0, |d| {
                    ui.painter().layout_no_wrap(d.clone(), style::mono(10.0), p.text_faint).size().x + 18.0
                });
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image")
                    .to_string();
                let name_room = (rx - lx - dims_w - 6.0).max(40.0);
                let mut nj = egui::text::LayoutJob::simple_singleline(fname, style::semibold(12.5), p.text);
                nj.wrap = egui::text::TextWrapping::truncate_at_width(name_room);
                let ng = ui.painter().layout_job(nj);
                let nw = ng.size().x;
                ui.painter().galley(pos2(lx, hcy - ng.size().y * 0.5), ng, p.text);
                lx += nw + 8.0;

                if let Some(dl) = dims_label {
                    let dg = ui.painter().layout_no_wrap(dl, style::mono(10.0), p.text_faint);
                    let dw = dg.size().x + 10.0;
                    if lx + dw <= rx {
                        let dr = Rect::from_center_size(pos2(lx + dw * 0.5, hcy), vec2(dw, 18.0));
                        ui.painter().rect_filled(dr, CornerRadius::same(5), p.subtle);
                        ui.painter().galley(pos2(dr.left() + 5.0, hcy - dg.size().y * 0.5), dg, p.text_faint);
                    }
                }

                // Centered image canvas
                let body_r = Rect::from_min_max(pos2(card_r.left() + pad, hdr_r.bottom() + pad), pos2(card_r.right() - pad, card_r.bottom() - pad));
                if let Some((tid, _)) = preview_info {
                    let ir = Rect::from_center_size(body_r.center(), img_size);
                    ui.painter().image(
                        tid,
                        ir,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(ir, CornerRadius::same(6), Stroke::new(1.0, p.border), StrokeKind::Inside);
                } else {
                    ui.painter().text(
                        body_r.center(),
                        Align2::CENTER_CENTER,
                        format!("Could not load image preview:\n{}", shorten_home(&path)),
                        FontId::proportional(12.5),
                        p.text_muted,
                    );
                }
            });

        if open_in_tab {
            self.chat_image_preview = None;
            self.chat_image_preview_tex = None;
            self.open_file_in_active(path, None);
        } else if close {
            self.chat_image_preview = None;
            self.chat_image_preview_tex = None;
        }
    }

    /// Independent sculpted floating Approval Card (self-measured height — ZERO button clipping!).
    fn render_approval_card(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        rect: Rect,
        height_id: Id,
        app: &PendingApproval,
    ) {
        let p = style::pal(ui);
        let dark = p.is_dark();

        paint_floating_card_surface(ui.painter(), rect, CornerRadius::same(16), &p, dark);

        let pad_x = 16.0;
        let pad_y = 15.0;
        let inner = Rect::from_min_max(
            pos2(rect.left() + pad_x, rect.top() + pad_y),
            pos2(rect.right() - pad_x, rect.bottom() - pad_y),
        );
        let display_title = if app.title.trim().is_empty() || app.title.trim() == app.detail.trim() {
            "Run shell command"
        } else {
            app.title.trim()
        };

        let content_resp = ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            ScrollArea::vertical()
                .id_salt(("chat-approval-scroll", pane_id))
                .max_height(inner.height())
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;

                // Row 1: Calm icon + semantic heading on left, subtle dot + status on right.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.label(
                        RichText::new(icons::TERMINAL)
                            .font(style::icon_font(13.0))
                            .color(p.text_muted),
                    );
                    ui.label(
                        RichText::new(display_title)
                            .font(style::semibold(13.0))
                            .color(p.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            RichText::new(t("Approval needed"))
                                .font(FontId::proportional(11.5))
                                .color(p.text_muted),
                        );
                        let dot = ui.allocate_exact_size(vec2(6.0, 14.0), Sense::hover()).0;
                        ui.painter().circle_filled(dot.center(), 2.6, p.warn);
                    });
                });

                ui.add_space(10.0);

                // Row 2: Inset rounded command pill (padded inside the card — never wall-to-wall!).
                egui::Frame::NONE
                    .fill(code_surface_fill(&p))
                    .corner_radius(CornerRadius::same(10))
                    .stroke(Stroke::new(1.0, p.border))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap.max_width = ui.available_width();
                        job.append(
                            "$ ",
                            0.0,
                            egui::TextFormat {
                                font_id: style::mono(12.0),
                                color: p.text_faint,
                                ..Default::default()
                            },
                        );
                        job.append(
                            app.detail.trim(),
                            0.0,
                            egui::TextFormat {
                                font_id: style::mono(12.0),
                                color: p.text,
                                ..Default::default()
                            },
                        );
                        ui.add(egui::Label::new(job).selectable(true));
                    });

                ui.add_space(12.0);

                // Row 3: Clean left-grouped action buttons + subtle cwd whisper on right.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let allow_opt = app.options.iter().find(|o| o.decision == ApprovalDecision::AllowOnce);
                    let session_opt = app.options.iter().find(|o| o.decision == ApprovalDecision::AllowSession);
                    let deny_opt = app.options.iter().find(|o| o.decision == ApprovalDecision::Deny);

                    let allow_r = action_pill_btn(
                        ui,
                        allow_opt.map_or("Allow", |o| o.label.as_str()),
                        ActionBtnKind::Primary,
                        &p,
                    );
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-btn-allow", allow_r.rect);
                    if allow_r.clicked() {
                        self.actions.push(Action::ChatResolveApproval {
                            pane: pane_id,
                            request_id: app.request_id.clone(),
                            decision: ApprovalDecision::AllowOnce,
                            option_id: allow_opt.map(|o| o.id.clone()),
                        });
                    }
                    if let Some(sopt) = session_opt {
                        let sess_r = action_pill_btn(ui, &sopt.label, ActionBtnKind::Secondary, &p);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-btn-allow-session", sess_r.rect);
                        if sess_r.clicked() {
                            self.actions.push(Action::ChatResolveApproval {
                                pane: pane_id,
                                request_id: app.request_id.clone(),
                                decision: ApprovalDecision::AllowSession,
                                option_id: Some(sopt.id.clone()),
                            });
                        }
                    }
                    let deny_r = action_pill_btn(
                        ui,
                        deny_opt.map_or("Deny", |o| o.label.as_str()),
                        ActionBtnKind::Danger,
                        &p,
                    );
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-btn-deny", deny_r.rect);
                    if deny_r.clicked() {
                        self.actions.push(Action::ChatResolveApproval {
                            pane: pane_id,
                            request_id: app.request_id.clone(),
                            decision: ApprovalDecision::Deny,
                            option_id: deny_opt.map(|o| o.id.clone()),
                        });
                    }

                        if let Some(cwd) = &app.cwd {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(truncate_line(&shorten_home(std::path::Path::new(cwd)), 34))
                                        .font(style::mono(10.5))
                                        .color(p.text_ghost),
                                );
                            });
                        }
                    });
                })
                .response
            })
            .inner
        });

        let exact_h = content_resp.inner.rect.height().ceil() + pad_y * 2.0;
        let prev_h = ui.ctx().data(|d| d.get_temp::<f32>(height_id));
        if prev_h.is_none_or(|ph| (ph - exact_h).abs() > 1.5) {
            ui.ctx().data_mut(|d| d.insert_temp(height_id, exact_h));
            ui.ctx().request_repaint();
        }
    }

    /// Independent sculpted floating Multi-Question Card (supports 1 or N questions, single-select
    /// radio & multi-select checkboxes, wrapped labels, `Recommended` pills, and self-measured height!).
    #[allow(clippy::too_many_arguments)]
    fn render_question_card(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        rect: Rect,
        height_id: Id,
        q: &PendingQuestion,
        kb_nav_active: bool,
        allow_digit_and_space_keys: bool,
    ) {
        if q.questions.is_empty() {
            return;
        }
        let p = style::pal(ui);
        let dark = p.is_dark();

        #[cfg(debug_assertions)]
        crate::devtest::record("chat-question-card", rect);
        paint_floating_card_surface(ui.painter(), rect, CornerRadius::same(16), &p, dark);

        let total_q = q.questions.len();
        let (active_step, mut focused_opt, current_selections) = self
            .chats
            .get(&pane_id)
            .map(|c| {
                (
                    c.question_draft.active_step.min(total_q - 1),
                    c.question_draft.focused_opt,
                    c.question_draft.selections.clone(),
                )
            })
            .unwrap_or((0, 0, std::collections::BTreeMap::new()));

        let qi = &q.questions[active_step];
        let opt_count = qi.options.len().min(9);
        if opt_count > 0 {
            focused_opt = focused_opt.min(opt_count - 1);
        } else {
            focused_opt = 0;
        }
        let is_single_instant = total_q == 1 && !qi.multi_select;

        let mut next_step_req: Option<usize> = None;
        let mut toggle_opt: Option<(usize, String, bool, bool)> = None; // (step, label, multi, via_keyboard)
        let mut hovered_opt: Option<usize> = None;
        let mut submit_now = false;
        let mut dismiss_now = false;

        // Keyboard arrow navigation (`↑` / `↓` / `←` / `→` + `Enter`, plus `1–6` / `Space` when
        // composer isn't focused). Runs BEFORE composer TextEdit so empty-composer arrows move
        // directly through choices just like TUI menus!
        if kb_nav_active && opt_count > 0 {
            let mut moved_focus: Option<usize> = None;
            let mut picked_idx: Option<usize> = None;
            let mut step_delta: i32 = 0;
            let mut cmd_submit = false;
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    moved_focus = Some((focused_opt + 1) % opt_count);
                } else if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    moved_focus = Some(if focused_opt == 0 { opt_count - 1 } else { focused_opt - 1 });
                } else if total_q > 1 && i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                    step_delta = -1;
                } else if total_q > 1 && i.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                    step_delta = 1;
                } else if i.consume_key(egui::Modifiers::COMMAND, Key::Enter) {
                    cmd_submit = true;
                } else if (!i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, Key::Enter))
                    || (allow_digit_and_space_keys
                        && qi.multi_select
                        && i.consume_key(egui::Modifiers::NONE, Key::Space))
                {
                    picked_idx = Some(focused_opt);
                } else if allow_digit_and_space_keys {
                    let num_keys = [
                        Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5,
                        Key::Num6, Key::Num7, Key::Num8, Key::Num9,
                    ];
                    for (ix, key) in num_keys.into_iter().enumerate() {
                        if ix < opt_count && i.consume_key(egui::Modifiers::NONE, key) {
                            moved_focus = Some(ix);
                            picked_idx = Some(ix);
                            break;
                        }
                    }
                }
            });
            if let Some(nf) = moved_focus {
                focused_opt = nf;
                if let Some(chat) = self.chats.get_mut(&pane_id) {
                    chat.question_draft.focused_opt = nf;
                }
            }
            if step_delta < 0 && active_step > 0 {
                next_step_req = Some(active_step - 1);
            } else if step_delta > 0 && active_step + 1 < total_q {
                next_step_req = Some(active_step + 1);
            }
            if cmd_submit {
                submit_now = true;
            } else if let Some(ix) = picked_idx
                && let Some(opt) = qi.options.get(ix)
            {
                toggle_opt = Some((active_step, opt.label.clone(), qi.multi_select, true));
            }
        }

        let pad_x = 16.0;
        let pad_y = 15.0;
        let inner = Rect::from_min_max(
            pos2(rect.left() + pad_x, rect.top() + pad_y),
            pos2(rect.right() - pad_x, rect.bottom() - pad_y),
        );

        let content_resp = ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            ScrollArea::vertical()
                .id_salt(("chat-question-scroll", pane_id))
                .max_height(inner.height())
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;

                // Top Step Strip when multiple questions exist (1 / 3, clickable step pills + mode hint).
                if total_q > 1 {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        for step_ix in 0..total_q {
                            let is_cur = step_ix == active_step;
                            let is_done = current_selections
                                .get(&step_ix)
                                .is_some_and(|v| !v.is_empty());
                            let pill_w = 24.0;
                            let (pr, r) = ui.allocate_exact_size(vec2(pill_w, 22.0), Sense::click());
                            if r.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            let bg = if is_cur {
                                p.text
                            } else if is_done {
                                style::tint(p.ok, dark)
                            } else if r.hovered() {
                                p.subtle
                            } else {
                                p.hover
                            };
                            let fg = if is_cur {
                                style::opaque_palette(dark).canvas
                            } else if is_done {
                                p.ok
                            } else {
                                p.text_faint
                            };
                            ui.painter().rect_filled(pr, CornerRadius::same(7), bg);
                            if !is_cur {
                                ui.painter().rect_stroke(
                                    pr,
                                    CornerRadius::same(7),
                                    Stroke::new(
                                        1.0,
                                        if is_done { style::soft(p.ok, 0.35) } else { p.border },
                                    ),
                                    StrokeKind::Inside,
                                );
                            }
                            if is_done && !is_cur {
                                ui.painter().text(
                                    pr.center(),
                                    Align2::CENTER_CENTER,
                                    icons::CHECK,
                                    style::icon_font(11.0),
                                    fg,
                                );
                            } else {
                                ui.painter().text(
                                    pr.center(),
                                    Align2::CENTER_CENTER,
                                    format!("{}", step_ix + 1),
                                    style::semibold(11.0),
                                    fg,
                                );
                            }
                            if r.clicked() {
                                next_step_req = Some(step_ix);
                            }
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("{} / {}", active_step + 1, total_q))
                                .font(style::mono(11.0))
                                .color(p.text_faint),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let hint = if qi.multi_select {
                                t("Select one or more")
                            } else {
                                t("Choose one")
                            };
                            ui.label(
                                RichText::new(hint)
                                    .font(FontId::proportional(11.5))
                                    .color(p.text_faint),
                            );
                        });
                    });
                    ui.add_space(10.0);
                }

                // Question Prompt Row (wrapped cleanly, never overflows)
                if total_q == 1 {
                    ui.horizontal_top(|ui| {
                        let hint = if qi.multi_select { t("Select one or more") } else { t("Choose one") };
                        let hint_g = ui.painter().layout_no_wrap(hint.to_string(), FontId::proportional(11.5), p.text_faint);
                        let prompt_w = (ui.available_width() - hint_g.size().x - 16.0).max(140.0);
                        ui.allocate_ui(vec2(prompt_w, 0.0), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&qi.prompt).font(style::semibold(13.5)).color(p.text),
                                )
                                .wrap(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            ui.label(RichText::new(hint).font(FontId::proportional(11.5)).color(p.text_faint));
                        });
                    });
                } else {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&qi.prompt).font(style::semibold(13.5)).color(p.text),
                        )
                        .wrap(),
                    );
                }

                ui.add_space(10.0);

                // Selectable Option Rows (wrapped auto-height so long labels & descriptions never clip!)
                let chosen_here = current_selections.get(&active_step);
                ui.spacing_mut().item_spacing.y = 6.0;
                for (idx, opt) in qi.options.iter().take(9).enumerate() {
                    let is_selected = chosen_here.is_some_and(|v| v.iter().any(|s| s == &opt.label));
                    let is_kb_focused = kb_nav_active && idx == focused_opt;
                    let rec_w = if opt.recommended { 88.0 } else { 0.0 };
                    let key_w = 24.0;
                    let avail_w = ui.available_width();
                    let label_max_w = (avail_w - 38.0 - 14.0 - rec_w - key_w).max(100.0);
                    let lbl_font = if is_selected || is_kb_focused { style::medium(12.5) } else { FontId::proportional(12.5) };
                    let lbl_galley = ui
                        .painter()
                        .layout(opt.label.clone(), lbl_font.clone(), p.text, label_max_w);
                    let desc_str = opt
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let desc_galley = desc_str.map(|d| {
                        ui.painter()
                            .layout(d.to_string(), FontId::proportional(11.0), p.text_faint, label_max_w)
                    });
                    let content_h = lbl_galley.size().y
                        + desc_galley.as_ref().map_or(0.0, |dg| dg.size().y + 3.0);
                    let row_h = (content_h.ceil() + 18.0).max(36.0);

                    let (row_r, resp) = ui.allocate_exact_size(vec2(avail_w, row_h), Sense::click());
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("chat-q-opt-{idx}"), row_r);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        hovered_opt = Some(idx);
                    }

                    let row_rad = CornerRadius::same(10);
                    let highlight = is_selected || is_kb_focused || resp.hovered();
                    let row_bg = if is_selected {
                        p.accent_tint
                    } else if is_kb_focused || resp.hovered() {
                        p.subtle
                    } else {
                        Color32::from_rgba_unmultiplied(
                            if dark { 255 } else { 0 },
                            if dark { 255 } else { 0 },
                            if dark { 255 } else { 0 },
                            if dark { 6 } else { 5 },
                        )
                    };
                    let row_stroke = if is_selected {
                        Stroke::new(1.0, style::soft(p.accent, if dark { 0.58 } else { 0.45 }))
                    } else if is_kb_focused {
                        Stroke::new(1.2, style::soft(p.accent, if dark { 0.65 } else { 0.55 }))
                    } else if resp.hovered() {
                        Stroke::new(1.0, p.border_strong)
                    } else {
                        Stroke::new(1.0, p.border)
                    };
                    ui.painter().rect_filled(row_r, row_rad, row_bg);
                    ui.painter().rect_stroke(row_r, row_rad, row_stroke, StrokeKind::Inside);

                    // Left indicator: crisp Radio circle (single) OR rounded Checkbox (multi)
                    let ind_c = pos2(row_r.left() + 18.0, row_r.center().y);
                    if qi.multi_select {
                        let box_r = Rect::from_center_size(ind_c, vec2(15.0, 15.0));
                        let box_rad = CornerRadius::same(4);
                        if is_selected {
                            ui.painter().rect_filled(box_r, box_rad, p.accent);
                            ui.painter().text(
                                box_r.center(),
                                Align2::CENTER_CENTER,
                                icons::CHECK,
                                style::icon_font(10.5),
                                p.on_accent,
                            );
                        } else {
                            ui.painter().rect_stroke(
                                box_r,
                                box_rad,
                                Stroke::new(1.3, if highlight { p.text_muted } else { p.border_heavy }),
                                StrokeKind::Inside,
                            );
                        }
                    } else {
                        let ring_col = if is_selected || is_kb_focused {
                            p.accent_text
                        } else if resp.hovered() {
                            p.text_muted
                        } else {
                            p.border_heavy
                        };
                        ui.painter().circle_stroke(ind_c, 6.5, Stroke::new(1.4, ring_col));
                        if is_selected {
                            ui.painter().circle_filled(ind_c, 3.2, ring_col);
                        }
                    }

                    // Wrapped Option Label (+ optional subtle description)
                    let text_col = if highlight { p.text } else { p.text_muted };
                    let galley_draw = ui
                        .painter()
                        .layout(opt.label.clone(), lbl_font, text_col, label_max_w);
                    let gy = row_r.center().y - content_h * 0.5;
                    let lbl_h = galley_draw.size().y;
                    ui.painter().galley(pos2(row_r.left() + 36.0, gy), galley_draw, text_col);
                    if let Some(dg) = desc_galley {
                        ui.painter().galley(pos2(row_r.left() + 36.0, gy + lbl_h + 3.0), dg, p.text_faint);
                    }

                    // Right side: compact keycap number (`1`..`6`) + optional `Recommended` pill
                    let mut right_x = row_r.right() - 10.0;
                    let kr = Rect::from_center_size(pos2(right_x - 9.0, row_r.center().y), vec2(18.0, 18.0));
                    ui.painter().rect_filled(kr, CornerRadius::same(5), if is_kb_focused { p.accent_tint } else { p.hover });
                    ui.painter().text(
                        kr.center(),
                        Align2::CENTER_CENTER,
                        format!("{}", idx + 1),
                        style::mono(10.0),
                        if is_kb_focused { p.accent_text } else { p.text_faint },
                    );
                    right_x = kr.left() - 6.0;

                    if opt.recommended {
                        let badge_g = ui.painter().layout_no_wrap(
                            "Recommended".to_string(),
                            style::medium(10.5),
                            p.accent_text,
                        );
                        let bw = badge_g.size().x + 12.0;
                        let br = Rect::from_center_size(
                            pos2(right_x - bw * 0.5, row_r.center().y),
                            vec2(bw, 20.0),
                        );
                        ui.painter().rect_filled(br, CornerRadius::same(6), p.accent_tint);
                        ui.painter().galley(
                            pos2(br.left() + 6.0, br.center().y - badge_g.size().y * 0.5),
                            badge_g,
                            p.accent_text,
                        );
                    }

                    if resp.clicked() {
                        toggle_opt = Some((active_step, opt.label.clone(), qi.multi_select, false));
                    }
                }

                // Footer Controls (keyboard hint + step progress + actions)
                let show_footer = true;
                if show_footer {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let answered_count = (0..total_q)
                            .filter(|ix| current_selections.get(ix).is_some_and(|v| !v.is_empty()))
                            .count();

                        if total_q > 1 {
                            ui.label(
                                RichText::new(format!("{answered_count} of {total_q} answered · ↑↓ Enter"))
                                    .font(FontId::proportional(11.0))
                                    .color(p.text_faint),
                            );
                        } else {
                            let hint = if qi.multi_select {
                                "↑↓ navigate · Enter toggle · ⌘Enter submit"
                            } else {
                                "↑↓ navigate · Enter select"
                            };
                            ui.label(
                                RichText::new(hint)
                                    .font(FontId::proportional(11.0))
                                    .color(p.text_faint),
                            );
                        }
                        if q.submit_mode == QuestionSubmitMode::ReplyMessage
                            && quiet_text_btn(ui, t("Dismiss"), p.text_faint, p.hover).clicked()
                        {
                            dismiss_now = true;
                        }

                        if !is_single_instant {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let is_last = active_step + 1 >= total_q;
                                if is_last || answered_count == total_q {
                                    let can_submit = answered_count > 0;
                                    let btn_lbl = if total_q > 1 { t("Submit answers") } else { t("Submit") };
                                    let sr = action_pill_btn(
                                        ui,
                                        btn_lbl,
                                        if can_submit { ActionBtnKind::Primary } else { ActionBtnKind::Secondary },
                                        &p,
                                    );
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record("chat-q-submit", sr.rect);
                                    if can_submit && sr.clicked() {
                                        submit_now = true;
                                    }
                                } else if action_pill_btn(ui, t("Next"), ActionBtnKind::Primary, &p).clicked() {
                                    next_step_req = Some((active_step + 1).min(total_q - 1));
                                }
                                if active_step > 0
                                    && action_pill_btn(ui, t("Back"), ActionBtnKind::Secondary, &p).clicked()
                                {
                                    next_step_req = Some(active_step - 1);
                                }
                            });
                        }
                    });
                }
            })
            .response
            })
            .inner
        });

        let exact_h = content_resp.inner.rect.height().ceil() + pad_y * 2.0;
        let prev_h = ui.ctx().data(|d| d.get_temp::<f32>(height_id));
        if prev_h.is_none_or(|ph| (ph - exact_h).abs() > 1.5) {
            ui.ctx().data_mut(|d| d.insert_temp(height_id, exact_h));
            ui.ctx().request_repaint();
        }

        if let Some(h) = hovered_opt
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            chat.question_draft.focused_opt = h;
        }
        // Apply option clicks & step changes
        if dismiss_now {
            self.actions.push(Action::ChatDismissQuestion(pane_id));
            return;
        }
        if let Some((step_ix, label, multi, via_kb)) = toggle_opt {
            if is_single_instant {
                let mut answers = std::collections::BTreeMap::new();
                answers.insert(qi.id.clone(), vec![label]);
                self.actions.push(Action::ChatResolveQuestion {
                    pane: pane_id,
                    request_id: q.request_id.clone(),
                    answers,
                });
                return;
            }
            if let Some(chat) = self.chats.get_mut(&pane_id) {
                let entry = chat.question_draft.selections.entry(step_ix).or_default();
                if multi {
                    if let Some(pos) = entry.iter().position(|s| s == &label) {
                        entry.remove(pos);
                    } else {
                        entry.push(label);
                    }
                } else {
                    entry.clear();
                    entry.push(label);
                    // Smoothly advance to the next unanswered step on single-select!
                    if let Some(next_unanswered) = ((step_ix + 1)..total_q)
                        .find(|ix| chat.question_draft.selections.get(ix).is_none_or(Vec::is_empty))
                    {
                        chat.question_draft.active_step = next_unanswered;
                        chat.question_draft.focused_opt = 0;
                    } else if via_kb {
                        // Keyboard `Enter` on the last question when all steps are answered
                        // submits right away for zero-friction TUI-speed flow!
                        let all_answered = (0..total_q)
                            .all(|ix| chat.question_draft.selections.get(&ix).is_some_and(|v| !v.is_empty()));
                        if all_answered {
                            submit_now = true;
                        }
                    }
                }
            }
        }
        if let Some(step) = next_step_req
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            chat.question_draft.active_step = step.min(total_q - 1);
            chat.question_draft.focused_opt = 0;
        }
        if submit_now {
            let mut answers = std::collections::BTreeMap::new();
            if let Some(chat) = self.chats.get(&pane_id) {
                for (ix, item) in q.questions.iter().enumerate() {
                    if let Some(vals) = chat.question_draft.selections.get(&ix)
                        && !vals.is_empty()
                    {
                        answers.insert(item.id.clone(), vals.clone());
                    }
                }
            }
            if !answers.is_empty() {
                self.actions.push(Action::ChatResolveQuestion {
                    pane: pane_id,
                    request_id: q.request_id.clone(),
                    answers,
                });
            }
        }
    }

    fn compute_active_autocomplete(&mut self, pane_id: PaneId) -> Option<ActiveAutocomplete> {
        let (text, has_dollar_skills, dismissed, has_popover) = {
            let chat = self.chats.get(&pane_id)?;
            let has_dollar = chat.commands.iter().any(|c| c.trigger_prefix == '$');
            (
                chat.composer_text.clone(),
                has_dollar,
                chat.ac_dismissed_token.clone(),
                chat.active_popover != ChatPopover::None,
            )
        };
        if has_popover {
            return None;
        }
        let trigger = chat_autocomplete::detect_composer_trigger(&text, has_dollar_skills)?;
        if dismissed.as_deref() == Some(trigger.raw_token()) {
            return None;
        }
        if dismissed.is_some()
            && let Some(chat) = self.chats.get_mut(&pane_id)
        {
            chat.ac_dismissed_token = None;
        }

        match &trigger {
            ComposerTrigger::File { query, .. } => {
                let proj_id = self.panes.get(&pane_id).map(|p| p.project).or(self.active);
                if let Some(pid) = proj_id {
                    self.want_project_files(pid);
                }
                let root = proj_id
                    .and_then(|pid| self.project(pid))
                    .map(|pr| pr.path.clone())
                    .or_else(|| self.panes.get(&pane_id).map(|p| p.cwd.clone()))
                    .unwrap_or_default();
                let files = proj_id
                    .and_then(|pid| self.project_files.get(&pid))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let open_files: Vec<std::path::PathBuf> = proj_id
                    .and_then(|pid| self.editors.get(&pid))
                    .map(|ed| {
                        ed.files
                            .iter()
                            .filter_map(|f| f.path.strip_prefix(&root).ok().map(std::path::Path::to_path_buf))
                            .collect()
                    })
                    .unwrap_or_default();
                let candidates = chat_autocomplete::build_file_candidates(files, &open_files, query, 40);
                let indexing = proj_id.is_some_and(|pid| !self.project_files.contains_key(&pid));
                Some(ActiveAutocomplete {
                    trigger,
                    kind: AutocompleteKind::Files { candidates, indexing },
                })
            }
            ComposerTrigger::Command { start, query, prefix, .. } => {
                let chat = self.chats.get(&pane_id)?;
                let candidates =
                    chat_autocomplete::build_command_candidates(chat, *prefix, query, *start == 0);
                Some(ActiveAutocomplete {
                    trigger,
                    kind: AutocompleteKind::Commands {
                        agent: chat.agent,
                        candidates,
                    },
                })
            }
        }
    }

    fn accept_autocomplete_item(
        &mut self,
        pane_id: PaneId,
        composer_id: Id,
        ctx: &egui::Context,
        ac: &ActiveAutocomplete,
        idx: usize,
    ) {
        let start = ac.trigger.start();
        match &ac.kind {
            AutocompleteKind::Files { candidates, .. } => {
                let Some(item) = candidates.get(idx) else { return };
                let mut new_len = 0usize;
                if let Some(chat) = self.chats.get_mut(&pane_id) {
                    chat.composer_text.truncate(start);
                    chat.composer_text.push('@');
                    chat.composer_text.push_str(&item.rel_path);
                    chat.composer_text.push(' ');
                    chat.ac_selected = 0;
                    chat.ac_dismissed_token = None;
                    chat.cursor_to_end = true;
                    new_len = chat.composer_text.chars().count();
                }
                ctx.memory_mut(|m| m.request_focus(composer_id));
                set_composer_cursor_end(ctx, composer_id, new_len);
            }
            AutocompleteKind::Commands { candidates, .. } => {
                let Some(cmd) = candidates.get(idx) else { return };
                let full_cmd = format!("{}{}", cmd.trigger_prefix, cmd.name);
                if cmd.execute_immediately {
                    let busy = self.chats.get(&pane_id).is_some_and(|c| c.turn_state.is_busy());
                    if busy && !crate::chat::is_local_chat_command(&full_cmd) {
                        self.toast(t("Wait for the current turn before running this command").into());
                        return;
                    }
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.clear();
                        chat.ac_selected = 0;
                        chat.ac_dismissed_token = None;
                    }
                    self.actions.push(Action::ChatSend {
                        pane: pane_id,
                        text: full_cmd,
                    });
                } else {
                    let mut new_len = 0usize;
                    if let Some(chat) = self.chats.get_mut(&pane_id) {
                        chat.composer_text.truncate(start);
                        chat.composer_text.push_str(&full_cmd);
                        chat.composer_text.push(' ');
                        chat.ac_selected = 0;
                        chat.ac_dismissed_token = None;
                        chat.cursor_to_end = true;
                        new_len = chat.composer_text.chars().count();
                    }
                    ctx.memory_mut(|m| m.request_focus(composer_id));
                    set_composer_cursor_end(ctx, composer_id, new_len);
                }
            }
        }
    }

    fn render_chat_autocomplete(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        composer_rect: Rect,
        composer_id: Id,
        ac: ActiveAutocomplete,
    ) {
        let p = style::pal(ui);
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let pop_w = composer_rect.width().clamp(280.0, 540.0);
        let x = composer_rect
            .left()
            .clamp(screen.left() + 8.0, (screen.right() - pop_w - 8.0).max(8.0));
        let y = (composer_rect.top() - 8.0).max(screen.top() + 80.0);

        let cur_sel = self
            .chats
            .get(&pane_id)
            .map_or(0, |c| c.ac_selected)
            .min(ac.len().saturating_sub(1));
        let pointer_moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let prev_sel_id = Id::new(("chat-ac-prev-sel", pane_id));
        let prev_sel: Option<usize> = ctx.data(|d| d.get_temp(prev_sel_id));
        let scroll_to_selected = prev_sel != Some(cur_sel) && !pointer_moved;
        ctx.data_mut(|d| d.insert_temp(prev_sel_id, cur_sel));
        let mut clicked_idx: Option<usize> = None;
        let mut hovered_idx: Option<usize> = None;

        let resp = egui::Area::new(Id::new(("chat-ac-popover", pane_id)))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(x, y))
            .show(&ctx, |ui| {
                popover_frame(&p).show(ui, |ui| {
                    let inner_w = pop_w - 16.0;
                    ui.set_width(inner_w);

                    // Clean header row
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        match &ac.kind {
                            AutocompleteKind::Files { candidates, indexing } => {
                                ui.label(
                                    RichText::new("@ Files")
                                        .font(style::semibold(11.5))
                                        .color(p.text),
                                );
                                let sub = if *indexing {
                                    "indexing…".to_string()
                                } else {
                                    format!("{} matches", candidates.len())
                                };
                                ui.label(RichText::new(sub).font(style::mono(10.0)).color(p.text_faint));
                            }
                            AutocompleteKind::Commands { agent, candidates } => {
                                let hdr = match ac.trigger {
                                    ComposerTrigger::Command { prefix: '$', .. } => "$ Skills",
                                    _ => "/ Commands & Skills",
                                };
                                ui.label(
                                    RichText::new(hdr)
                                        .font(style::semibold(11.5))
                                        .color(p.text),
                                );
                                ui.label(
                                    RichText::new(format!("{} · {}", agent.label(), candidates.len()))
                                        .font(style::mono(10.0))
                                        .color(p.text_faint),
                                );
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("↑↓ · Tab/↵ · Esc")
                                    .font(FontId::proportional(10.0))
                                    .color(p.text_ghost),
                            );
                        });
                    });
                    ui.add_space(6.0);

                    match &ac.kind {
                        AutocompleteKind::Files { candidates, indexing } => {
                            if candidates.is_empty() {
                                let msg = if *indexing {
                                    "Indexing workspace files…"
                                } else {
                                    "No matching files in this project"
                                };
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(msg)
                                            .font(FontId::proportional(12.0))
                                            .color(p.text_faint),
                                    );
                                });
                            } else {
                                let desired_h = ((candidates.len() as f32) * 34.0).clamp(36.0, 272.0);
                                ScrollArea::vertical()
                                    .id_salt(("chat-ac-files-scroll", pane_id))
                                    .min_scrolled_height(desired_h)
                                    .max_height(desired_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        for (ix, f) in candidates.iter().enumerate() {
                                            let selected = ix == cur_sel;
                                            let (rr, r) = ui.allocate_exact_size(vec2(inner_w, 32.0), Sense::click());
                                            #[cfg(debug_assertions)]
                                            if ix < 6 {
                                                crate::devtest::record(format!("chat-ac-item-{ix}"), rr);
                                            }
                                            if selected && scroll_to_selected {
                                                r.scroll_to_me(None);
                                            }
                                            if r.hovered() {
                                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                                if pointer_moved {
                                                    hovered_idx = Some(ix);
                                                }
                                            }
                                            let rad = CornerRadius::same(7);
                                            if selected {
                                                ui.painter().rect_filled(rr, rad, p.subtle);
                                                ui.painter().rect_stroke(rr, rad, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
                                            } else if r.hovered() {
                                                ui.painter().rect_filled(rr, rad, p.hover);
                                            }

                                            // Native TernaryCode file-type icon
                                            icons::paint_entry_icon(
                                                ui.painter(),
                                                pos2(rr.left() + 15.0, rr.center().y),
                                                13.5,
                                                &f.file_name,
                                                false,
                                                false,
                                                false,
                                                false,
                                                &p,
                                            );

                                            let name_g = ui.painter().layout_no_wrap(
                                                truncate_line(&f.file_name, 34),
                                                if selected { style::semibold(12.5) } else { style::medium(12.5) },
                                                if selected { p.text } else { p.text_muted },
                                            );
                                            let nw = name_g.size().x;
                                            ui.painter().galley(
                                                pos2(rr.left() + 30.0, rr.center().y - name_g.size().y * 0.5),
                                                name_g,
                                                if selected { p.text } else { p.text_muted },
                                            );

                                            if f.is_open_tab {
                                                let badge_g = ui.painter().layout_no_wrap(
                                                    "open".to_string(),
                                                    style::mono(9.5),
                                                    p.accent_text,
                                                );
                                                let bw = badge_g.size().x + 10.0;
                                                let br = Rect::from_center_size(
                                                    pos2(rr.right() - 8.0 - bw * 0.5, rr.center().y),
                                                    vec2(bw, 17.0),
                                                );
                                                ui.painter().rect_filled(br, CornerRadius::same(5), p.accent_tint);
                                                ui.painter().galley(
                                                    pos2(br.left() + 5.0, br.center().y - badge_g.size().y * 0.5),
                                                    badge_g,
                                                    p.accent_text,
                                                );
                                            } else if !f.parent_dir.is_empty() {
                                                let max_dir_w = (rr.width() - 36.0 - nw - 16.0).max(40.0);
                                                let max_chars = ((max_dir_w / 6.5) as usize).clamp(12, 48);
                                                let dir_s = truncate_line(&f.parent_dir, max_chars);
                                                ui.painter().text(
                                                    pos2(rr.right() - 8.0, rr.center().y),
                                                    Align2::RIGHT_CENTER,
                                                    dir_s,
                                                    style::mono(10.5),
                                                    p.text_faint,
                                                );
                                            }

                                            if r.clicked() {
                                                clicked_idx = Some(ix);
                                            }
                                        }
                                    });
                            }
                        }
                        AutocompleteKind::Commands { candidates, .. } => {
                            if candidates.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("No matching commands or skills")
                                            .font(FontId::proportional(12.0))
                                            .color(p.text_faint),
                                    );
                                });
                            } else {
                                let est_h: f32 = candidates
                                    .iter()
                                    .map(|c| if c.description.is_empty() { 32.0 } else { 46.0 })
                                    .sum();
                                let desired_h = est_h.clamp(44.0, 294.0);
                                ScrollArea::vertical()
                                    .id_salt(("chat-ac-cmds-scroll", pane_id))
                                    .min_scrolled_height(desired_h)
                                    .max_height(desired_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        for (ix, cmd) in candidates.iter().enumerate() {
                                            let selected = ix == cur_sel;
                                            let has_desc = !cmd.description.is_empty();
                                            let row_h = if has_desc { 44.0 } else { 30.0 };
                                            let (rr, r) = ui.allocate_exact_size(vec2(inner_w, row_h), Sense::click());
                                            #[cfg(debug_assertions)]
                                            if ix < 6 {
                                                crate::devtest::record(format!("chat-ac-item-{ix}"), rr);
                                            }
                                            if selected && scroll_to_selected {
                                                r.scroll_to_me(None);
                                            }
                                            if r.hovered() {
                                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                                if pointer_moved {
                                                    hovered_idx = Some(ix);
                                                }
                                            }
                                            let rad = CornerRadius::same(8);
                                            if selected {
                                                ui.painter().rect_filled(rr, rad, p.subtle);
                                                ui.painter().rect_stroke(rr, rad, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
                                            } else if r.hovered() {
                                                ui.painter().rect_filled(rr, rad, p.hover);
                                            }

                                            let y_top = if has_desc { rr.top() + 14.0 } else { rr.center().y };
                                            // Right-aligned subtle category badge first so left label + hint clip cleanly.
                                            let (badge_fg, badge_bg) = match cmd.badge {
                                                "Skill" => (p.accent_text, p.accent_tint),
                                                "Built-in" => (p.text_muted, p.hover),
                                                _ => (p.text_faint, p.hover),
                                            };
                                            let bg_g = ui.painter().layout_no_wrap(cmd.badge.to_string(), FontId::proportional(10.0), badge_fg);
                                            let bw = bg_g.size().x + 10.0;
                                            let br = Rect::from_center_size(
                                                pos2(rr.right() - 8.0 - bw * 0.5, y_top),
                                                vec2(bw, 17.0),
                                            );
                                            ui.painter().rect_filled(br, CornerRadius::same(5), badge_bg);
                                            ui.painter().galley(
                                                pos2(br.left() + 5.0, br.center().y - bg_g.size().y * 0.5),
                                                bg_g,
                                                badge_fg,
                                            );

                                            let left_limit = (br.left() - 8.0).max(rr.left() + 20.0);
                                            let cmd_lbl = format!("{}{}", cmd.trigger_prefix, cmd.name);
                                            let cmd_col = if selected { p.text } else { p.text_muted };
                                            let mut cj = egui::text::LayoutJob::simple_singleline(cmd_lbl, style::mono_semibold(12.0), cmd_col);
                                            cj.wrap = egui::text::TextWrapping::truncate_at_width((left_limit - (rr.left() + 10.0)).max(20.0));
                                            let cmd_g = ui.painter().layout_job(cj);
                                            let cw = cmd_g.size().x;
                                            ui.painter().galley(
                                                pos2(rr.left() + 10.0, y_top - cmd_g.size().y * 0.5),
                                                cmd_g,
                                                cmd_col,
                                            );
                                            if let Some(hint) = &cmd.argument_hint {
                                                let hint_x = rr.left() + 10.0 + cw + 7.0;
                                                let hint_room = left_limit - hint_x;
                                                if hint_room > 24.0 {
                                                    let mut hj = egui::text::LayoutJob::simple_singleline(hint.clone(), style::mono(10.5), p.text_ghost);
                                                    hj.wrap = egui::text::TextWrapping::truncate_at_width(hint_room);
                                                    let hg = ui.painter().layout_job(hj);
                                                    ui.painter().galley(pos2(hint_x, y_top - hg.size().y * 0.5), hg, p.text_ghost);
                                                }
                                            }

                                            if has_desc {
                                                let max_chars = ((inner_w - 20.0) / 6.0) as usize;
                                                ui.painter().text(
                                                    pos2(rr.left() + 10.0, rr.top() + 31.0),
                                                    Align2::LEFT_CENTER,
                                                    truncate_line(&cmd.description, max_chars.clamp(30, 86)),
                                                    FontId::proportional(11.0),
                                                    p.text_faint,
                                                );
                                            }

                                            if r.clicked() {
                                                clicked_idx = Some(ix);
                                            }
                                        }
                                    });
                            }
                        }
                    }
                });
            });
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-ac-popover", resp.response.rect);

        if let Some(hix) = hovered_idx
            && let Some(c) = self.chats.get_mut(&pane_id)
        {
            c.ac_selected = hix;
        }
        if let Some(cix) = clicked_idx {
            self.accept_autocomplete_item(pane_id, composer_id, &ctx, &ac, cix);
        } else if clicked_outside(&ctx, resp.response.rect, composer_rect)
            && let Some(c) = self.chats.get_mut(&pane_id)
        {
            c.ac_dismissed_token = Some(ac.trigger.raw_token().to_string());
        }
    }

    fn render_chat_popovers(
        &mut self,
        ui: &mut Ui,
        pane_id: PaneId,
        composer_rect: Rect,
        composer_id: Id,
        triggers: &ComposerTriggerRects,
    ) {
        let Some(active) = self.chats.get(&pane_id).map(|c| c.active_popover) else {
            return;
        };
        if active == ChatPopover::None {
            return;
        }
        let p = style::pal(ui);
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let mut close_pop = false;

        match active {
            ChatPopover::Attach => {
                let pop_w = 248.0;
                let x = composer_rect
                    .left()
                    .clamp(screen.left() + 8.0, (screen.right() - pop_w - 8.0).max(8.0));
                let y = (composer_rect.top() - 8.0).max(screen.top() + 80.0);
                let resp = egui::Area::new(Id::new(("chat-pop-attach", pane_id)))
                    .order(Order::Foreground)
                    .pivot(Align2::LEFT_BOTTOM)
                    .fixed_pos(pos2(x, y))
                    .show(&ctx, |ui| {
                        popover_frame(&p).show(ui, |ui| {
                            let inner_w = pop_w - 16.0;
                            ui.set_width(inner_w);
                            ui.spacing_mut().item_spacing.y = 2.0;

                            let row_btn = |ui: &mut Ui, icon: &str, title: &str, hint: &str, tag: &str| -> bool {
                                let (rr, r) = ui.allocate_exact_size(vec2(inner_w, 32.0), Sense::click());
                                #[cfg(debug_assertions)]
                                crate::devtest::record(tag, rr);
                                #[cfg(not(debug_assertions))]
                                let _ = tag;
                                if r.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    ui.painter().rect_filled(rr, CornerRadius::same(7), p.hover);
                                }
                                ui.painter().text(
                                    pos2(rr.left() + 14.0, rr.center().y),
                                    Align2::CENTER_CENTER,
                                    icon,
                                    style::icon_font(13.0),
                                    if r.hovered() { p.text } else { p.text_muted },
                                );
                                ui.painter().text(
                                    pos2(rr.left() + 30.0, rr.center().y),
                                    Align2::LEFT_CENTER,
                                    title,
                                    style::medium(12.0),
                                    if r.hovered() { p.text } else { p.text_muted },
                                );
                                if !hint.is_empty() {
                                    ui.painter().text(
                                        pos2(rr.right() - 8.0, rr.center().y),
                                        Align2::RIGHT_CENTER,
                                        hint,
                                        style::mono(10.5),
                                        p.text_faint,
                                    );
                                }
                                r.clicked()
                            };

                            if row_btn(ui, icons::FILE_TEXT, "Mention file", "@", "chat-attach-mention") {
                                let mut new_len = 0usize;
                                if let Some(c) = self.chats.get_mut(&pane_id) {
                                    if !c.composer_text.is_empty() && !c.composer_text.ends_with(char::is_whitespace) {
                                        c.composer_text.push(' ');
                                    }
                                    c.composer_text.push('@');
                                    c.ac_dismissed_token = None;
                                    c.active_popover = ChatPopover::None;
                                    c.cursor_to_end = true;
                                    new_len = c.composer_text.chars().count();
                                }
                                ctx.memory_mut(|m| m.request_focus(composer_id));
                                set_composer_cursor_end(&ctx, composer_id, new_len);
                            }
                            if row_btn(ui, icons::COMMAND, "Commands & skills", "/", "chat-attach-slash") {
                                let mut new_len = 0usize;
                                if let Some(c) = self.chats.get_mut(&pane_id) {
                                    if !c.composer_text.is_empty() && !c.composer_text.ends_with(char::is_whitespace) {
                                        c.composer_text.push(' ');
                                    }
                                    c.composer_text.push('/');
                                    c.ac_dismissed_token = None;
                                    c.active_popover = ChatPopover::None;
                                    c.cursor_to_end = true;
                                    new_len = c.composer_text.chars().count();
                                }
                                ctx.memory_mut(|m| m.request_focus(composer_id));
                                set_composer_cursor_end(&ctx, composer_id, new_len);
                            }
                            if row_btn(ui, icons::IMAGE, "Attach image or file…", "⌘V", "chat-attach-file") {
                                if let Some(c) = self.chats.get_mut(&pane_id) {
                                    c.active_popover = ChatPopover::None;
                                }
                                self.actions.push(Action::ChatPickAttachment(pane_id));
                            }
                            let (sep, _) = ui.allocate_exact_size(vec2(inner_w, 5.0), Sense::hover());
                            ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, p.border));
                            if row_btn(ui, icons::ARROWS_CLOCKWISE, "New conversation", "/new", "chat-attach-new") {
                                if let Some(c) = self.chats.get_mut(&pane_id) {
                                    c.active_popover = ChatPopover::None;
                                }
                                self.actions.push(Action::ChatNewSession(pane_id));
                            }
                        });
                    });
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-pop-attach", resp.response.rect);
                if clicked_outside(&ctx, resp.response.rect, triggers.attach) {
                    close_pop = true;
                }
            }

            // Clean Model-only Popover for this pane's agent (NO agent-switcher rail!)
            ChatPopover::AgentModel => {
                let pop_w = 304.0;
                let (agent, proto, models, current_model, show_search, sdk_syncing) = {
                    let Some(c) = self.chats.get(&pane_id) else { return };
                    (
                        c.agent,
                        c.capabilities.protocol_label,
                        c.models.clone(),
                        c.model.clone(),
                        c.models.len() > 8,
                        c.sdk_syncing,
                    )
                };
                let agy_busy = agent == AgentKind::Antigravity && self.agy_vault_busy;
                let header_status = if agy_busy || sdk_syncing { "Syncing…" } else { proto };
                let header_col = if agy_busy || sdk_syncing { p.accent } else { p.text_faint };
                let profiles = self.effective_profiles();
                let active_prof = self
                    .panes
                    .get(&pane_id)
                    .and_then(|pn| self.resolved_pane_profile_id(pn, agent, &profiles));
                let agent_profiles: Vec<_> = profiles
                    .into_iter()
                    .filter(|pr| pr.agent == agent && pr.enabled && crate::profiles::supports_multiple_accounts(agent))
                    .collect();

                let x = triggers
                    .agent_model
                    .left()
                    .clamp(screen.left() + 8.0, (screen.right() - pop_w - 8.0).max(8.0));
                let y = (triggers.agent_model.top() - 8.0).max(screen.top() + 80.0);

                let resp = egui::Area::new(Id::new(("chat-pop-model", pane_id)))
                    .order(Order::Foreground)
                    .pivot(Align2::LEFT_BOTTOM)
                    .fixed_pos(pos2(x, y))
                    .show(&ctx, |ui| {
                        popover_frame(&p).show(ui, |ui| {
                            ui.set_width(pop_w - 16.0);

                            // Focused header: current agent logo + name + protocol
                            ui.horizontal(|ui| {
                                ui.add_space(4.0);
                                let lr = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover()).0;
                                if !agent_logo::paint(ui.painter(), lr, agent, p.text, false) {
                                    ui.painter().text(lr.center(), Align2::CENTER_CENTER, agent.mark(), style::mono(9.5), p.text);
                                }
                                ui.label(RichText::new(agent.label()).font(style::medium(12.0)).color(p.text));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(header_status).font(style::mono(10.0)).color(header_col));
                                });
                            });
                            ui.add_space(6.0);

                            // Compact model search when provider exposes many models (Claude / OpenCode)
                            if show_search && let Some(c) = self.chats.get_mut(&pane_id) {
                                egui::Frame::NONE
                                    .fill(p.inset)
                                    .corner_radius(CornerRadius::same(7))
                                    .stroke(Stroke::new(1.0, p.border))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .show(ui, |ui| {
                                        ui.visuals_mut().extreme_bg_color = Color32::TRANSPARENT;
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(icons::MAGNIFYING_GLASS).font(style::icon_font(11.5)).color(p.text_faint));
                                            ui.add(
                                                TextEdit::singleline(&mut c.model_filter)
                                                    .frame(egui::Frame::NONE)
                                                    .desired_width(ui.available_width())
                                                    .font(FontId::proportional(11.5))
                                                    .hint_text(RichText::new("Filter models…").color(p.text_faint)),
                                            );
                                        });
                                    });
                                ui.add_space(5.0);
                            }

                            let filter = self
                                .chats
                                .get(&pane_id)
                                .map(|c| c.model_filter.to_ascii_lowercase())
                                .unwrap_or_default();

                            let filtered: Vec<_> = models
                                .iter()
                                .filter(|m| {
                                    filter.is_empty()
                                        || m.label.to_ascii_lowercase().contains(&filter)
                                        || m.id.to_ascii_lowercase().contains(&filter)
                                })
                                .collect();

                            let mut render_model_rows = |ui: &mut Ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for m in &filtered {
                                    let selected = current_model.as_deref() == Some(m.id.as_str());
                                    let (rr, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                                    if r.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    if selected {
                                        ui.painter().rect_filled(rr, CornerRadius::same(7), p.subtle);
                                    } else if r.hovered() {
                                        ui.painter().rect_filled(rr, CornerRadius::same(7), p.hover);
                                    }
                                    let mut rx = rr.right() - 8.0;
                                    if selected {
                                        ui.painter().text(
                                            pos2(rx - 5.0, rr.center().y),
                                            Align2::CENTER_CENTER,
                                            icons::CHECK,
                                            style::icon_font(12.0),
                                            p.text,
                                        );
                                        rx -= 18.0;
                                    }
                                    if let Some(tag) = &m.tag {
                                        let tg = ui.painter().layout_no_wrap(truncate_line(tag, 18), FontId::proportional(10.5), p.text_faint);
                                        let tw = tg.size().x;
                                        ui.painter().galley(pos2(rx - tw, rr.center().y - tg.size().y * 0.5), tg, p.text_faint);
                                        rx -= tw + 8.0;
                                    }
                                    let lbl_room = (rx - (rr.left() + 8.0) - 4.0).max(40.0);
                                    let lbl_col = if selected { p.text } else { p.text_muted };
                                    let mut lj = egui::text::LayoutJob::simple_singleline(
                                        m.label.clone(),
                                        if selected { style::medium(12.0) } else { FontId::proportional(12.0) },
                                        lbl_col,
                                    );
                                    lj.wrap = egui::text::TextWrapping::truncate_at_width(lbl_room);
                                    let lg = ui.painter().layout_job(lj);
                                    ui.painter().galley(pos2(rr.left() + 8.0, rr.center().y - lg.size().y * 0.5), lg, lbl_col);
                                    if r.clicked() {
                                        self.actions.push(Action::ChatSelectModel {
                                            pane: pane_id,
                                            model: m.id.clone(),
                                        });
                                    }
                                }
                            };

                            ui.add_enabled_ui(!agy_busy, |ui| {
                                if filtered.len() > 10 {
                                    ScrollArea::vertical()
                                        .id_salt(("chat-models-scroll", pane_id))
                                        .min_scrolled_height(284.0)
                                        .max_height(284.0)
                                        .show(ui, |ui| render_model_rows(ui));
                                } else {
                                    render_model_rows(ui);
                                }
                            });

                            // Account Profile switcher tucked quietly in popover footer
                            if agent_profiles.len() > 1 {
                                ui.add_space(5.0);
                                let (line_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                                ui.painter().hline(line_r.x_range(), line_r.center().y, Stroke::new(1.0, p.border));
                                ui.add_space(5.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new("Account").font(FontId::proportional(11.0)).color(p.text_faint));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.add_enabled_ui(!agy_busy, |ui| {
                                            for (idx, prof) in agent_profiles.iter().enumerate().rev() {
                                                let is_cur = active_prof.as_deref() == Some(prof.id.as_str())
                                                    || (active_prof.is_none() && idx == 0);
                                                if quiet_pill_btn(
                                                    ui,
                                                    &prof.id,
                                                    if is_cur { p.text } else { p.text_muted },
                                                    if is_cur { p.subtle } else { Color32::TRANSPARENT },
                                                )
                                                .clicked()
                                                && !is_cur
                                                {
                                                    if agent == AgentKind::Antigravity {
                                                        if self.is_agy_profile_saved(&prof.id) {
                                                            self.actions.push(Action::AgySwitchAccount(prof.id.clone()));
                                                        } else {
                                                            self.actions.push(Action::LoginProfile(prof.id.clone()));
                                                            close_pop = true;
                                                        }
                                                    } else {
                                                        self.actions.push(Action::SetPaneProfile(pane_id, prof.id.clone()));
                                                        close_pop = true;
                                                    }
                                                }
                                            }
                                        });
                                    });
                                });
                            }
                        });
                    });
                if clicked_outside(&ctx, resp.response.rect, triggers.agent_model) {
                    close_pop = true;
                }
            }

            ChatPopover::Effort => {
                let (efforts, current_effort) = match self.chats.get(&pane_id) {
                    Some(c) => (c.efforts.clone(), c.effort.clone()),
                    None => return,
                };
                if efforts.is_empty() {
                    close_pop = true;
                } else {
                    let pop_w = 296.0;
                    let x = triggers
                        .effort
                        .left()
                        .clamp(screen.left() + 8.0, (screen.right() - pop_w - 8.0).max(8.0));
                    let y = (triggers.effort.top() - 8.0).max(screen.top() + 80.0);
                    let resp = egui::Area::new(Id::new(("chat-pop-effort", pane_id)))
                        .order(Order::Foreground)
                        .pivot(Align2::LEFT_BOTTOM)
                        .fixed_pos(pos2(x, y))
                        .show(&ctx, |ui| {
                            popover_frame(&p).show(ui, |ui| {
                                let inner_w = pop_w - 16.0;
                                ui.set_width(inner_w);
                                ui.horizontal(|ui| {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(t("Reasoning effort"))
                                            .font(style::semibold(12.0))
                                            .color(p.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("Shift+Click")
                                                .font(FontId::proportional(10.5))
                                                .color(p.text_ghost),
                                        );
                                    });
                                });
                                ui.add_space(6.0);

                                let cur_idx = current_effort
                                    .as_deref()
                                    .and_then(|cur| efforts.iter().position(|e| e.eq_ignore_ascii_case(cur)))
                                    .unwrap_or(0);

                                ui.spacing_mut().item_spacing.y = 3.0;
                                for (ix, ef) in efforts.iter().enumerate() {
                                    let selected = ix == cur_idx;
                                    let lvl = effort_meter_level(&efforts, ef);
                                    let (rr, r) = ui.allocate_exact_size(vec2(inner_w, 46.0), Sense::click());
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("chat-ef-opt-{ix}"), rr);
                                    if r.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    let row_rad = CornerRadius::same(9);
                                    if selected {
                                        ui.painter().rect_filled(rr, row_rad, p.subtle);
                                        ui.painter().rect_stroke(
                                            rr,
                                            row_rad,
                                            Stroke::new(1.0, p.border_strong),
                                            StrokeKind::Inside,
                                        );
                                    } else if r.hovered() {
                                        ui.painter().rect_filled(rr, row_rad, p.hover);
                                    }

                                    // Left: crisp 4- or 5-bar visual intensity meter (unique height per level!)
                                    let total_bars = if efforts.len() >= 5 { 5 } else { 4 };
                                    let active_bar_col = if selected {
                                        p.accent_text
                                    } else if r.hovered() {
                                        p.text
                                    } else {
                                        p.text_muted
                                    };
                                    paint_effort_bars(
                                        ui.painter(),
                                        pos2(rr.left() + 10.0, rr.center().y + 6.0),
                                        lvl,
                                        total_bars,
                                        if total_bars == 5 { vec2(2.0, 1.7) } else { vec2(2.3, 2.0) },
                                        active_bar_col,
                                        p.text_ghost,
                                    );

                                    // Middle: full unabbreviated title + concise description
                                    let tx = rr.left() + 36.0;
                                    ui.painter().text(
                                        pos2(tx, rr.top() + 15.0),
                                        Align2::LEFT_CENTER,
                                        effort_full_label(ef),
                                        if selected { style::semibold(12.5) } else { style::medium(12.5) },
                                        if selected || r.hovered() { p.text } else { p.text_muted },
                                    );
                                    ui.painter().text(
                                        pos2(tx, rr.top() + 32.0),
                                        Align2::LEFT_CENTER,
                                        effort_description(ef),
                                        FontId::proportional(11.0),
                                        p.text_faint,
                                    );

                                    // Right: crisp checkmark on active effort
                                    if selected {
                                        ui.painter().text(
                                            pos2(rr.right() - 13.0, rr.center().y),
                                            Align2::CENTER_CENTER,
                                            icons::CHECK,
                                            style::icon_font(12.5),
                                            p.accent_text,
                                        );
                                    }

                                    if r.clicked() {
                                        self.actions.push(Action::ChatSelectEffort {
                                            pane: pane_id,
                                            effort: ef.clone(),
                                        });
                                    }
                                }
                            });
                        });
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-pop-effort", resp.response.rect);
                    if clicked_outside(&ctx, resp.response.rect, triggers.effort) {
                        close_pop = true;
                    }
                }
            }

            ChatPopover::Mode => {
                let (modes, current_mode) = match self.chats.get(&pane_id) {
                    Some(c) => (c.modes.clone(), c.mode.clone()),
                    None => return,
                };
                let pop_w = 336.0;
                let x = triggers
                    .mode
                    .left()
                    .clamp(screen.left() + 8.0, (screen.right() - pop_w - 8.0).max(8.0));
                let y = (triggers.mode.top() - 8.0).max(screen.top() + 80.0);
                let resp = egui::Area::new(Id::new(("chat-pop-mode", pane_id)))
                    .order(Order::Foreground)
                    .pivot(Align2::LEFT_BOTTOM)
                    .fixed_pos(pos2(x, y))
                    .show(&ctx, |ui| {
                        popover_frame(&p).show(ui, |ui| {
                            let inner_w = pop_w - 16.0;
                            ui.set_width(inner_w);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            let desc_max_w = (inner_w - 34.0).max(120.0);
                            for md in &modes {
                                let selected = current_mode.as_deref() == Some(md.id.as_str());
                                let desc_galley = (!md.description.is_empty()).then(|| {
                                    ui.painter().layout(
                                        md.description.clone(),
                                        FontId::proportional(10.5),
                                        p.text_faint,
                                        desc_max_w,
                                    )
                                });
                                let h = match &desc_galley {
                                    Some(g) => (22.0 + g.size().y.ceil() + 8.0).max(40.0),
                                    None => 28.0,
                                };
                                let (rr, r) = ui.allocate_exact_size(vec2(inner_w, h), Sense::click());
                                if r.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                }
                                if selected {
                                    ui.painter().rect_filled(rr, CornerRadius::same(7), p.subtle);
                                } else if r.hovered() {
                                    ui.painter().rect_filled(rr, CornerRadius::same(7), p.hover);
                                }
                                if let Some(dg) = desc_galley {
                                    ui.painter().text(
                                        pos2(rr.left() + 8.0, rr.top() + 13.0),
                                        Align2::LEFT_CENTER,
                                        &md.label,
                                        style::medium(12.0),
                                        if selected { p.text } else { p.text_muted },
                                    );
                                    ui.painter().galley(pos2(rr.left() + 8.0, rr.top() + 23.0), dg, p.text_faint);
                                } else {
                                    ui.painter().text(
                                        pos2(rr.left() + 8.0, rr.center().y),
                                        Align2::LEFT_CENTER,
                                        &md.label,
                                        style::medium(12.0),
                                        if selected { p.text } else { p.text_muted },
                                    );
                                }
                                if selected {
                                    ui.painter().text(
                                        pos2(rr.right() - 12.0, rr.top() + 14.0),
                                        Align2::CENTER_CENTER,
                                        icons::CHECK,
                                        style::icon_font(12.0),
                                        p.text,
                                    );
                                }
                                if r.clicked() {
                                    self.actions.push(Action::ChatSelectMode {
                                        pane: pane_id,
                                        mode: md.id.clone(),
                                    });
                                }
                            }
                        });
                    });
                if clicked_outside(&ctx, resp.response.rect, triggers.mode) {
                    close_pop = true;
                }
            }
            ChatPopover::Sessions => {
                let (agent, current_sid, sessions, loading, anchor) = match self.chats.get(&pane_id) {
                    Some(c) => (
                        c.agent,
                        c.session_id.clone(),
                        c.recent_sessions.clone(),
                        c.sessions_loading,
                        c.session_anchor_rect,
                    ),
                    None => return,
                };
                let pop_w = 340.0;
                let anchor_r = anchor.unwrap_or_else(|| {
                    Rect::from_min_size(pos2(composer_rect.right() - 120.0, screen.top() + 56.0), vec2(120.0, 22.0))
                });
                let right_x = anchor_r
                    .right()
                    .clamp(screen.left() + pop_w + 8.0, (screen.right() - 8.0).max(screen.left() + pop_w + 8.0));
                let top_y = (anchor_r.bottom() + 6.0).clamp(screen.top() + 40.0, (screen.bottom() - 200.0).max(40.0));
                let resp = egui::Area::new(Id::new(("chat-pop-sessions", pane_id)))
                    .order(Order::Foreground)
                    .pivot(Align2::RIGHT_TOP)
                    .fixed_pos(pos2(right_x, top_y))
                    .show(&ctx, |ui| {
                        popover_frame(&p).show(ui, |ui| {
                            let inner_w = pop_w - 16.0;
                            ui.set_width(inner_w);
                            ui.horizontal(|ui| {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(t("Sessions"))
                                        .font(style::semibold(12.0))
                                        .color(p.text),
                                );
                                ui.label(
                                    RichText::new(agent.label())
                                        .font(style::mono(10.0))
                                        .color(p.text_faint),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(ref sid) = current_sid
                                        && quiet_pill_btn(ui, "Copy ID", p.text_muted, p.hover).clicked()
                                    {
                                        ui.ctx().copy_text(sid.clone());
                                        self.toast(format!("Copied session {sid}"));
                                        close_pop = true;
                                    }
                                });
                            });
                            ui.add_space(6.0);

                            // `+ New conversation` row
                            let (nr, nresp) = ui.allocate_exact_size(vec2(inner_w, 30.0), Sense::click());
                            #[cfg(debug_assertions)]
                            crate::devtest::record("chat-sess-new", nr);
                            if nresp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                ui.painter().rect_filled(nr, CornerRadius::same(7), p.hover);
                            }
                            ui.painter().text(
                                pos2(nr.left() + 14.0, nr.center().y),
                                Align2::CENTER_CENTER,
                                icons::PLUS,
                                style::icon_font(12.0),
                                p.accent_text,
                            );
                            ui.painter().text(
                                pos2(nr.left() + 28.0, nr.center().y),
                                Align2::LEFT_CENTER,
                                t("New conversation"),
                                style::medium(12.0),
                                p.text,
                            );
                            ui.painter().text(
                                pos2(nr.right() - 8.0, nr.center().y),
                                Align2::RIGHT_CENTER,
                                "/new",
                                style::mono(10.0),
                                p.text_ghost,
                            );
                            if nresp.clicked() {
                                self.actions.push(Action::ChatNewSession(pane_id));
                                close_pop = true;
                            }

                            ui.add_space(4.0);
                            let (lr, _) = ui.allocate_exact_size(vec2(inner_w, 1.0), Sense::hover());
                            ui.painter().hline(lr.x_range(), lr.center().y, Stroke::new(1.0, p.border));
                            ui.add_space(5.0);

                            if loading && sessions.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("Loading recent sessions…")
                                            .font(FontId::proportional(11.5))
                                            .color(p.text_faint),
                                    );
                                });
                            } else if sessions.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("No past sessions found for this folder")
                                            .font(FontId::proportional(11.5))
                                            .color(p.text_faint),
                                    );
                                });
                            } else {
                                let desired_h = ((sessions.len() as f32) * 38.0).clamp(40.0, 266.0);
                                ScrollArea::vertical()
                                    .id_salt(("chat-sessions-scroll", pane_id))
                                    .min_scrolled_height(desired_h)
                                    .max_height(desired_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        for (ix, sess) in sessions.iter().enumerate() {
                                            let active = current_sid.as_deref() == Some(sess.id.as_str());
                                            let (rr, r) = ui.allocate_exact_size(vec2(inner_w, 36.0), Sense::click());
                                            #[cfg(debug_assertions)]
                                            if ix < 5 {
                                                crate::devtest::record(format!("chat-sess-item-{ix}"), rr);
                                            }
                                            #[cfg(not(debug_assertions))]
                                            let _ = ix;
                                            if r.hovered() {
                                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                            }
                                            let rad = CornerRadius::same(7);
                                            if active {
                                                ui.painter().rect_filled(rr, rad, p.subtle);
                                            } else if r.hovered() {
                                                ui.painter().rect_filled(rr, rad, p.hover);
                                            }
                                            ui.painter().text(
                                                pos2(rr.left() + 8.0, rr.top() + 12.0),
                                                Align2::LEFT_CENTER,
                                                truncate_line(&sess.title, 36),
                                                if active { style::semibold(12.0) } else { style::medium(12.0) },
                                                if active || r.hovered() { p.text } else { p.text_muted },
                                            );
                                            let age = format_relative_age(sess.updated);
                                            let short_id: String = sess.id.chars().take(12).collect();
                                            let sub = if age.is_empty() {
                                                short_id
                                            } else {
                                                format!("{short_id} · {age}")
                                            };
                                            ui.painter().text(
                                                pos2(rr.left() + 8.0, rr.top() + 26.0),
                                                Align2::LEFT_CENTER,
                                                sub,
                                                style::mono(10.0),
                                                p.text_faint,
                                            );
                                            if active {
                                                ui.painter().text(
                                                    pos2(rr.right() - 12.0, rr.center().y),
                                                    Align2::CENTER_CENTER,
                                                    icons::CHECK,
                                                    style::icon_font(12.0),
                                                    p.accent_text,
                                                );
                                            }
                                            if r.clicked() {
                                                self.actions.push(Action::ChatSwitchSession {
                                                    pane: pane_id,
                                                    session_id: sess.id.clone(),
                                                });
                                                close_pop = true;
                                            }
                                        }
                                    });
                            }
                        });
                    });
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-pop-sessions", resp.response.rect);
                if clicked_outside(&ctx, resp.response.rect, anchor_r) {
                    close_pop = true;
                }
            }
            ChatPopover::None => {}
        }

        if (close_pop || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)))
            && let Some(c) = self.chats.get_mut(&pane_id)
        {
            c.active_popover = ChatPopover::None;
        }
    }

    /// Renders the frosted monochrome Mid-Turn Switch Confirmation Sheet whenever a user clicks
    /// `Chat | Terminal` while the agent is still running or waiting for input.
    pub(crate) fn chat_switch_modal_ui(&mut self, ctx: &egui::Context) {
        let Some(pane_id) = self.chat_switch_modal_pane() else {
            return;
        };
        let (agent, target, turn_state, session_id) = if let Some(chat) = self.chats.get(&pane_id)
            && let Some(t_mode) = chat.handoff.confirm_target
        {
            (chat.agent, t_mode, chat.turn_state, chat.session_id.clone())
        } else if let Some((_, ts)) = self.term_switch_confirm.filter(|(id, _)| *id == pane_id) {
            let ag = self.resolve_pane_agent(pane_id);
            let sid = self.panes.get(&pane_id).and_then(|p| p.agent_session.clone());
            (ag, PaneMode::Chat, ts, sid)
        } else {
            return;
        };

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.actions.push(Action::CloseSwitchModal);
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Enter)) {
            self.actions.push(Action::ConfirmWaitAndSwitch(pane_id));
            return;
        }

        let screen = ctx.content_rect();
        let p = style::palette(ctx.global_style().visuals.dark_mode);
        let dark = p.is_dark();

        egui::Area::new(Id::new("chat-switch-modal-scrim"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let r = ui.allocate_rect(screen, Sense::click());
                ui.painter().rect_filled(
                    screen,
                    0.0,
                    Color32::from_black_alpha(if dark { 155 } else { 72 }),
                );
                if r.clicked() {
                    self.actions.push(Action::CloseSwitchModal);
                }
            });

        let target_label = if target == PaneMode::Terminal { "Terminal" } else { "Chat" };
        let kicker = match turn_state {
            TurnState::WaitingApproval | TurnState::WaitingQuestion => {
                format!("{} is waiting for your input", agent.label())
            }
            _ => format!("{} is still running", agent.label()),
        };
        let resume_preview = terminal_handoff_command(agent, None, session_id.as_deref());

        let modal_w = 406.0f32.min(screen.width() - 32.0);
        egui::Window::new("chat-switch-modal")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .order(Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(modal_w, 0.0))
            .frame(
                egui::Frame::NONE
                    .fill(p.overlay)
                    .corner_radius(CornerRadius::same(16))
                    .stroke(Stroke::new(1.0, p.border_strong))
                    .shadow(egui::Shadow {
                        offset: [0, 14],
                        blur: 36,
                        spread: 0,
                        color: Color32::from_black_alpha(if dark { 130 } else { 36 }),
                    }),
            )
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin { left: 20, right: 20, top: 18, bottom: 14 })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let dot = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover()).0;
                            ui.painter().circle_filled(dot.center(), 2.8, p.warn);
                            ui.label(RichText::new(kicker).font(FontId::proportional(11.5)).color(p.text_muted));
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("Switch to {target_label}?"))
                                .font(style::semibold(15.0))
                                .color(p.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Switching mid-turn may cut off an active tool call before the session flushes to disk.")
                                .font(FontId::proportional(12.5))
                                .color(p.text_muted),
                        );
                    });

                egui::Frame::NONE
                    .fill(p.inset)
                    .inner_margin(Margin::symmetric(20, 8))
                    .show(ui, |ui| {
                        let r = ui.max_rect();
                        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.border));
                        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.border));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(truncate_line(&resume_preview, 35))
                                    .font(style::mono(11.0))
                                    .color(p.text_faint),
                            )
                            .on_hover_text(&resume_preview);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("same session").font(style::mono(10.5)).color(p.text_ghost));
                            });
                        });
                    });

                egui::Frame::NONE
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if modal_option_row(
                            ui,
                            "Wait and switch when done",
                            &format!("Finish this turn cleanly, then open {target_label}"),
                            Some("↵"),
                            true,
                            false,
                            &p,
                        )
                        .clicked()
                        {
                            self.actions.push(Action::ConfirmWaitAndSwitch(pane_id));
                        }
                        if modal_option_row(
                            ui,
                            "Interrupt and switch now",
                            &format!("Cancel active turn, flush session, and resume in {target_label}"),
                            None,
                            false,
                            true,
                            &p,
                        )
                        .clicked()
                        {
                            self.actions.push(Action::ConfirmInterruptAndSwitch(pane_id));
                        }
                    });

                let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, p.border));
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if quiet_text_btn(ui, "Keep running", p.text_muted, p.hover).clicked() {
                                self.actions.push(Action::CloseSwitchModal);
                            }
                        });
                    });
            });
    }
}

struct ComposerTriggerRects {
    attach: Rect,
    agent_model: Rect,
    effort: Rect,
    mode: Rect,
}

impl Default for ComposerTriggerRects {
    fn default() -> Self {
        Self {
            attach: Rect::NOTHING,
            agent_model: Rect::NOTHING,
            effort: Rect::NOTHING,
            mode: Rect::NOTHING,
        }
    }
}

struct ActiveAutocomplete {
    trigger: ComposerTrigger,
    kind: AutocompleteKind,
}

enum AutocompleteKind {
    Files {
        candidates: Vec<FileCandidate>,
        indexing: bool,
    },
    Commands {
        agent: AgentKind,
        candidates: Vec<CommandCandidate>,
    },
}

impl ActiveAutocomplete {
    fn len(&self) -> usize {
        match &self.kind {
            AutocompleteKind::Files { candidates, .. } => candidates.len(),
            AutocompleteKind::Commands { candidates, .. } => candidates.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuotaCardAction {
    SwitchModel,
    CheckQuota,
    SwitchAccount,
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SystemNoteAction {
    SignIn,
    SwitchAccount,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ErrorNoteActions {
    sign_in: bool,
    switch_account: bool,
    retry: bool,
}

/// Classifies non-quota `SystemNote` errors into non-redundant recovery actions.
fn classify_error_note_actions(
    text: &str,
    has_profile_support: bool,
    has_multi_profiles: bool,
    can_retry_base: bool,
) -> ErrorNoteActions {
    let lower = text.to_ascii_lowercase();
    let is_auth_err = [
        "authentication required",
        "not signed in",
        "please sign in",
        "not logged in",
        "login required",
        "re-authenticate",
        "reauthenticate",
        "unauthorized",
        "401",
        "invalid api key",
        "missing api key",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if is_auth_err {
        return ErrorNoteActions {
            sign_in: has_profile_support,
            switch_account: has_multi_profiles,
            retry: can_retry_base,
        };
    }
    let is_rate_err = [
        "rate limit",
        "rate-limit",
        "usage limit",
        "quota",
        "too many requests",
        "429",
        "overloaded",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if is_rate_err {
        return ErrorNoteActions {
            sign_in: false,
            switch_account: has_multi_profiles,
            retry: can_retry_base,
        };
    }
    ErrorNoteActions {
        sign_in: false,
        switch_account: false,
        retry: can_retry_base,
    }
}

#[derive(Default)]
struct FeedActions {
    refresh_usage: Option<u64>,
    clicked_link: Option<String>,
    clicked_retry: bool,
    open_att: Option<(std::path::PathBuf, bool)>,
    quota_action: Option<QuotaCardAction>,
    system_note_action: Option<SystemNoteAction>,
    reuse_prompt: Option<(String, Vec<ChatAttachment>)>,
}

/// Loads `text` and `attachments` into `chat`'s composer while preserving any distinct non-empty
/// existing draft at the back of `queued_prompts`.
fn load_prompt_into_composer(
    chat: &mut ChatSession,
    text: String,
    attachments: Vec<ChatAttachment>,
) {
    let prev_text = chat.composer_text.trim().to_string();
    let prev_atts = std::mem::take(&mut chat.attachments);
    let same_draft = prev_text == text.trim()
        && prev_atts.len() == attachments.len()
        && prev_atts.iter().zip(&attachments).all(|(a, b)| a.path == b.path);
    if (!prev_text.is_empty() || !prev_atts.is_empty()) && !same_draft {
        chat.queued_prompts.push_back(crate::chat::QueuedPrompt {
            text: prev_text,
            attachments: prev_atts,
        });
    }
    chat.composer_text = text;
    chat.attachments = attachments;
    chat.focus_composer = true;
    chat.cursor_to_end = true;
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QuotaNotice {
    title: &'static str,
    body: String,
    reset_badge: Option<String>,
}

pub(crate) fn is_image_attachment_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tiff" | "tif" | "avif"
            )
        })
}

pub(crate) fn is_quota_limit_text(text: &str) -> bool {
    parse_quota_notice(text).is_some()
}

fn format_compact_duration_words(raw: &str) -> String {
    // Turn compact provider countdowns like `5m12s` or `2h15m` into crisp `5m 12s` / `2h 15m`.
    let mut out = String::with_capacity(raw.len() + 4);
    let chars: Vec<char> = raw.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        out.push(ch);
        if matches!(ch, 'd' | 'h' | 'm')
            && idx > 0
            && chars[idx - 1].is_ascii_digit()
            && chars.get(idx + 1).is_some_and(|n| n.is_ascii_digit())
        {
            out.push(' ');
        }
    }
    out
}

fn strip_leading_notice_symbols(s: &str) -> &str {
    let mut cur = s.trim();
    loop {
        let next = cur
            .trim_start_matches(['⚠', '\u{fe0f}', '⛔', '❌', '!', '•', '·', '—', '-', ':'])
            .trim_start();
        if next.len() == cur.len() {
            return cur;
        }
        cur = next;
    }
}

fn parse_single_quota_notice(raw: &str) -> Option<QuotaNotice> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 420 || trimmed.lines().count() > 5 {
        return None;
    }
    if trimmed.contains("```") || trimmed.starts_with('#') {
        return None;
    }
    let clean = strip_leading_notice_symbols(trimmed);
    if clean.is_empty() {
        return None;
    }
    let low = clean.to_ascii_lowercase();
    let has_quota_phrase = [
        "quota reached",
        "quota exceeded",
        "quota exhausted",
        "out of quota",
        "insufficient_quota",
        "insufficient quota",
        "usage limit",
        "rate limit reached",
        "rate limit exceeded",
        "rate_limit_error",
        "rate_limit",
        "hit your limit",
        "token limit reached",
        "spending limit",
        "credit balance is too low",
        "out of extra usage",
        "too many requests",
    ]
    .iter()
    .any(|pat| low.contains(pat));
    if !has_quota_phrase {
        return None;
    }
    let looks_like_notice = trimmed.starts_with('⚠')
        || trimmed.starts_with('⛔')
        || trimmed.starts_with('❌')
        || [
            "individual quota",
            "quota ",
            "rate limit",
            "usage limit",
            "you've hit",
            "you have reached",
            "you’re out of",
            "you're out of",
            "credit balance",
            "http 429",
            "429 ",
            "api error",
            "error:",
            "failed:",
        ]
        .iter()
        .any(|p| low.starts_with(p))
        || [
            "resets in ",
            "resets at ",
            "try again in ",
            "retry in ",
            "upgrade your subscription",
            "increase your limits",
            "rate_limit_error",
            "insufficient_quota",
            "too many requests",
        ]
        .iter()
        .any(|p| low.contains(p));
    if !looks_like_notice {
        return None;
    }

    let title = if low.contains("rate limit") || low.contains("rate_limit") || low.contains("too many requests") {
        "Rate limit reached"
    } else if low.contains("usage limit") || low.contains("extra usage") || low.contains("spending limit") {
        "Usage limit reached"
    } else {
        "Quota limit reached"
    };

    // Extract optional reset/retry countdown phrase into a dedicated pill badge and remove duplication from body.
    let mut reset_badge: Option<String> = None;
    let mut body = clean.to_string();
    for (needle, display_prefix) in [
        ("resets in ", "Resets in "),
        ("resets at ", "Resets at "),
        ("try again in ", "Try again in "),
        ("retry in ", "Retry in "),
    ] {
        if let Some(pos) = low.find(needle) {
            let after = &clean[pos + needle.len()..];
            let end_rel = after
                .find(['.', '!', '\n', ')', ';'])
                .unwrap_or(after.len());
            let span = after[..end_rel].trim();
            if !span.is_empty() && span.len() <= 36 {
                reset_badge = Some(format!("{display_prefix}{}", format_compact_duration_words(span)));
                let mut remove_end = pos + needle.len() + end_rel;
                while remove_end < clean.len()
                    && clean.as_bytes()[remove_end].is_ascii_punctuation()
                {
                    remove_end += 1;
                }
                let before = clean[..pos].trim_end();
                let tail = clean[remove_end..].trim_start();
                body = match (before.is_empty(), tail.is_empty()) {
                    (false, true) => before.to_string(),
                    (true, false) => tail.to_string(),
                    (false, false) => format!("{before} {tail}"),
                    (true, true) => String::new(),
                };
            }
            break;
        }
    }
    if body.is_empty() {
        body = clean.to_string();
    }

    Some(QuotaNotice { title, body, reset_badge })
}

fn parse_quota_notice(raw: &str) -> Option<QuotaNotice> {
    // Fast byte-length rejection BEFORE splitting long assistant replies into lines.
    if raw.len() > 2_600 {
        return None;
    }
    // Handle multi-line concatenated duplicate quota notices (e.g. back-to-back retries emitted in one block)
    // FIRST so we keep only the latest (most up-to-date countdown) notice without duplicating the body.
    let lines: Vec<&str> = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() >= 2 && lines.len() <= 6 {
        let mut last: Option<QuotaNotice> = None;
        let mut all_quota = true;
        for line in &lines {
            if let Some(parsed) = parse_single_quota_notice(line) {
                last = Some(parsed);
            } else {
                all_quota = false;
                break;
            }
        }
        if all_quota && last.is_some() {
            return last;
        }
    }
    parse_single_quota_notice(raw)
}

#[allow(clippy::too_many_arguments)]
fn render_quota_limit_card(
    ui: &mut Ui,
    item_id: u64,
    notice: &QuotaNotice,
    model_label: &str,
    queued_count: usize,
    show_actions: bool,
    can_switch_model: bool,
    can_retry: bool,
    is_search_hit: bool,
    p: &style::Palette,
    dark: bool,
) -> (egui::Response, Option<QuotaCardAction>) {
    let mut action: Option<QuotaCardAction> = None;
    let card_fill = if style::is_translucent() {
        if dark {
            Color32::from_rgba_unmultiplied(40, 33, 24, 224)
        } else {
            Color32::from_rgba_unmultiplied(255, 249, 238, 240)
        }
    } else if dark {
        Color32::from_rgb(33, 29, 24)
    } else {
        Color32::from_rgb(254, 249, 240)
    };
    let card_stroke = if is_search_hit {
        Stroke::new(1.5, p.accent)
    } else {
        Stroke::new(1.0, style::soft(p.warn, if dark { 0.32 } else { 0.28 }))
    };
    let pill_fill = style::soft(p.warn, if dark { 0.14 } else { 0.12 });
    let pill_stroke = Stroke::new(1.0, style::soft(p.warn, if dark { 0.28 } else { 0.24 }));

    let inner_resp = egui::Frame::NONE
        .fill(card_fill)
        .corner_radius(CornerRadius::same(12))
        .stroke(card_stroke)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;

            // Header row: icon badge + title (+ subtle model tag) on left, countdown pill on right
            let hdr_w = ui.available_width();
            let (hdr_r, _) = ui.allocate_exact_size(vec2(hdr_w, 24.0), Sense::hover());
            let hcy = hdr_r.center().y;
            let mut lx = hdr_r.left();
            let mut rx = hdr_r.right();

            // Left 22×22 warm amber icon tile
            let ico_r = Rect::from_center_size(pos2(lx + 11.0, hcy), vec2(22.0, 22.0));
            ui.painter().rect_filled(ico_r, CornerRadius::same(6), pill_fill);
            ui.painter().text(
                ico_r.center(),
                Align2::CENTER_CENTER,
                icons::HOURGLASS_MEDIUM,
                style::icon_font(12.5),
                p.warn,
            );
            lx = ico_r.right() + 9.0;

            // Right-aligned countdown badge (`⏱ Resets in 5m 12s`)
            if let Some(ref badge) = notice.reset_badge {
                let bg = ui.painter().layout_no_wrap(badge.clone(), style::mono(10.5), p.warn);
                let bw = 18.0 + bg.size().x + 10.0;
                if rx - bw > lx + 80.0 {
                    let br = Rect::from_center_size(pos2(rx - bw * 0.5, hcy), vec2(bw, 22.0));
                    ui.painter().rect_filled(br, CornerRadius::same(7), pill_fill);
                    ui.painter().rect_stroke(br, CornerRadius::same(7), pill_stroke, StrokeKind::Inside);
                    ui.painter().text(
                        pos2(br.left() + 10.0, hcy),
                        Align2::CENTER_CENTER,
                        icons::CLOCK,
                        style::icon_font(10.5),
                        p.warn,
                    );
                    ui.painter().galley(
                        pos2(br.left() + 19.0, hcy - bg.size().y * 0.5),
                        bg,
                        p.warn,
                    );
                    rx = br.left() - 10.0;
                }
            }

            // Title + optional subtle model tag
            let title_room = (rx - lx).max(60.0);
            let mut tj = egui::text::LayoutJob::simple_singleline(
                notice.title.to_string(),
                style::semibold(13.0),
                p.text,
            );
            tj.wrap = egui::text::TextWrapping::truncate_at_width(title_room);
            let tg = ui.painter().layout_job(tj);
            let tw = tg.size().x;
            ui.painter().galley(pos2(lx, hcy - tg.size().y * 0.5), tg, p.text);
            lx += tw + 8.0;

            if !model_label.is_empty() && rx - lx > 64.0 {
                let mut mj = egui::text::LayoutJob::simple_singleline(
                    format!("· {model_label}"),
                    style::mono(10.5),
                    p.text_faint,
                );
                mj.wrap = egui::text::TextWrapping::truncate_at_width(rx - lx);
                let mg = ui.painter().layout_job(mj);
                ui.painter().galley(pos2(lx, hcy - mg.size().y * 0.5), mg, p.text_faint);
            }

            // Clean wrapped explanation text indented to align neatly with title
            egui::Frame::NONE
                .inner_margin(Margin { left: 31, right: 0, top: 0, bottom: 0 })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.add(
                        egui::Label::new(
                            RichText::new(&notice.body)
                                .font(FontId::proportional(12.5))
                                .color(p.text_muted),
                        )
                        .wrap()
                        .selectable(true),
                    );
                    if show_actions && queued_count > 0 {
                        let qmsg = if queued_count == 1 {
                            "1 queued follow-up is paused so it won’t hit the limit again.".to_string()
                        } else {
                            format!("{queued_count} queued follow-ups are paused so they won’t hit the limit again.")
                        };
                        ui.label(RichText::new(qmsg).font(FontId::proportional(11.0)).color(p.text_faint));
                    }
                    if show_actions {
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            if can_switch_model
                                && quota_action_pill(
                                    ui,
                                    ("chat-qact-model", item_id),
                                    icons::SPARKLE,
                                    t("Switch model"),
                                    true,
                                    p,
                                    dark,
                                )
                                .clicked()
                            {
                                action = Some(QuotaCardAction::SwitchModel);
                            }
                            if quota_action_pill(
                                ui,
                                ("chat-qact-usage", item_id),
                                icons::GAUGE,
                                t("Check quota"),
                                !can_switch_model,
                                p,
                                dark,
                            )
                            .clicked()
                            {
                                action = Some(QuotaCardAction::CheckQuota);
                            }
                            if quota_action_pill(
                                ui,
                                ("chat-qact-acct", item_id),
                                icons::USER_SWITCH,
                                t("Switch account"),
                                false,
                                p,
                                dark,
                            )
                            .clicked()
                            {
                                action = Some(QuotaCardAction::SwitchAccount);
                            }
                            if can_retry
                                && quota_action_pill(
                                    ui,
                                    ("chat-qact-retry", item_id),
                                    icons::ARROW_COUNTER_CLOCKWISE,
                                    t("Retry"),
                                    false,
                                    p,
                                    dark,
                                )
                                .clicked()
                            {
                                action = Some(QuotaCardAction::Retry);
                            }
                        });
                    }
                });
        });

    #[cfg(debug_assertions)]
    crate::devtest::record("chat-quota-card", inner_resp.response.rect);
    (inner_resp.response, action)
}

fn quota_action_pill(
    ui: &mut Ui,
    id_salt: (&str, u64),
    icon: &str,
    label: &str,
    accent: bool,
    p: &style::Palette,
    dark: bool,
) -> egui::Response {
    let fg = if accent { p.warn } else { p.text_muted };
    let g = ui.painter().layout_no_wrap(label.to_string(), style::medium(11.0), fg);
    let w = 22.0 + g.size().x + 10.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 25.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if accent {
        style::soft(p.warn, if resp.hovered() { 0.24 } else if dark { 0.16 } else { 0.14 })
    } else if resp.hovered() {
        p.subtle
    } else {
        p.hover
    };
    let stroke = if accent {
        Stroke::new(1.0, style::soft(p.warn, if resp.hovered() { 0.42 } else { 0.28 }))
    } else {
        Stroke::new(1.0, if resp.hovered() { p.border_strong } else { p.border })
    };
    let draw_fg = if accent {
        p.warn
    } else if resp.hovered() {
        p.text
    } else {
        p.text_muted
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
    ui.painter().rect_stroke(rect, CornerRadius::same(7), stroke, StrokeKind::Inside);
    ui.painter().text(
        pos2(rect.left() + 12.0, rect.center().y),
        Align2::CENTER_CENTER,
        icon,
        style::icon_font(11.0),
        draw_fg,
    );
    let dg = ui.painter().layout_no_wrap(label.to_string(), style::medium(11.0), draw_fg);
    ui.painter().galley(pos2(rect.left() + 22.0, rect.center().y - dg.size().y * 0.5), dg, draw_fg);
    let _ = id_salt;
    resp
}

struct FeedRow {
    start: usize,
    end: usize,
    key: u64,
    sig: u64,
    est_h: f32,
    has_search_target: bool,
}

fn build_feed_rows(chat: &ChatSession, col_w: f32, width_key: u32) -> Vec<FeedRow> {
    let items_len = chat.items.len();
    let mut rows = Vec::with_capacity(items_len);
    let chars_per_line = (col_w / 7.8).max(16.0);
    let mut i = 0;
    while i < items_len {
        let start = i;
        let (end, key, sig, fallback_h) = match &chat.items[i] {
            ChatItem::Thinking { id, .. } | ChatItem::ToolCall { id, .. } => {
                let gid = *id;
                let mut e = i;
                let mut sig = 0x517c_c1b7_2722_0a95u64;
                let open = chat.expanded_activities.contains(&gid);
                if open {
                    sig ^= 1 << 63;
                }
                while e < items_len
                    && matches!(chat.items[e], ChatItem::Thinking { .. } | ChatItem::ToolCall { .. })
                {
                    match &chat.items[e] {
                        ChatItem::Thinking { text, done, .. } => {
                            sig = sig.wrapping_mul(31).wrapping_add(text.len() as u64 + u64::from(*done));
                        }
                        ChatItem::ToolCall { call_id, status, output, diff, .. } => {
                            let to = chat.expanded_tools.contains(call_id);
                            let st = match status {
                                ToolStatus::Running => 1,
                                ToolStatus::Done => 2,
                                ToolStatus::Error => 3,
                            };
                            sig = sig
                                .wrapping_mul(31)
                                .wrapping_add(
                                    output.len() as u64
                                        + diff.as_ref().map_or(0, String::len) as u64
                                        + st * 7
                                        + if to { 101 } else { 0 },
                                );
                        }
                        _ => {}
                    }
                    e += 1;
                }
                let h = if open {
                    28.0 + (e - start) as f32 * 30.0
                } else {
                    24.0
                };
                (e, gid, sig, h)
            }
            ChatItem::User { id, text, attachments } => {
                let sig = (text.len() as u64) ^ ((attachments.len() as u64) << 32);
                let lines = (text.len() as f32 / (chars_per_line * 0.78).max(12.0)).ceil().max(1.0);
                let h = 24.0 + lines * 20.0 + attachments.len() as f32 * 48.0;
                (i + 1, *id, sig, h)
            }
            ChatItem::Assistant { id, text, done, .. } => {
                let sig = (text.len() as u64) ^ (if *done { 1 << 63 } else { 0 });
                let lines = (text.len() as f32 / chars_per_line).ceil().max(1.0);
                let h = 36.0 + lines * 22.0;
                (i + 1, *id, sig, h)
            }
            ChatItem::ResolvedTrace { id, label, detail, .. } => {
                let sig = (label.len() as u64) ^ ((detail.len() as u64) << 16);
                (i + 1, *id, sig, 24.0)
            }
            ChatItem::UsageCard { id, groups, loading, .. } => {
                let sig = (groups.len() as u64) ^ (if *loading { 1 << 63 } else { 0 });
                (i + 1, *id, sig, 160.0)
            }
            ChatItem::SystemNote { id, text, .. } => {
                let sig = text.len() as u64;
                let lines = (text.len() as f32 / chars_per_line).ceil().max(1.0);
                (i + 1, *id, sig, 24.0 + lines * 18.0)
            }
        };

        let est_h = match chat.row_heights.get(&key) {
            Some(&(cw, csig, ch)) if cw == width_key && csig == sig => ch,
            Some(&(cw, csig, ch)) if csig == sig && cw > 0 => {
                (ch * (cw as f32 / width_key.max(1) as f32).clamp(0.45, 2.2)).max(20.0)
            }
            _ => fallback_h,
        };
        let has_search_target = chat.search_scroll_item.is_some_and(|target_id| {
            chat.items[start..end].iter().any(|it| it.id() == target_id)
        });
        rows.push(FeedRow {
            start,
            end,
            key,
            sig,
            est_h,
            has_search_target,
        });
        i = end;
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn render_chat_items(
    ui: &mut Ui,
    chat: &mut ChatSession,
    col_w: f32,
    vp_min_y: f32,
    vp_max_y: f32,
    stick: bool,
    has_profile_support: bool,
    has_multi_profiles: bool,
    p: &style::Palette,
    thumbs: &std::collections::HashMap<std::path::PathBuf, (egui::TextureId, [usize; 2])>,
    actions_out: &mut FeedActions,
) {
    const ROW_GAP: f32 = 16.0;
    const OVERSCAN: f32 = 320.0;
    let dark = p.is_dark();
    let items_len = chat.items.len();
    let active_search_id = if chat.search_open {
        let cursor = chat.search_cursor;
        let ids = chat.cached_search_match_ids();
        ids.get(cursor.min(ids.len().saturating_sub(1))).copied()
    } else {
        None
    };
    // Only show `Retry` on an assistant turn footer when it is actually the latest turn
    // (no trailing error/quota note or later user prompt already renders its own `Retry`).
    let last_assistant_idx = match chat.items.last() {
        Some(ChatItem::Assistant { done: true, .. }) => Some(items_len - 1),
        _ => None,
    };
    let can_retry = !chat.turn_state.is_busy()
        && chat.items.iter().any(|it| matches!(it, ChatItem::User { .. }));

    let width_key = col_w.round() as u32;
    let rows = build_feed_rows(chat, col_w, width_key);
    let rows_len = rows.len();
    let mut y = 24.0_f32;
    let mut skip_h = 0.0_f32;

    for (row_idx, row) in rows.iter().enumerate() {
        let gap_after = if row_idx + 1 < rows_len { ROW_GAP } else { 0.0 };
        let visible = (y + row.est_h >= vp_min_y - OVERSCAN && y <= vp_max_y + OVERSCAN)
            || row.has_search_target
            || (row_idx + 1 == rows_len && (stick || !chat.scrolled_up))
            || (cfg!(debug_assertions) && row_idx == 0);
        y += row.est_h + gap_after;

        if !visible {
            skip_h += row.est_h + gap_after;
            continue;
        }
        if skip_h > 0.0 {
            ui.add_space(skip_h);
            skip_h = 0.0;
        }

        let i = row.start;
        let end = row.end;
        let row_resp = ui.allocate_ui_with_layout(
            vec2(col_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_width(col_w);
                ui.set_max_width(col_w);
                ui.spacing_mut().item_spacing.y = 8.0;
                render_single_chat_row(
                    ui,
                    chat,
                    i,
                    end,
                    items_len,
                    col_w,
                    dark,
                    active_search_id,
                    last_assistant_idx,
                    can_retry,
                    has_profile_support,
                    has_multi_profiles,
                    p,
                    thumbs,
                    actions_out,
                );
            },
        );
        let actual_h = row_resp.response.rect.height().max(1.0);
        chat.row_heights.insert(row.key, (width_key, row.sig, actual_h));
        if gap_after > 0.0 {
            ui.add_space(gap_after);
        }
    }
    if skip_h > 0.0 {
        ui.add_space(skip_h);
    }

    // Subtle syncing indicator while loading conversation history
    if chat.handoff_syncing {
        ui.add_space(ROW_GAP);
        let t = ui.input(|inp| inp.time);
        let pulse = 0.5 + 0.5 * ((t * 4.2).sin() as f32 * 0.5 + 0.5);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let dr = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover()).0;
            ui.painter().circle_filled(dr.center(), 3.0, style::soft(p.accent_text, pulse));
            ui.label(
                RichText::new("Loading conversation…")
                    .font(style::medium(12.0))
                    .color(p.text_muted),
            );
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    } else {
        let trailing_activity_shows_live = matches!(
            chat.items.last(),
            Some(
                ChatItem::Thinking { .. }
                    | ChatItem::ToolCall { .. }
                    | ChatItem::Assistant { done: false, .. }
            )
        );
        let show_footer_running = chat.turn_state == TurnState::Running
            || (chat.turn_state == TurnState::Connecting
                && matches!(chat.items.last(), Some(ChatItem::User { .. })));
        if show_footer_running && !trailing_activity_shows_live {
            ui.add_space(ROW_GAP);
            let live_ms = chat.turn_started_at.map(|t| t.elapsed().as_millis() as u64);
            let t = ui.input(|inp| inp.time);
            let pulse = 0.5 + 0.5 * ((t * 4.2).sin() as f32 * 0.5 + 0.5);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let dr = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover()).0;
                ui.painter().circle_filled(dr.center(), 3.0, style::soft(p.accent_text, pulse));
                let verb = if chat.turn_state == TurnState::Connecting {
                    "Connecting"
                } else if matches!(chat.items.last(), Some(ChatItem::Assistant { .. })) {
                    "Working"
                } else {
                    "Thinking"
                };
                let lbl = match live_ms {
                    Some(ms) => format!("{verb} · {}", format_duration_ms(ms)),
                    None => format!("{verb}…"),
                };
                ui.label(RichText::new(lbl).font(style::medium(12.0)).color(p.text_muted));
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_single_chat_row(
    ui: &mut Ui,
    chat: &mut ChatSession,
    mut i: usize,
    row_end: usize,
    items_len: usize,
    col_w: f32,
    dark: bool,
    active_search_id: Option<u64>,
    last_assistant_idx: Option<usize>,
    can_retry: bool,
    has_profile_support: bool,
    has_multi_profiles: bool,
    p: &style::Palette,
    thumbs: &std::collections::HashMap<std::path::PathBuf, (egui::TextureId, [usize; 2])>,
    actions_out: &mut FeedActions,
) {
    let _ = row_end;
    match &chat.items[i] {
            ChatItem::User { id, text, attachments } => {
                let item_id = *id;
                let is_search_hit = active_search_id == Some(item_id);
                // Cohesive right-aligned user turn: crisp image preview cards & file pills flush with
                // the text bubble directly underneath (tight 5px internal gap, pixel-flush right edge!).
                let text = text.clone();
                let attachments: Vec<ChatAttachment> = attachments.clone();
                let max_bubble_w = (col_w * 0.78).min(col_w).max(80.0);

                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    ui.spacing_mut().item_spacing.y = 5.0;

                    if !attachments.is_empty() {
                        let mut img_atts: Vec<(&ChatAttachment, (egui::TextureId, [usize; 2]))> = Vec::new();
                        let mut file_atts: Vec<&ChatAttachment> = Vec::new();
                        for att in &attachments {
                            if att.is_image
                                && let Some(info) = thumbs.get(&att.path).copied()
                            {
                                img_atts.push((att, info));
                            } else {
                                file_atts.push(att);
                            }
                        }

                        // 1. Sleek rounded image preview cards (aspect-preserved, right-aligned flush with bubble!)
                        if !img_atts.is_empty() {
                            let target_h = if col_w < 260.0 { 68.0 } else { 96.0 };
                            let gap = 6.0;
                            // Lay out into right-aligned rows that fit inside `max_bubble_w`.
                            let mut rows: Vec<Vec<(usize, f32, f32)>> = Vec::new();
                            let mut cur_row: Vec<(usize, f32, f32)> = Vec::new();
                            let mut cur_w = 0.0_f32;
                            for (idx, (_, (_, [tw, th]))) in img_atts.iter().enumerate() {
                                let aspect = ((*tw).max(1) as f32) / ((*th).max(1) as f32);
                                let card_w = (target_h * aspect).clamp(64.0, (max_bubble_w).min(210.0));
                                let need = if cur_row.is_empty() { card_w } else { gap + card_w };
                                if !cur_row.is_empty() && cur_w + need > max_bubble_w {
                                    rows.push(std::mem::take(&mut cur_row));
                                    cur_w = card_w;
                                    cur_row.push((idx, card_w, target_h));
                                } else {
                                    cur_w += need;
                                    cur_row.push((idx, card_w, target_h));
                                }
                            }
                            if !cur_row.is_empty() {
                                rows.push(cur_row);
                            }

                            for row in rows {
                                let total_w: f32 = row.iter().map(|(_, w, _)| *w).sum::<f32>()
                                    + gap * row.len().saturating_sub(1) as f32;
                                let (row_r, _) = ui.allocate_exact_size(vec2(col_w, target_h), Sense::hover());
                                let mut x = (row_r.right() - total_w).max(row_r.left());
                                for (idx, cw, ch) in row {
                                    let (att, (tid, _)) = img_atts[idx];
                                    let cr = Rect::from_min_size(pos2(x, row_r.top()), vec2(cw, ch));
                                    x += cw + gap;
                                    let r = ui
                                        .interact(cr, Id::new(("chat-user-img", item_id, idx)), Sense::click())
                                        .on_hover_text(format!("{}\n{}", att.display_name, att.path.display()));
                                    #[cfg(debug_assertions)]
                                    if idx == 0 {
                                        crate::devtest::record("chat-att-image-chip", cr);
                                    }
                                    if r.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    let rad = CornerRadius::same(12);
                                    ui.painter().rect_filled(cr, rad, user_bubble_fill(p));
                                    paint_rounded_image(ui.painter(), cr, tid, rad);
                                    if r.hovered() {
                                        ui.painter().rect_filled(
                                            cr,
                                            rad,
                                            Color32::from_rgba_unmultiplied(255, 255, 255, if dark { 14 } else { 18 }),
                                        );
                                    }
                                    ui.painter().rect_stroke(
                                        cr,
                                        rad,
                                        Stroke::new(1.0, if r.hovered() { p.border_strong } else { p.border }),
                                        StrokeKind::Inside,
                                    );
                                    if r.clicked() {
                                        actions_out.open_att = Some((att.path.clone(), true));
                                    }
                                }
                            }
                        }

                        // 2. Non-image file chips (or fallback if an image couldn't decode), Material icon + flush right edge
                        if !file_atts.is_empty() {
                            let gap = 6.0;
                            let chip_h = 26.0;
                            let measured: Vec<(&ChatAttachment, std::sync::Arc<egui::Galley>, f32)> = file_atts
                                .into_iter()
                                .map(|att| {
                                    let lbl = truncate_line(&att.display_name, 28);
                                    let g = ui.painter().layout_no_wrap(lbl, style::medium(11.5), p.text_muted);
                                    let cw = (8.0 + 14.0 + 6.0 + g.size().x + 10.0).min(max_bubble_w);
                                    (att, g, cw)
                                })
                                .collect();
                            let mut rows: Vec<Vec<usize>> = Vec::new();
                            let mut cur_row: Vec<usize> = Vec::new();
                            let mut cur_w = 0.0_f32;
                            for (idx, (_, _, cw)) in measured.iter().enumerate() {
                                let need = if cur_row.is_empty() { *cw } else { gap + *cw };
                                if !cur_row.is_empty() && cur_w + need > max_bubble_w {
                                    rows.push(std::mem::take(&mut cur_row));
                                    cur_w = *cw;
                                    cur_row.push(idx);
                                } else {
                                    cur_w += need;
                                    cur_row.push(idx);
                                }
                            }
                            if !cur_row.is_empty() {
                                rows.push(cur_row);
                            }
                            for row in rows {
                                let total_w: f32 = row.iter().map(|&idx| measured[idx].2).sum::<f32>()
                                    + gap * row.len().saturating_sub(1) as f32;
                                let (row_r, _) = ui.allocate_exact_size(vec2(col_w, chip_h), Sense::hover());
                                let mut x = (row_r.right() - total_w).max(row_r.left());
                                for idx in row {
                                    let (att, ref g, cw) = measured[idx];
                                    let cr = Rect::from_min_size(pos2(x, row_r.top()), vec2(cw, chip_h));
                                    x += cw + gap;
                                    let r = ui
                                        .interact(cr, Id::new(("chat-user-file", item_id, idx)), Sense::click())
                                        .on_hover_text(att.path.display().to_string());
                                    if r.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    let rad = CornerRadius::same(9);
                                    ui.painter().rect_filled(cr, rad, user_bubble_fill(p));
                                    ui.painter().rect_stroke(
                                        cr,
                                        rad,
                                        Stroke::new(1.0, if r.hovered() { p.border_strong } else { p.border }),
                                        StrokeKind::Inside,
                                    );
                                    let cp = ui.painter().with_clip_rect(cr.intersect(ui.clip_rect()));
                                    icons::paint_entry_icon(
                                        &cp,
                                        pos2(cr.left() + 8.0 + 7.0, cr.center().y),
                                        13.0,
                                        &att.display_name,
                                        false,
                                        false,
                                        false,
                                        false,
                                        p,
                                    );
                                    cp.galley(
                                        pos2(cr.left() + 8.0 + 14.0 + 6.0, cr.center().y - g.size().y * 0.5),
                                        std::sync::Arc::clone(g),
                                        if r.hovered() { p.text } else { p.text_muted },
                                    );
                                    if r.clicked() {
                                        actions_out.open_att = Some((att.path.clone(), att.is_image));
                                    }
                                }
                            }
                        }
                    }

                    if !text.is_empty() {
                        let pad_x = 15.0;
                        let pad_y = 9.0;
                        let max_text_w = (max_bubble_w - pad_x * 2.0).max(48.0);
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap.max_width = max_text_w;
                        job.append(
                            &text,
                            0.0,
                            egui::TextFormat {
                                font_id: FontId::proportional(13.5),
                                color: p.text,
                                line_height: Some(13.5 * 1.48),
                                ..Default::default()
                            },
                        );
                        let galley = ui.painter().layout_job(job);
                        let bubble_w = (galley.size().x.ceil() + pad_x * 2.0 + 4.0).clamp(48.0, max_bubble_w);
                        let bubble_h = (galley.size().y.ceil() + pad_y * 2.0).max(36.0);

                        let (row_r, _) = ui.allocate_exact_size(vec2(col_w, bubble_h), Sense::hover());
                        let bubble_r = Rect::from_min_size(
                            pos2(row_r.right() - bubble_w, row_r.top()),
                            vec2(bubble_w, bubble_h),
                        );
                        #[cfg(debug_assertions)]
                        if i == 0 {
                            crate::devtest::record("chat-user-bubble-0", bubble_r);
                        }
                        let r_rad = CornerRadius::same(16);
                        ui.painter().rect_filled(bubble_r, r_rad, user_bubble_fill(p));
                        if style::is_translucent() {
                            ui.painter().rect_stroke(bubble_r, r_rad, Stroke::new(1.0, p.border), StrokeKind::Inside);
                        }
                        let text_r = bubble_r.shrink2(vec2(pad_x, pad_y));
                        ui.scope_builder(UiBuilder::new().max_rect(text_r), |ui| {
                            ui.add(egui::Label::new(std::sync::Arc::clone(&galley)).selectable(true));
                        });
                        let just_copied = chat
                            .copied_item
                            .is_some_and(|(cid, at)| cid == item_id && at.elapsed().as_secs_f32() < 1.6);
                        if just_copied {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                        }
                        let left_room = bubble_r.left() - row_r.left();
                        if left_room >= 58.0
                            && (just_copied || (ui.ui_contains_pointer() && ui.rect_contains_pointer(row_r)))
                        {
                            let ay = (bubble_r.top() + 18.0).min(bubble_r.center().y);
                            let copy_r = Rect::from_center_size(pos2(bubble_r.left() - 18.0, ay), vec2(24.0, 24.0));
                            let copy_resp = ui
                                .interact(copy_r, Id::new(("chat-user-copy", item_id)), Sense::click())
                                .on_hover_text(if just_copied { t("Copied") } else { t("Copy") });
                            if copy_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                ui.painter().rect_filled(copy_r, CornerRadius::same(6), p.hover);
                            }
                            ui.painter().text(
                                copy_r.center(),
                                Align2::CENTER_CENTER,
                                if just_copied { icons::CHECK } else { icons::COPY },
                                style::icon_font(12.5),
                                if just_copied {
                                    p.ok
                                } else if copy_resp.hovered() {
                                    p.text
                                } else {
                                    p.text_faint
                                },
                            );
                            if copy_resp.clicked() {
                                ui.ctx().copy_text(text.clone());
                                chat.copied_item = Some((item_id, std::time::Instant::now()));
                            }

                            let reuse_r = Rect::from_center_size(pos2(copy_r.left() - 16.0, ay), vec2(24.0, 24.0));
                            let reuse_resp = ui
                                .interact(reuse_r, Id::new(("chat-user-reuse", item_id)), Sense::click())
                                .on_hover_text(t("Reuse in composer"));
                            if reuse_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                ui.painter().rect_filled(reuse_r, CornerRadius::same(6), p.hover);
                            }
                            ui.painter().text(
                                reuse_r.center(),
                                Align2::CENTER_CENTER,
                                icons::ARROW_U_UP_LEFT,
                                style::icon_font(12.0),
                                if reuse_resp.hovered() { p.text } else { p.text_faint },
                            );
                            if reuse_resp.clicked() {
                                actions_out.reuse_prompt = Some((text.clone(), attachments.clone()));
                            }
                        }
                        if is_search_hit {
                            ui.painter().rect_stroke(
                                bubble_r.expand(1.5),
                                CornerRadius::same(17),
                                Stroke::new(2.0, p.accent),
                                StrokeKind::Outside,
                            );
                        }
                        if chat.search_scroll_item == Some(item_id) {
                            chat.search_scroll_item = None;
                            ui.scroll_to_rect(bubble_r, Some(Align::Center));
                        }
                    }
                });
            }
            ChatItem::Thinking { id, .. } | ChatItem::ToolCall { id, .. } => {
                // Group consecutive Thinking + ToolCall items into ONE rich, serene disclosure line.
                let group_id = *id;
                let start = i;
                while i < items_len
                    && matches!(chat.items[i], ChatItem::Thinking { .. } | ChatItem::ToolCall { .. })
                {
                    i += 1;
                }
                let slice = &chat.items[start..i];
                let step_count = slice.len();
                let mut any_running = false;
                let mut error_count = 0usize;
                let mut tool_count = 0usize;
                let mut total_add = 0usize;
                let mut total_del = 0usize;
                let mut recorded_ms = 0u64;
                let mut has_dur = false;

                for it in slice {
                    match it {
                        ChatItem::Thinking { done, duration_ms, .. } => {
                            if !*done {
                                any_running = true;
                            }
                            if let Some(ms) = duration_ms {
                                recorded_ms = recorded_ms.saturating_add(*ms);
                                has_dur = true;
                            }
                        }
                        ChatItem::ToolCall {
                            status,
                            lines_added,
                            lines_removed,
                            duration_ms,
                            ..
                        } => {
                            tool_count += 1;
                            if *status == ToolStatus::Running {
                                any_running = true;
                            } else if *status == ToolStatus::Error {
                                error_count += 1;
                            }
                            total_add += *lines_added;
                            total_del += *lines_removed;
                            if let Some(ms) = duration_ms {
                                recorded_ms = recorded_ms.saturating_add(*ms);
                                has_dur = true;
                            }
                        }
                        _ => {}
                    }
                }
                let is_turn_active_tail = i == items_len && chat.turn_state == TurnState::Running;
                let any_item_running = any_running;
                let any_running = any_item_running || is_turn_active_tail;
                let all_failed = tool_count > 0 && error_count == tool_count;

                let live_ms: Option<u64> = if any_running {
                    let active_ms = slice.iter().rev().find_map(|it| match it {
                        ChatItem::ToolCall { call_id, status: ToolStatus::Running, .. } => chat
                            .tool_started_at
                            .get(call_id)
                            .map(|t| t.elapsed().as_millis() as u64),
                        ChatItem::Thinking { done: false, .. } => chat
                            .thinking_started_at
                            .or(chat.turn_started_at)
                            .map(|t| t.elapsed().as_millis() as u64),
                        _ => None,
                    });
                    match active_ms {
                        Some(a) => Some(recorded_ms.saturating_add(a)),
                        None => chat
                            .turn_started_at
                            .map(|t| (t.elapsed().as_millis() as u64).max(recorded_ms))
                            .or_else(|| has_dur.then_some(recorded_ms)),
                    }
                } else {
                    (has_dur && recorded_ms >= 10).then_some(recorded_ms)
                };

                let dur_badge = live_ms.map(format_duration_ms);
                let live_label = format_activity_group_label(
                    any_running,
                    any_item_running,
                    slice,
                    step_count,
                    tool_count,
                    dur_badge.as_deref(),
                );

                if any_running {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }

                let group_has_search_hit = active_search_id.is_some_and(|sid| {
                    chat.items[start..i].iter().any(|it| it.id() == sid)
                });
                let group_wants_scroll = chat.search_scroll_item.is_some_and(|sid| {
                    chat.items[start..i].iter().any(|it| it.id() == sid)
                });
                if group_wants_scroll {
                    chat.expanded_activities.insert(group_id);
                }
                let open = chat.expanded_activities.contains(&group_id);
                // Best-practice calm status hierarchy: intermediate non-zero tool exits (e.g. rg
                // 0 matches, initial test failure before fixing) never paint the whole turn red.
                // Keep the summary row serene/neutral and append a quiet muted-amber issue count.
                let fg_base = if any_running { p.text_muted } else { p.text_faint };
                let issue_col = style::soft(p.warn, if dark { 0.85 } else { 0.90 });
                let issue_g = (!any_running && error_count > 0).then(|| {
                    let word = if error_count == 1 { "issue" } else { "issues" };
                    ui.painter().layout_no_wrap(format!("· {error_count} {word}"), style::mono(10.5), issue_col)
                });
                let issue_w = issue_g.as_ref().map_or(0.0, |g| g.size().x + 7.0);
                let add_g = (total_add > 0)
                    .then(|| ui.painter().layout_no_wrap(format!("+{total_add}"), style::mono(10.5), p.ok));
                let del_g = (total_del > 0)
                    .then(|| ui.painter().layout_no_wrap(format!("-{total_del}"), style::mono(10.5), p.err));
                let diff_w = add_g.as_ref().map_or(0.0, |g| g.size().x + 7.0)
                    + del_g.as_ref().map_or(0.0, |g| g.size().x + 5.0);
                let max_lbl_w = (col_w - (6.0 + 16.0 + issue_w + diff_w + 18.0 + 6.0)).max(40.0);
                let mut lj = egui::text::LayoutJob::simple_singleline(live_label.clone(), style::medium(12.0), fg_base);
                lj.wrap = egui::text::TextWrapping::truncate_at_width(max_lbl_w);
                let g_lbl = ui.painter().layout_job(lj);
                let pill_w = (6.0 + 16.0 + g_lbl.size().x + issue_w + diff_w + 18.0 + 6.0).min(col_w);

                let (row_r, _) = ui.allocate_exact_size(vec2(col_w, 24.0), Sense::hover());
                let trig_r = Rect::from_min_size(row_r.min, vec2(pill_w, 24.0));
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-worked-header", trig_r);
                if group_has_search_hit {
                    ui.painter().vline(
                        row_r.left() - 4.0,
                        row_r.y_range(),
                        Stroke::new(2.5, p.accent),
                    );
                }
                if group_wants_scroll {
                    chat.search_scroll_item = None;
                    ui.scroll_to_rect(row_r, Some(Align::Center));
                }
                let trig_resp = ui.interact(trig_r, ui.make_persistent_id(("chat-act-trig", group_id)), Sense::click());
                let tp = ui.painter().with_clip_rect(trig_r.intersect(ui.clip_rect()));
                if trig_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    tp.rect_filled(trig_r, CornerRadius::same(7), p.hover);
                }

                let fg = if trig_resp.hovered() { p.text } else { fg_base };
                let cy = trig_r.center().y;
                let mut x = trig_r.left() + 6.0;

                // Leading indicator: pulsing dot while active, subtle icon when done
                if any_running {
                    let t = ui.input(|inp| inp.time);
                    let pulse = 0.55 + 0.45 * ((t * 4.2).sin() as f32 * 0.5 + 0.5);
                    tp.circle_filled(
                        pos2(x + 5.0, cy),
                        3.0,
                        style::soft(p.accent_text, pulse),
                    );
                } else {
                    let ico = if all_failed {
                        icons::WARNING_CIRCLE
                    } else if tool_count == 0 {
                        icons::SPARKLE
                    } else {
                        icons::CHECK_CIRCLE
                    };
                    let ico_col = if all_failed { issue_col } else { p.text_faint };
                    tp.text(
                        pos2(x + 5.0, cy),
                        Align2::CENTER_CENTER,
                        ico,
                        style::icon_font(12.0),
                        ico_col,
                    );
                }
                x += 16.0;

                let mut lj_draw = egui::text::LayoutJob::simple_singleline(live_label, style::medium(12.0), fg);
                lj_draw.wrap = egui::text::TextWrapping::truncate_at_width(max_lbl_w);
                let g_draw = ui.painter().layout_job(lj_draw);
                let lbl_w = g_draw.size().x;
                tp.galley(pos2(x, cy - g_draw.size().y * 0.5), g_draw, fg);
                x += lbl_w;

                if let Some(ig) = issue_g {
                    x += 7.0;
                    let w = ig.size().x;
                    tp.galley(pos2(x, cy - ig.size().y * 0.5), ig, issue_col);
                    x += w;
                }

                if let Some(ag) = add_g {
                    x += 7.0;
                    let w = ag.size().x;
                    tp.galley(pos2(x, cy - ag.size().y * 0.5), ag, p.ok);
                    x += w;
                }
                if let Some(dg) = del_g {
                    x += 5.0;
                    let w = dg.size().x;
                    tp.galley(pos2(x, cy - dg.size().y * 0.5), dg, p.err);
                    x += w;
                }

                tp.text(
                    pos2(x + 10.0, cy),
                    Align2::CENTER_CENTER,
                    if open { icons::CARET_DOWN } else { icons::CARET_RIGHT },
                    style::icon_font(10.5),
                    if trig_resp.hovered() { p.text_muted } else { p.text_ghost },
                );

                if trig_resp.clicked() {
                    if open {
                        chat.expanded_activities.remove(&group_id);
                    } else {
                        chat.expanded_activities.insert(group_id);
                    }
                }

                if open {
                    let mut toggle_tool: Option<String> = None;
                    let resp = egui::Frame::NONE
                        .inner_margin(Margin { left: 18, right: 0, top: 2, bottom: 2 })
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            for item in &chat.items[start..i] {
                                match item {
                                    ChatItem::Thinking { text, duration_ms, .. } => {
                                        if let Some(ms) = duration_ms {
                                            ui.label(
                                                RichText::new(format!("Thought · {}", format_duration_ms(*ms)))
                                                    .font(style::mono(10.5))
                                                    .color(p.text_faint),
                                            );
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(text.trim())
                                                    .font(FontId::proportional(12.0))
                                                    .color(p.text_muted),
                                            )
                                            .wrap(),
                                        );
                                    }
                                    ChatItem::ToolCall {
                                        call_id,
                                        kind,
                                        title,
                                        target,
                                        output,
                                        diff,
                                        status,
                                        lines_added,
                                        lines_removed,
                                        duration_ms,
                                        ..
                                    } => {
                                        let tool_open = chat.expanded_tools.contains(call_id);
                                        let (rr, r) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                                        if r.hovered() {
                                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                            ui.painter().rect_filled(rr, CornerRadius::same(6), p.hover);
                                        }
                                        let ico = match kind {
                                            ToolKind::Read => icons::FILE_TEXT,
                                            ToolKind::Edit => icons::PENCIL_SIMPLE,
                                            ToolKind::Bash => icons::TERMINAL,
                                            ToolKind::Search => icons::MAGNIFYING_GLASS,
                                            ToolKind::Web => icons::GLOBE_SIMPLE,
                                            ToolKind::Mcp => icons::PLUG,
                                            ToolKind::Other => icons::WRENCH,
                                        };
                                        let icon_col = match status {
                                            ToolStatus::Running => p.info,
                                            ToolStatus::Done => p.text_faint,
                                            ToolStatus::Error => p.err,
                                        };
                                        ui.painter().text(
                                            pos2(rr.left() + 8.0, rr.center().y),
                                            Align2::CENTER_CENTER,
                                            ico,
                                            style::icon_font(12.0),
                                            icon_col,
                                        );
                                        let label_str = if target.trim().is_empty() || target.trim() == title.trim() {
                                            title.trim().to_string()
                                        } else {
                                            format!("{}  {}", title.trim(), target.trim())
                                        };
                                        let mut rx = rr.right() - 8.0;
                                        let step_ms = (*duration_ms).or_else(|| {
                                            (*status == ToolStatus::Running)
                                                .then(|| chat.tool_started_at.get(call_id).map(|t| t.elapsed().as_millis() as u64))
                                                .flatten()
                                        });
                                        if let Some(ms) = step_ms {
                                            let ds = format_duration_ms(ms);
                                            let g = ui.painter().layout_no_wrap(ds, style::mono(10.5), p.text_ghost);
                                            let gw = g.size().x;
                                            ui.painter().galley(pos2(rx - gw, rr.center().y - g.size().y * 0.5), g, p.text_ghost);
                                            rx -= gw + 8.0;
                                        }
                                        if *lines_removed > 0 {
                                            let del_s = format!("-{lines_removed}");
                                            let g = ui.painter().layout_no_wrap(del_s, style::mono(10.5), p.err);
                                            let gw = g.size().x;
                                            ui.painter().galley(pos2(rx - gw, rr.center().y - g.size().y * 0.5), g, p.err);
                                            rx -= gw + 6.0;
                                        }
                                        if *lines_added > 0 {
                                            let add_s = format!("+{lines_added}");
                                            let g = ui.painter().layout_no_wrap(add_s, style::mono(10.5), p.ok);
                                            let gw = g.size().x;
                                            ui.painter().galley(pos2(rx - gw, rr.center().y - g.size().y * 0.5), g, p.ok);
                                            rx -= gw + 6.0;
                                        }
                                        let mut opened_file_direct = false;
                                        if matches!(kind, ToolKind::Read | ToolKind::Edit)
                                            && !target.trim().is_empty()
                                            && r.hovered()
                                        {
                                            let open_r = Rect::from_center_size(pos2((rx - 8.0).max(rr.left() + 26.0), rr.center().y), vec2(18.0, 18.0));
                                            let or = ui
                                                .interact(open_r, ui.make_persistent_id(("chat-tool-open", call_id)), Sense::click())
                                                .on_hover_text(t("Open file in Editor"));
                                            if or.hovered() {
                                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                                ui.painter().rect_filled(open_r, CornerRadius::same(4), p.subtle);
                                            }
                                            ui.painter().text(
                                                open_r.center(),
                                                Align2::CENTER_CENTER,
                                                icons::ARROW_SQUARE_OUT,
                                                style::icon_font(11.0),
                                                if or.hovered() { p.accent_text } else { p.text_faint },
                                            );
                                            if or.clicked() {
                                                opened_file_direct = true;
                                                actions_out.clicked_link = Some(target.trim().to_string());
                                            }
                                            rx = open_r.left() - 6.0;
                                        }
                                        let lbl_room = (rx - (rr.left() + 22.0) - 6.0).max(24.0);
                                        let mut tj = egui::text::LayoutJob::simple_singleline(label_str, style::mono(11.5), p.text_muted);
                                        tj.wrap = egui::text::TextWrapping::truncate_at_width(lbl_room);
                                        let tg = ui.painter().layout_job(tj);
                                        ui.painter().galley(pos2(rr.left() + 22.0, rr.center().y - tg.size().y * 0.5), tg, p.text_muted);
                                        if r.clicked() && !opened_file_direct {
                                            toggle_tool = Some(call_id.clone());
                                        }
                                        if tool_open && (diff.is_some() || !output.is_empty()) {
                                            render_tool_drawer(ui, call_id, diff.as_deref(), output, p, dark);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        });
                    if let Some(cid) = toggle_tool
                        && !chat.expanded_tools.remove(&cid)
                    {
                        chat.expanded_tools.insert(cid);
                    }
                    let x = resp.response.rect.left() + 5.0;
                    ui.painter().vline(x, resp.response.rect.y_range(), Stroke::new(1.0, p.border));
                }
            }
            ChatItem::Assistant { id, text, done, metrics } => {
                let item_id = *id;
                let text = text.clone();
                let done = *done;
                let metrics = metrics.clone();
                let is_turn_end = done
                    && chat
                        .items
                        .get(i + 1)
                        .is_none_or(|next| matches!(next, ChatItem::User { .. }));
                let is_search_hit = active_search_id == Some(item_id);
                let quota_notice = done.then(|| parse_quota_notice(&text)).flatten();

                // Skip back-to-back superseded quota notices (e.g. loaded from older history)
                // so only the latest countdown card appears for a given turn.
                let superseded_quota = quota_notice.is_some()
                    && chat.items.get(i + 1).is_some_and(|next| match next {
                        ChatItem::Assistant { text: nt, done: true, .. } => parse_quota_notice(nt).is_some(),
                        ChatItem::SystemNote { text: nt, is_error: true, .. } => parse_quota_notice(nt).is_some(),
                        _ => false,
                    });
                if superseded_quota {
                    return;
                }

                if let Some(notice) = quota_notice {
                    let is_latest_quota = !chat.turn_state.is_busy() && i + 1 == items_len;
                    let can_switch_model = chat.capabilities.supports_models && chat.models.len() > 1;
                    let model_lbl = chat.current_model_label();
                    let (card_resp, qa) = render_quota_limit_card(
                        ui,
                        item_id,
                        &notice,
                        &model_lbl,
                        chat.queued_prompts.len(),
                        is_latest_quota,
                        can_switch_model,
                        can_retry,
                        is_search_hit,
                        p,
                        dark,
                    );
                    if let Some(a) = qa {
                        actions_out.quota_action = Some(a);
                    }
                    if chat.search_scroll_item == Some(item_id) {
                        chat.search_scroll_item = None;
                        ui.scroll_to_rect(card_resp.rect, Some(Align::Center));
                    }
                    return;
                }

                let resp = ui.push_id(("chat-assistant-item", item_id), |ui| {
                    ui.vertical(|ui| {
                        render_markdown_prose(
                            ui,
                            item_id,
                            &text,
                            p,
                            &mut chat.copied_code_key,
                            &mut actions_out.clicked_link,
                        );
                    })
                });
                let resp = resp.inner;
                if is_search_hit {
                    let hr = resp.response.rect.expand2(vec2(6.0, 4.0));
                    ui.painter().vline(
                        hr.left() - 2.0,
                        hr.y_range(),
                        Stroke::new(2.5, p.accent),
                    );
                }
                if chat.search_scroll_item == Some(item_id) {
                    chat.search_scroll_item = None;
                    ui.scroll_to_rect(resp.response.rect, Some(Align::Center));
                }
                if is_turn_end {
                    let just_copied = chat
                        .copied_item
                        .is_some_and(|(cid, at)| cid == item_id && at.elapsed().as_secs_f32() < 1.6);
                    if just_copied {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    let show_retry = can_retry && last_assistant_idx == Some(i);
                    let (clicked_copy, clicked_retry) = render_turn_footer(
                        ui,
                        chat.agent,
                        &chat.current_model_label(),
                        chat.effort.as_deref().filter(|_| chat.capabilities.supports_effort && !chat.efforts.is_empty()),
                        metrics.as_ref(),
                        chat.capabilities.protocol_label,
                        just_copied,
                        show_retry,
                        p,
                    );
                    if clicked_copy {
                        ui.ctx().copy_text(text);
                        chat.copied_item = Some((item_id, std::time::Instant::now()));
                    }
                    if clicked_retry {
                        actions_out.clicked_retry = true;
                    }
                } else if !done && chat.turn_state == TurnState::Running {
                    let live_ms = chat.turn_started_at.map(|t| t.elapsed().as_millis() as u64);
                    let t = ui.input(|inp| inp.time);
                    let pulse = 0.5 + 0.5 * ((t * 4.2).sin() as f32 * 0.5 + 0.5);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let dr = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover()).0;
                        ui.painter().circle_filled(dr.center(), 2.8, style::soft(p.accent_text, pulse));
                        let lbl = match live_ms {
                            Some(ms) => format!("Generating · {}", format_duration_ms(ms)),
                            None => "Generating…".to_string(),
                        };
                        ui.label(RichText::new(lbl).font(style::mono(10.5)).color(p.text_faint));
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                }
            }
            ChatItem::ResolvedTrace { ok, label, detail, .. } => {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new("•").color(if *ok { p.ok } else { p.err }));
                    ui.label(RichText::new(label.as_str()).font(FontId::proportional(11.5)).color(p.text_faint));
                    ui.label(RichText::new(truncate_line(detail, 84)).font(style::mono(11.0)).color(p.text_muted));
                });
            }
            ChatItem::UsageCard {
                id,
                agent,
                title,
                subtitle,
                loading,
                error,
                description,
                groups,
                session_usage,
            } => {
                if render_usage_card(
                    ui,
                    *agent,
                    title,
                    subtitle,
                    *loading,
                    error.as_deref(),
                    description.as_deref(),
                    groups,
                    session_usage.as_ref(),
                    p,
                    dark,
                ) {
                    actions_out.refresh_usage = Some(*id);
                }
            }
            ChatItem::SystemNote { id, text, is_error } => {
                let item_id = *id;
                let is_search_hit = active_search_id == Some(item_id);
                let text = text.clone();
                let is_error = *is_error;
                if is_error && let Some(notice) = parse_quota_notice(&text) {
                    let is_latest_quota = !chat.turn_state.is_busy() && i + 1 == items_len;
                    let can_switch_model = chat.capabilities.supports_models && chat.models.len() > 1;
                    let model_lbl = chat.current_model_label();
                    let (card_resp, qa) = render_quota_limit_card(
                        ui,
                        item_id,
                        &notice,
                        &model_lbl,
                        chat.queued_prompts.len(),
                        is_latest_quota,
                        can_switch_model,
                        can_retry || chat.driver.is_none(),
                        is_search_hit,
                        p,
                        dark,
                    );
                    if let Some(a) = qa {
                        actions_out.quota_action = Some(a);
                    }
                    if chat.search_scroll_item == Some(item_id) {
                        chat.search_scroll_item = None;
                        ui.scroll_to_rect(card_resp.rect, Some(Align::Center));
                    }
                    return;
                }
                let dot_col = if is_error { p.err } else { p.text_faint };
                let note_fill = if style::is_translucent() {
                    if is_error {
                        if dark {
                            Color32::from_rgba_unmultiplied(44, 24, 26, 224)
                        } else {
                            Color32::from_rgba_unmultiplied(252, 236, 236, 238)
                        }
                    } else if dark {
                        Color32::from_rgba_unmultiplied(30, 31, 36, 210)
                    } else {
                        Color32::from_rgba_unmultiplied(242, 241, 236, 232)
                    }
                } else if is_error {
                    style::tint(p.err, dark)
                } else {
                    p.hover
                };
                let note_stroke = if is_search_hit {
                    Stroke::new(1.5, p.accent)
                } else if is_error {
                    Stroke::new(1.0, style::soft(p.err, if dark { 0.36 } else { 0.28 }))
                } else {
                    Stroke::new(1.0, p.border)
                };
                let err_actions = if is_error && !chat.turn_state.is_busy() && i + 1 == items_len {
                    classify_error_note_actions(
                        &text,
                        has_profile_support,
                        has_multi_profiles,
                        can_retry || chat.driver.is_none(),
                    )
                } else {
                    ErrorNoteActions::default()
                };
                let action_count = usize::from(err_actions.sign_in)
                    + usize::from(err_actions.switch_account)
                    + usize::from(err_actions.retry);
                let inline_single_action = action_count == 1
                    && !text.contains('\n')
                    && text.len() < 64
                    && ui.available_width() >= 300.0;
                let note_resp = egui::Frame::NONE
                    .fill(note_fill)
                    .corner_radius(CornerRadius::same(10))
                    .stroke(note_stroke)
                    .inner_margin(Margin::symmetric(13, 9))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let d = ui.allocate_exact_size(vec2(6.0, 16.0), Sense::hover()).0;
                                ui.painter().circle_filled(d.center(), 2.8, dot_col);
                                let reserve = if inline_single_action { 84.0 } else { 0.0 };
                                let lbl_w = (ui.available_width() - reserve).max(60.0);
                                ui.allocate_ui(vec2(lbl_w, 0.0), |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&text)
                                                .font(FontId::proportional(12.0))
                                                .color(if is_error { p.text } else { p.text_muted }),
                                        )
                                        .wrap()
                                        .selectable(true),
                                    );
                                });
                                if inline_single_action {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if err_actions.sign_in {
                                            if quiet_pill_btn(ui, t("Sign in"), p.accent_text, p.accent_tint).clicked() {
                                                actions_out.system_note_action = Some(SystemNoteAction::SignIn);
                                            }
                                        } else if err_actions.switch_account {
                                            if quiet_pill_btn(ui, t("Switch account"), p.text, p.subtle).clicked() {
                                                actions_out.system_note_action = Some(SystemNoteAction::SwitchAccount);
                                            }
                                        } else if err_actions.retry
                                            && quiet_pill_btn(ui, t("Retry"), p.text, p.subtle).clicked()
                                        {
                                            actions_out.clicked_retry = true;
                                        }
                                    });
                                }
                            });
                            if action_count > 0 && !inline_single_action {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                    ui.add_space(14.0);
                                    if err_actions.sign_in
                                        && quiet_pill_btn(ui, t("Sign in"), p.accent_text, p.accent_tint).clicked()
                                    {
                                        actions_out.system_note_action = Some(SystemNoteAction::SignIn);
                                    }
                                    if err_actions.switch_account
                                        && quiet_pill_btn(ui, t("Switch account"), p.text, p.subtle).clicked()
                                    {
                                        actions_out.system_note_action = Some(SystemNoteAction::SwitchAccount);
                                    }
                                    if err_actions.retry
                                        && quiet_pill_btn(ui, t("Retry"), p.text, p.subtle).clicked()
                                    {
                                        actions_out.clicked_retry = true;
                                    }
                                });
                            }
                        });
                    });
                if chat.search_scroll_item == Some(item_id) {
                    chat.search_scroll_item = None;
                    ui.scroll_to_rect(note_resp.response.rect, Some(Align::Center));
                }
                let _ = i;
            }
        }
}

/// Formats a Unix reset timestamp into a concise human countdown (`refreshes in 3h 27m`, `refreshes in 5d 10h`).
fn format_quota_reset(resets_at_unix: Option<i64>, now_unix: i64, remaining: f32) -> String {
    if let Some(ts) = resets_at_unix {
        let diff = ts.saturating_sub(now_unix);
        if diff > 0 {
            return format!("refreshes in {}", crate::profiles::format_countdown(diff as u64));
        }
        return "Reset".to_string();
    }
    if remaining >= 0.999 {
        "Full".to_string()
    } else {
        String::new()
    }
}

/// Sculpted native provider quota card rendered in-feed when running `/usage` (e.g. `agy usage --json`).
/// Returns `true` if the user clicked the Refresh button on the card.
#[allow(clippy::too_many_arguments)]
fn render_usage_card(
    ui: &mut Ui,
    agent: AgentKind,
    title: &str,
    subtitle: &str,
    loading: bool,
    error: Option<&str>,
    description: Option<&str>,
    groups: &[tc_agent::sessions::QuotaGroup],
    session_usage: Option<&ContextUsage>,
    p: &style::Palette,
    dark: bool,
) -> bool {
    let mut clicked_refresh = false;
    let now_unix = crate::profiles::now_unix_secs();

    let card_resp = egui::Frame::NONE
        .fill(dock_surface_fill(p))
        .corner_radius(CornerRadius::same(14))
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;

            // Header row: Logo + Title + native source pill on left, Refresh icon button on right
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let lr = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover()).0;
                if !agent_logo::paint(ui.painter(), lr, agent, p.text, false) {
                    ui.painter().text(
                        lr.center(),
                        Align2::CENTER_CENTER,
                        agent.mark(),
                        style::mono(10.0),
                        p.text,
                    );
                }
                ui.label(RichText::new(title).font(style::semibold(13.5)).color(p.text));
                if !subtitle.is_empty() {
                    let g = ui.painter().layout_no_wrap(subtitle.to_string(), style::mono(10.0), p.text_faint);
                    let bw = g.size().x + 12.0;
                    let (br, _) = ui.allocate_exact_size(vec2(bw, 19.0), Sense::hover());
                    ui.painter().rect_filled(br, CornerRadius::same(6), p.hover);
                    ui.painter().galley(
                        pos2(br.left() + 6.0, br.center().y - g.size().y * 0.5),
                        g,
                        p.text_faint,
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let rf = ghost_icon_btn(ui, icons::ARROWS_CLOCKWISE, 13.0, p);
                    if rf.on_hover_text(t("Refresh quota")).clicked() && !loading {
                        clicked_refresh = true;
                    }
                });
            });

            if loading {
                let t = ui.input(|inp| inp.time);
                let pulse = 0.5 + 0.5 * ((t * 4.2).sin() as f32 * 0.5 + 0.5);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let dr = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover()).0;
                    ui.painter().circle_filled(dr.center(), 3.0, style::soft(p.accent_text, pulse));
                    ui.label(
                        RichText::new(format!("Fetching live quota via {subtitle}…"))
                            .font(FontId::proportional(12.5))
                            .color(p.text_muted),
                    );
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            } else if let Some(err) = error {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let dr = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover()).0;
                    ui.painter().circle_filled(dr.center(), 2.8, p.err);
                    ui.add(
                        egui::Label::new(
                            RichText::new(err)
                                .font(FontId::proportional(12.0))
                                .color(p.text_muted),
                        )
                        .wrap(),
                    );
                });
            } else {
                // Native quota groups (e.g. `Gemini Models`, `Claude and GPT models`)
                for grp in groups {
                    egui::Frame::NONE
                        .fill(code_surface_fill(p))
                        .corner_radius(CornerRadius::same(10))
                        .stroke(Stroke::new(1.0, p.border))
                        .inner_margin(Margin::symmetric(13, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 8.0;

                            // Group title + concise model roster
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(&grp.name)
                                        .font(style::semibold(12.5))
                                        .color(p.text),
                                );
                                if let Some(desc) = &grp.description {
                                    let clean = desc
                                        .strip_prefix("Models within this group:")
                                        .or_else(|| desc.strip_prefix("Models in this group:"))
                                        .map(str::trim)
                                        .unwrap_or(desc.as_str());
                                    if !clean.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(clean)
                                                    .font(FontId::proportional(11.0))
                                                    .color(p.text_faint),
                                            )
                                            .wrap(),
                                        );
                                    }
                                }
                            });

                            for b in &grp.buckets {
                                let expired = b.resets_at_unix.is_some_and(|ts| ts <= now_unix);
                                let rem_frac = if expired { 1.0 } else { b.remaining_fraction.clamp(0.0, 1.0) };
                                let rem_pct = (rem_frac * 100.0).round() as u32;
                                let bar_col = if rem_frac < 0.10 {
                                    p.err
                                } else if rem_frac < 0.30 {
                                    p.warn
                                } else {
                                    p.ok
                                };
                                let pct_col = if rem_frac < 0.10 {
                                    p.err
                                } else if rem_frac < 0.30 {
                                    p.warn
                                } else {
                                    p.text
                                };
                                let short_lbl = b
                                    .name
                                    .strip_suffix(" Remaining")
                                    .or_else(|| b.name.strip_suffix(" remaining"))
                                    .unwrap_or(&b.name);
                                let reset_lbl = format_quota_reset(b.resets_at_unix, now_unix, rem_frac);

                                let row = ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 5.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.label(
                                            RichText::new(short_lbl)
                                                .font(style::medium(12.0))
                                                .color(p.text_muted),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            if !reset_lbl.is_empty() {
                                                ui.label(
                                                    RichText::new(&reset_lbl)
                                                        .font(style::mono(10.5))
                                                        .color(p.text_faint),
                                                );
                                                ui.label(
                                                    RichText::new("·")
                                                        .font(FontId::proportional(10.5))
                                                        .color(p.text_ghost),
                                                );
                                            }
                                            ui.label(
                                                RichText::new("remaining")
                                                    .font(FontId::proportional(10.5))
                                                    .color(p.text_faint),
                                            );
                                            ui.label(
                                                RichText::new(format!("{rem_pct}%"))
                                                    .font(style::mono_semibold(12.0))
                                                    .color(pct_col),
                                            );
                                        });
                                    });

                                    // Sleek 6px rounded remaining quota bar
                                    let (track, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 6.0),
                                        Sense::hover(),
                                    );
                                    let rad = CornerRadius::same(3);
                                    ui.painter().rect_filled(track, rad, p.subtle);
                                    if rem_frac > 0.0 {
                                        let fw = (track.width() * rem_frac).max(6.0);
                                        ui.painter().rect_filled(
                                            Rect::from_min_size(track.min, vec2(fw, track.height())),
                                            rad,
                                            bar_col,
                                        );
                                    }
                                });
                                if let Some(bd) = &b.description {
                                    let _ = row.response.on_hover_text(bd);
                                }
                            }
                        });
                }

                // Active session live SDK context / token strip (when session has turns)
                if let Some(su) = session_usage
                    && su.has_data()
                {
                    let mut parts = Vec::new();
                    if let Some(r) = su.fill_ratio() {
                        parts.push(format!(
                            "Context {:.1}% ({} / {})",
                            r * 100.0,
                            format_tokens(su.used_tokens),
                            format_tokens(su.window_tokens)
                        ));
                    }
                    if su.session_total_tokens > 0 {
                        parts.push(format!("Session {} tok", format_tokens(su.session_total_tokens)));
                    }
                    if let Some(c) = su.session_cost_usd {
                        parts.push(format_cost_usd(c));
                    }
                    if !parts.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(
                                RichText::new("This session")
                                    .font(style::medium(11.0))
                                    .color(p.text_muted),
                            );
                            ui.label(RichText::new("·").color(p.text_ghost));
                            ui.label(
                                RichText::new(parts.join(" · "))
                                    .font(style::mono(10.5))
                                    .color(p.text_faint),
                            );
                        });
                    }
                }

                if let Some(desc) = description {
                    ui.add(
                        egui::Label::new(
                            RichText::new(desc)
                                .font(FontId::proportional(10.5))
                                .color(p.text_ghost),
                        )
                        .wrap(),
                    );
                }
            }
        });

    if dark {
        let r = card_resp.response.rect;
        ui.painter().hline(
            (r.left() + 14.0)..=(r.right() - 14.0),
            r.top() + 1.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
        );
    }
    #[cfg(debug_assertions)]
    crate::devtest::record("chat-usage-card", card_resp.response.rect);

    clicked_refresh
}

fn render_tool_drawer(ui: &mut Ui, call_id: &str, diff: Option<&str>, output: &str, p: &style::Palette, dark: bool) {
    egui::Frame::NONE
        .fill(code_surface_fill(p))
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(d) = diff {
                ScrollArea::horizontal()
                    .id_salt(("chat-tool-diff", call_id))
                    .show(ui, |ui| {
                        let min_w = ui.available_width();
                        for line in d.lines().take(40) {
                            let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                                (style::tint(p.ok, dark), p.ok)
                            } else if line.starts_with('-') && !line.starts_with("---") {
                                (style::tint(p.err, dark), p.err)
                            } else {
                                (Color32::TRANSPARENT, p.text_faint)
                            };
                            let g = ui.painter().layout_no_wrap(line.to_string(), style::mono(11.0), fg);
                            let line_w = (g.size().x + 10.0).max(min_w);
                            let (lr, _) = ui.allocate_exact_size(vec2(line_w, 16.0), Sense::hover());
                            if bg != Color32::TRANSPARENT {
                                ui.painter().rect_filled(lr, 0.0, bg);
                            }
                            ui.painter().galley(pos2(lr.left() + 4.0, lr.center().y - g.size().y * 0.5), g, fg);
                        }
                    });
            } else if !output.is_empty() {
                let snippet: String = output.lines().take(24).collect::<Vec<_>>().join("\n");
                ui.add(
                    egui::Label::new(RichText::new(snippet).font(style::mono(11.0)).color(p.text_muted))
                        .wrap(),
                );
            }
        });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MdTableAlign {
    Left,
    Center,
    Right,
}

fn split_table_cells(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if let Some(rest) = s.strip_suffix('|')
        && !rest.ends_with('\\')
    {
        s = rest;
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
        } else if ch == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<MdTableAlign>> {
    let t = line.trim();
    if !t.contains('-') || (!t.contains('|') && t.chars().any(|c| !matches!(c, '-' | ':' | ' '))) {
        return None;
    }
    let cells = split_table_cells(t);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let c = cell.trim();
        if c.len() < 3 && !c.starts_with('-') && !c.starts_with(":-") {
            return None;
        }
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let core = c.trim_start_matches(':').trim_end_matches(':');
        if core.is_empty() || !core.bytes().all(|b| b == b'-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => MdTableAlign::Center,
            (false, true) => MdTableAlign::Right,
            _ => MdTableAlign::Left,
        });
    }
    Some(aligns)
}

fn split_numbered_list_item(trimmed: &str) -> Option<(&str, &str)> {
    let dot = trimmed.find(". ")?;
    if dot == 0 || dot > 4 {
        return None;
    }
    let num = &trimmed[..dot];
    if !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((num, &trimmed[dot + 2..]))
}

struct MdTable<'a> {
    header: &'a [String],
    aligns: &'a [MdTableAlign],
    rows: &'a [Vec<String>],
    raw_markdown: &'a str,
}

fn render_markdown_table(
    ui: &mut Ui,
    block_key: (u64, usize),
    tbl: &MdTable<'_>,
    p: &style::Palette,
    copied_code_key: &mut Option<(u64, std::time::Instant)>,
    clicked_link_out: &mut Option<String>,
) {
    let MdTable {
        header,
        aligns,
        rows,
        raw_markdown,
    } = *tbl;
    let col_count = header
        .len()
        .max(aligns.len())
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return;
    }

    // Weight each column from natural content length so narrow columns stay snug and wide columns wrap cleanly.
    let mut weights: Vec<f32> = vec![8.0; col_count];
    for (c, h) in header.iter().enumerate() {
        weights[c] = weights[c].max(h.chars().count().clamp(6, 36) as f32);
    }
    for row in rows {
        for (c, cell) in row.iter().enumerate() {
            weights[c] = weights[c].max(cell.chars().count().clamp(6, 48) as f32);
        }
    }
    let avail_w = ui.available_width().clamp(120.0, 2000.0);
    let min_col_w = 88.0_f32;
    let total_w = avail_w.max(col_count as f32 * min_col_w);
    let sum_w: f32 = weights.iter().sum::<f32>().max(1.0);
    let mut col_ws: Vec<f32> = weights
        .iter()
        .map(|w| (total_w * (w / sum_w)).max(min_col_w))
        .collect();
    let cur_sum: f32 = col_ws.iter().sum();
    if cur_sum > 0.0 {
        let scale = total_w / cur_sum;
        for w in &mut col_ws {
            *w *= scale;
        }
    }

    let tbl_hash = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        block_key.hash(&mut h);
        raw_markdown.hash(&mut h);
        h.finish()
    };
    let just_copied = copied_code_key
        .is_some_and(|(k, at)| k == tbl_hash && at.elapsed().as_secs_f32() < 1.6);
    if just_copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }

    let needs_hscroll = total_w > avail_w + 1.0;
    let draw_table = |ui: &mut Ui, link_out: &mut Option<String>| {
        let frame_resp = egui::Frame::new()
            .fill(code_surface_fill(p))
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                ui.set_min_width(total_w);
                ui.set_max_width(total_w);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

                // Header row
                let hdr_resp = egui::Frame::new()
                    .fill(p.hover)
                    .corner_radius(CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 })
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for (c, &w) in col_ws.iter().enumerate() {
                                let align = match aligns.get(c).copied().unwrap_or(MdTableAlign::Left) {
                                    MdTableAlign::Left => Align::Min,
                                    MdTableAlign::Center => Align::Center,
                                    MdTableAlign::Right => Align::Max,
                                };
                                let txt = header.get(c).map(String::as_str).unwrap_or("");
                                ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(align), |ui| {
                                    ui.set_min_width(w);
                                    ui.set_max_width(w);
                                    egui::Frame::new()
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            render_inline_markdown_label(ui, txt, 12.5, true, p, link_out);
                                        });
                                });
                            }
                        });
                    });
                let hdr_r = hdr_resp.response.rect;
                ui.painter().hline(hdr_r.x_range(), hdr_r.bottom(), Stroke::new(1.0, p.border_strong));

                // Body rows
                for (r_idx, row) in rows.iter().enumerate() {
                    let row_fill = if r_idx % 2 == 1 {
                        style::soft(p.hover, 0.35)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let row_resp = egui::Frame::new()
                        .fill(row_fill)
                        .inner_margin(Margin::ZERO)
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                                for (c, &w) in col_ws.iter().enumerate() {
                                    let align = match aligns.get(c).copied().unwrap_or(MdTableAlign::Left) {
                                        MdTableAlign::Left => Align::Min,
                                        MdTableAlign::Center => Align::Center,
                                        MdTableAlign::Right => Align::Max,
                                    };
                                    let txt = row.get(c).map(String::as_str).unwrap_or("");
                                    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(align), |ui| {
                                        ui.set_min_width(w);
                                        ui.set_max_width(w);
                                        egui::Frame::new()
                                            .inner_margin(Margin::symmetric(10, 7))
                                            .show(ui, |ui| {
                                                render_inline_markdown_label(ui, txt, 12.5, false, p, link_out);
                                            });
                                    });
                                }
                            });
                        });
                    if r_idx + 1 < rows.len() {
                        let rr = row_resp.response.rect;
                        ui.painter().hline(rr.x_range(), rr.bottom(), Stroke::new(1.0, p.border));
                    }
                }
            });

        // Subtle column divider hairlines
        let tr = frame_resp.response.rect;
        let mut cx = tr.left();
        for w in col_ws.iter().take(col_count.saturating_sub(1)) {
            cx += *w;
            ui.painter().vline(cx, tr.y_range(), Stroke::new(1.0, style::soft(p.border, 0.6)));
        }
    };

    egui::Frame::NONE
        .fill(code_surface_fill(p))
        .corner_radius(CornerRadius::same(10))
        .stroke(Stroke::new(1.0, p.border))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            // Slim table bar (matching code block framing) so Copy never overlaps header columns
            // and stays visible even when wide tables scroll horizontally.
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let meta = format!("table · {}×{}", col_count, rows.len());
                        ui.label(RichText::new(meta).font(style::mono(10.0)).color(p.text_faint));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (lbl, fg) = if just_copied {
                                ("✓ Copied", p.ok)
                            } else {
                                ("Copy", p.text_faint)
                            };
                            if quiet_text_btn(ui, lbl, fg, p.hover).clicked() {
                                ui.ctx().copy_text(raw_markdown.to_string());
                                *copied_code_key = Some((tbl_hash, std::time::Instant::now()));
                            }
                        });
                    });
                });
            let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, p.border));
            if needs_hscroll {
                ScrollArea::horizontal()
                    .id_salt(("md-tbl-scroll", block_key))
                    .show(ui, |ui| draw_table(ui, clicked_link_out));
            } else {
                draw_table(ui, clicked_link_out);
            }
        });
}

/// Renders clean borderless editorial Markdown: headings (`#`/`##`/`###`), GFM tables, blockquotes,
/// task checkboxes, bullet & numbered lists, horizontal rules, inline bold/italic/strikethrough/code/
/// clickable links, and sleek fenced code blocks with `Copied` confirmation feedback.
fn render_markdown_prose(
    ui: &mut Ui,
    item_id: u64,
    text: &str,
    p: &style::Palette,
    copied_code_key: &mut Option<(u64, std::time::Instant)>,
    clicked_link_out: &mut Option<String>,
) {
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();
    let mut para_buf = String::new();
    let mut block_idx = 0usize;

    let flush_para = |ui: &mut Ui, buf: &mut String, link_out: &mut Option<String>| {
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            render_inline_markdown_label(ui, trimmed, 13.5, false, p, link_out);
        }
        buf.clear();
    };

    let lines: Vec<&str> = text.lines().collect();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 7.0;
        let mut idx = 0usize;
        while idx < lines.len() {
            let line = lines[idx];
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("```") {
                if in_code {
                    render_code_frame(ui, (item_id, block_idx), &code_lang, &code_buf, p, copied_code_key);
                    block_idx += 1;
                    code_lang.clear();
                    code_buf.clear();
                    in_code = false;
                } else {
                    flush_para(ui, &mut para_buf, clicked_link_out);
                    code_lang = rest.trim().to_string();
                    in_code = true;
                }
                idx += 1;
                continue;
            }
            if in_code {
                if !code_buf.is_empty() {
                    code_buf.push('\n');
                }
                code_buf.push_str(line);
                idx += 1;
                continue;
            }
            if trimmed.is_empty() {
                flush_para(ui, &mut para_buf, clicked_link_out);
                idx += 1;
                continue;
            }
            // GFM Markdown Table (`| H1 | H2 |` + `|---|---|` + rows)
            if idx + 1 < lines.len()
                && trimmed.contains('|')
                && let Some(aligns) = parse_table_separator(lines[idx + 1])
            {
                flush_para(ui, &mut para_buf, clicked_link_out);
                let header = split_table_cells(trimmed);
                let mut raw_lines = vec![line, lines[idx + 1]];
                let mut body_rows = Vec::new();
                idx += 2;
                while idx < lines.len() {
                    let row_t = lines[idx].trim();
                    if row_t.is_empty() || !row_t.contains('|') {
                        break;
                    }
                    raw_lines.push(lines[idx]);
                    body_rows.push(split_table_cells(row_t));
                    idx += 1;
                }
                let raw_md = raw_lines.join("\n");
                let tbl = MdTable {
                    header: &header,
                    aligns: &aligns,
                    rows: &body_rows,
                    raw_markdown: &raw_md,
                };
                render_markdown_table(
                    ui,
                    (item_id, block_idx),
                    &tbl,
                    p,
                    copied_code_key,
                    clicked_link_out,
                );
                block_idx += 1;
                continue;
            }
            if trimmed == "---" || trimmed == "***" || trimmed == "___" {
                flush_para(ui, &mut para_buf, clicked_link_out);
                let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                ui.painter().hline(hr.x_range(), hr.center().y, Stroke::new(1.0, p.border));
                idx += 1;
                continue;
            }
            // Blockquote (`> ...`)
            if trimmed.starts_with('>') {
                flush_para(ui, &mut para_buf, clicked_link_out);
                let mut quote_lines = Vec::new();
                while idx < lines.len() {
                    let qt = lines[idx].trim_start();
                    if let Some(rest) = qt.strip_prefix("> ").or_else(|| qt.strip_prefix('>')) {
                        quote_lines.push(rest);
                        idx += 1;
                    } else {
                        break;
                    }
                }
                let quote_txt = quote_lines.join("\n");
                let resp = egui::Frame::new()
                    .inner_margin(Margin { left: 12, right: 4, top: 2, bottom: 2 })
                    .show(ui, |ui| {
                        render_inline_markdown_label(ui, quote_txt.trim(), 13.0, false, p, clicked_link_out);
                    });
                let qr = resp.response.rect;
                ui.painter().vline(qr.left() + 2.0, qr.y_range(), Stroke::new(2.5, p.border_strong));
                continue;
            }
            if let Some(h) = trimmed
                .strip_prefix("#### ")
                .map(|s| (13.5, s))
                .or_else(|| trimmed.strip_prefix("### ").map(|s| (14.0, s)))
                .or_else(|| trimmed.strip_prefix("## ").map(|s| (15.0, s)))
                .or_else(|| trimmed.strip_prefix("# ").map(|s| (16.5, s)))
            {
                flush_para(ui, &mut para_buf, clicked_link_out);
                ui.add_space(2.0);
                render_inline_markdown_label(ui, h.1.trim(), h.0, true, p, clicked_link_out);
                idx += 1;
                continue;
            }
            // Task checkbox (`- [x] ...` / `- [ ] ...`)
            if let Some((checked, item)) = trimmed
                .strip_prefix("- [x] ")
                .or_else(|| trimmed.strip_prefix("- [X] "))
                .or_else(|| trimmed.strip_prefix("* [x] "))
                .map(|s| (true, s))
                .or_else(|| {
                    trimmed
                        .strip_prefix("- [ ] ")
                        .or_else(|| trimmed.strip_prefix("* [ ] "))
                        .map(|s| (false, s))
                })
            {
                flush_para(ui, &mut para_buf, clicked_link_out);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(if checked { icons::CHECK_CIRCLE } else { icons::CIRCLE })
                            .font(style::icon_font(13.0))
                            .color(if checked { p.ok } else { p.text_faint }),
                    );
                    render_inline_markdown_label(ui, item, 13.5, false, p, clicked_link_out);
                });
                idx += 1;
                continue;
            }
            // Bullet list (`- ` or `* `)
            if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                flush_para(ui, &mut para_buf, clicked_link_out);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.add_space(4.0);
                    ui.label(RichText::new("•").font(FontId::proportional(13.5)).color(p.text_faint));
                    render_inline_markdown_label(ui, item, 13.5, false, p, clicked_link_out);
                });
                idx += 1;
                continue;
            }
            // Numbered list (`1. `, `2. `, ...)
            if let Some((num, item)) = split_numbered_list_item(trimmed) {
                flush_para(ui, &mut para_buf, clicked_link_out);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("{num}."))
                            .font(style::mono(12.0))
                            .color(p.text_faint),
                    );
                    render_inline_markdown_label(ui, item, 13.5, false, p, clicked_link_out);
                });
                idx += 1;
                continue;
            }
            if !para_buf.is_empty() {
                para_buf.push('\n');
            }
            para_buf.push_str(line);
            idx += 1;
        }
        if in_code && !code_buf.is_empty() {
            render_code_frame(ui, (item_id, block_idx), &code_lang, &code_buf, p, copied_code_key);
        } else {
            flush_para(ui, &mut para_buf, clicked_link_out);
        }
    });
}

struct InlineLinkSpan {
    char_start: usize,
    char_end: usize,
    url: String,
}

/// Computes per-row bounding boxes for characters `start..end` inside a laid-out `Galley`
/// in pure `O(rows)` time (walking `galley.rows` once instead of calling `pos_from_cursor`
/// twice per character).
fn inline_char_boxes(galley: &egui::Galley, start: usize, end: usize) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    if start >= end {
        return out;
    }
    let mut row_char_start = 0usize;
    for row in &galley.rows {
        let count_excl = row.char_count_excluding_newline().0;
        let count_incl = row.char_count_including_newline().0;
        if row_char_start >= end {
            break;
        }
        let row_vis_end = row_char_start + count_excl;
        if row_vis_end > start {
            let col_a = start.saturating_sub(row_char_start).min(count_excl);
            let col_b = end.saturating_sub(row_char_start).min(count_excl);
            if col_b > col_a {
                let x0 = row.pos.x + row.x_offset(egui::text::CharIndex(col_a));
                let x1 = row.pos.x + row.x_offset(egui::text::CharIndex(col_b));
                if x1 > x0 {
                    let rr = row.rect();
                    out.push(Rect::from_min_max(pos2(x0, rr.min.y), pos2(x1, rr.max.y)));
                }
            }
        }
        row_char_start += count_incl;
    }
    out
}

fn render_inline_markdown_label(
    ui: &mut Ui,
    text: &str,
    size: f32,
    heading: bool,
    p: &style::Palette,
    clicked_link_out: &mut Option<String>,
) {
    let (mut job, links, code_spans) = layout_inline_markdown(text, size, heading, p);
    if links.is_empty() && code_spans.is_empty() {
        ui.add(egui::Label::new(job).wrap().selectable(true));
        return;
    }
    let avail_w = ui.available_width().max(40.0);
    job.wrap.max_width = avail_w;
    job.halign = ui.layout().horizontal_placement();
    let galley = ui.painter().layout_job(job);
    // Reserve a painter slot behind the selectable text label for rounded inline-code pills.
    let bg_slot = (!code_spans.is_empty()).then(|| ui.painter().add(egui::Shape::Noop));
    let resp = ui.add(egui::Label::new(std::sync::Arc::clone(&galley)).selectable(true));

    if let Some(slot) = bg_slot
        && ui.is_rect_visible(resp.rect)
    {
        let dark = p.is_dark();
        let pill_fill = if dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 16)
        } else {
            Color32::from_rgba_unmultiplied(20, 22, 26, 13)
        };
        let pill_stroke = Stroke::new(1.0, style::soft(p.border, if dark { 0.88 } else { 0.78 }));
        let mut shapes: Vec<egui::Shape> = Vec::with_capacity(code_spans.len() * 2);
        let origin = resp.rect.min.to_vec2();
        let max_right = resp.rect.right() + 2.0;
        for &(cs, ce) in &code_spans {
            for raw_box in inline_char_boxes(&galley, cs, ce) {
                let shifted = raw_box.translate(origin);
                // Hug the actual glyph box symmetrically instead of stretching down across full line_height leading.
                let top = shifted.top() + 1.0;
                let bottom = (shifted.top() + size * 1.24).min(shifted.bottom() - 1.0).max(top + size);
                let pill_r = Rect::from_min_max(
                    pos2((shifted.left() - 3.5).max(resp.rect.left() - 3.5), top),
                    pos2((shifted.right() + 3.5).min(max_right), bottom),
                );
                shapes.push(egui::Shape::rect_filled(pill_r, CornerRadius::same(5), pill_fill));
                shapes.push(egui::Shape::rect_stroke(
                    pill_r,
                    CornerRadius::same(5),
                    pill_stroke,
                    StrokeKind::Inside,
                ));
            }
        }
        if !shapes.is_empty() {
            ui.painter().set(slot, egui::Shape::Vec(shapes));
        }
    }

    if !links.is_empty()
        && resp.hovered()
        && let Some(pointer) = ui.input(|i| i.pointer.hover_pos())
        && resp.rect.contains(pointer)
        && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
    {
        let rel = pointer - resp.rect.min;
        let cur = galley.cursor_from_pos(rel);
        let cidx = cur.index;
        if let Some(hit) = links
            .iter()
            .find(|l| cidx >= egui::text::CharIndex(l.char_start) && cidx < egui::text::CharIndex(l.char_end))
        {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if resp.clicked() && !resp.dragged() {
                *clicked_link_out = Some(hit.url.clone());
            }
        }
    }
}

/// Single-pass `O(L)` inline Markdown token scanner returning `(start, kind, aux1, aux2)`:
/// - `kind == 0`: backtick `` ` ``
/// - `kind == 1`: bold `**`
/// - `kind == 2`: link `[label](url)` with `aux1 = close_bracket`, `aux2 = close_paren`
/// - `kind == 3`: strikethrough `~~`
/// - `kind == 4`: italic `*...*` with `aux1 = close_star`
fn next_inline_token(s: &str) -> Option<(usize, u8, usize, usize)> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b'`' => return Some((i, 0, 0, 0)),
            b'*' => {
                if i + 1 < len && bytes[i + 1] == b'*' {
                    return Some((i, 1, 0, 0));
                }
                if i + 1 < len && !bytes[i + 1].is_ascii_whitespace() {
                    let mut j = i + 1;
                    while j < len {
                        if bytes[j] == b'\n' {
                            break;
                        }
                        if bytes[j] == b'*' && (j + 1 >= len || bytes[j + 1] != b'*') {
                            if j > i + 1 && !bytes[j - 1].is_ascii_whitespace() {
                                return Some((i, 4, j, 0));
                            }
                            break;
                        }
                        j += 1;
                    }
                }
            }
            b'~' => {
                if i + 1 < len && bytes[i + 1] == b'~' {
                    return Some((i, 3, 0, 0));
                }
            }
            b'[' => {
                let mut j = i + 1;
                while j < len {
                    match bytes[j] {
                        b'\n' | b'[' => break,
                        b']' => {
                            if j > i + 1 && j + 1 < len && bytes[j + 1] == b'(' {
                                let url_start = j + 2;
                                let mut k = url_start;
                                while k < len {
                                    match bytes[k] {
                                        b'\n' => break,
                                        b')' => {
                                            if k > url_start {
                                                return Some((i, 2, j, k));
                                            }
                                            break;
                                        }
                                        _ => k += 1,
                                    }
                                }
                            }
                            break;
                        }
                        _ => j += 1,
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn layout_inline_markdown(
    text: &str,
    size: f32,
    heading: bool,
    p: &style::Palette,
) -> (egui::text::LayoutJob, Vec<InlineLinkSpan>, Vec<(usize, usize)>) {
    let mut job = egui::text::LayoutJob::default();
    let mut links = Vec::new();
    let mut code_spans = Vec::new();
    let mut char_cursor = 0usize;
    let mut pending_space = 0.0_f32;
    let lh = Some(size * 1.6);
    let base_fmt = egui::TextFormat {
        font_id: if heading { style::semibold(size) } else { FontId::proportional(size) },
        color: p.text,
        line_height: lh,
        ..Default::default()
    };
    let bold_fmt = egui::TextFormat {
        font_id: style::semibold(size),
        color: p.text,
        line_height: lh,
        ..Default::default()
    };
    let italic_fmt = egui::TextFormat {
        font_id: FontId::proportional(size),
        color: p.text,
        italics: true,
        line_height: lh,
        ..Default::default()
    };
    let strike_fmt = egui::TextFormat {
        font_id: FontId::proportional(size),
        color: p.text_muted,
        strikethrough: Stroke::new(1.0, p.text_muted),
        line_height: lh,
        ..Default::default()
    };
    let code_fmt = egui::TextFormat {
        font_id: style::mono((size - 1.5).max(11.0)),
        color: p.text,
        background: Color32::TRANSPARENT,
        line_height: lh,
        ..Default::default()
    };
    let link_fmt = egui::TextFormat {
        font_id: style::medium(size),
        color: p.accent_text,
        line_height: lh,
        ..Default::default()
    };

    let push_seg = |job: &mut egui::text::LayoutJob,
                    cursor: &mut usize,
                    pending_sp: &mut f32,
                    s: &str,
                    extra_lead: f32,
                    fmt: egui::TextFormat|
     -> (usize, usize) {
        let start = *cursor;
        let lead = (*pending_sp).max(extra_lead);
        *pending_sp = 0.0;
        job.append(s, lead, fmt);
        *cursor += s.chars().count();
        (start, *cursor)
    };

    let mut rest = text;
    while !rest.is_empty() {
        match next_inline_token(rest) {
            Some((b, 0, _, _)) => {
                if b > 0 {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, &rest[..b], 0.0, base_fmt.clone());
                }
                let after = &rest[b + 1..];
                if let Some(end) = after.find('`') {
                    let span = &after[..end];
                    if !span.is_empty() {
                        let lead = if char_cursor == 0 { 3.5 } else { 4.0 };
                        let (cs, ce) = push_seg(
                            &mut job,
                            &mut char_cursor,
                            &mut pending_space,
                            span,
                            lead,
                            code_fmt.clone(),
                        );
                        code_spans.push((cs, ce));
                        pending_space = 4.0;
                    }
                    rest = &after[end + 1..];
                } else {
                    // Unmatched backtick: emit literally and continue formatting the rest.
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, "`", 0.0, base_fmt.clone());
                    rest = after;
                }
            }
            Some((s, 1, _, _)) => {
                if s > 0 {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, &rest[..s], 0.0, base_fmt.clone());
                }
                let after = &rest[s + 2..];
                if let Some(end) = after.find("**") {
                    let inner = &after[..end];
                    // Render nested `code` spans cleanly inside **bold** instead of literal backticks.
                    let mut sub = inner;
                    while let Some(cb) = sub.find('`') {
                        if cb > 0 {
                            push_seg(&mut job, &mut char_cursor, &mut pending_space, &sub[..cb], 0.0, bold_fmt.clone());
                        }
                        let c_after = &sub[cb + 1..];
                        if let Some(ce) = c_after.find('`') {
                            let span = &c_after[..ce];
                            if !span.is_empty() {
                                let mut bold_code = code_fmt.clone();
                                bold_code.font_id = style::mono_semibold((size - 1.5).max(11.0));
                                let lead = if char_cursor == 0 { 3.5 } else { 4.0 };
                                let (cs, ce_i) = push_seg(
                                    &mut job,
                                    &mut char_cursor,
                                    &mut pending_space,
                                    span,
                                    lead,
                                    bold_code,
                                );
                                code_spans.push((cs, ce_i));
                                pending_space = 4.0;
                            }
                            sub = &c_after[ce + 1..];
                        } else {
                            push_seg(&mut job, &mut char_cursor, &mut pending_space, "`", 0.0, bold_fmt.clone());
                            sub = c_after;
                        }
                    }
                    if !sub.is_empty() {
                        push_seg(&mut job, &mut char_cursor, &mut pending_space, sub, 0.0, bold_fmt.clone());
                    }
                    rest = &after[end + 2..];
                } else {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, "**", 0.0, base_fmt.clone());
                    rest = after;
                }
            }
            Some((l, 2, label_end, close_paren)) => {
                if l > 0 {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, &rest[..l], 0.0, base_fmt.clone());
                }
                let raw_label = &rest[l + 1..label_end];
                let url = &rest[label_end + 2..close_paren];
                let (cs, ce) = if let Some(inner_code) = raw_label
                    .strip_prefix('`')
                    .and_then(|s| s.strip_suffix('`'))
                    .filter(|s| !s.is_empty() && !s.contains('`'))
                {
                    let mut link_code = code_fmt.clone();
                    link_code.color = p.accent_text;
                    let lead = if char_cursor == 0 { 3.5 } else { 4.0 };
                    let range = push_seg(
                        &mut job,
                        &mut char_cursor,
                        &mut pending_space,
                        inner_code,
                        lead,
                        link_code,
                    );
                    code_spans.push(range);
                    pending_space = 4.0;
                    range
                } else {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, raw_label, 0.0, link_fmt.clone())
                };
                links.push(InlineLinkSpan {
                    char_start: cs,
                    char_end: ce,
                    url: url.to_string(),
                });
                rest = &rest[close_paren + 1..];
            }
            Some((s, 3, _, _)) => {
                if s > 0 {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, &rest[..s], 0.0, base_fmt.clone());
                }
                let after = &rest[s + 2..];
                if let Some(end) = after.find("~~") {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, &after[..end], 0.0, strike_fmt.clone());
                    rest = &after[end + 2..];
                } else {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, "~~", 0.0, base_fmt.clone());
                    rest = after;
                }
            }
            Some((s, 4, end, _)) => {
                if s > 0 {
                    push_seg(&mut job, &mut char_cursor, &mut pending_space, &rest[..s], 0.0, base_fmt.clone());
                }
                push_seg(&mut job, &mut char_cursor, &mut pending_space, &rest[s + 1..end], 0.0, italic_fmt.clone());
                rest = &rest[end + 1..];
            }
            _ => {
                push_seg(&mut job, &mut char_cursor, &mut pending_space, rest, 0.0, base_fmt.clone());
                break;
            }
        }
    }
    (job, links, code_spans)
}

fn fnv1a_64(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn render_code_frame(
    ui: &mut Ui,
    block_key: (u64, usize),
    lang: &str,
    code: &str,
    p: &style::Palette,
    copied_code_key: &mut Option<(u64, std::time::Instant)>,
) {
    let key = fnv1a_64(code)
        ^ block_key.0.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (block_key.1 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let just_copied = copied_code_key
        .is_some_and(|(k, at)| k == key && at.elapsed().as_secs_f32() < 1.6);
    if just_copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    egui::Frame::NONE
        .fill(code_surface_fill(p))
        .corner_radius(CornerRadius::same(10))
        .stroke(Stroke::new(1.0, p.border))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(12, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let hdr = if lang.is_empty() { "code" } else { lang };
                        ui.label(RichText::new(hdr).font(style::mono(10.5)).color(p.text_faint));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (lbl, fg) = if just_copied {
                                ("✓ Copied", p.ok)
                            } else {
                                ("Copy", p.text_faint)
                            };
                            if quiet_text_btn(ui, lbl, fg, p.hover).clicked() {
                                ui.ctx().copy_text(code.to_string());
                                *copied_code_key = Some((key, std::time::Instant::now()));
                            }
                        });
                    });
                });
            let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, p.border));
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ScrollArea::horizontal()
                        .id_salt(("chat-code-scroll", block_key))
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(code).font(style::mono(12.0)).color(p.text))
                                    .selectable(true),
                            );
                        });
                });
        });
}

/// Paints a textured image with smooth GPU-clipped rounded corners.
fn paint_rounded_image(
    painter: &egui::Painter,
    rect: Rect,
    tid: egui::TextureId,
    radius: CornerRadius,
) {
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.add(egui::epaint::RectShape::filled(rect, radius, Color32::WHITE).with_texture(tid, uv));
}

fn format_model_trigger_tooltip(
    model: &str,
    profile_id: Option<&str>,
    identity: Option<&str>,
    plan: Option<&str>,
    status_detail: Option<&str>,
) -> String {
    let mut parts = vec![model.to_string()];
    if let Some(pid) = profile_id {
        let mut meta = Vec::new();
        if let Some(id) = identity.filter(|s| !s.trim().is_empty()) {
            meta.push(id.trim());
        }
        if let Some(pl) = plan.filter(|s| !s.trim().is_empty()) {
            meta.push(pl.trim());
        }
        if meta.is_empty() {
            parts.push(pid.to_string());
        } else {
            parts.push(format!("{pid} ({})", meta.join(" · ")));
        }
    }
    if let Some(st) = status_detail.filter(|s| !s.trim().is_empty()) {
        parts.push(st.trim().to_string());
    }
    parts.join(" · ")
}

fn paint_model_trigger(
    ui: &mut Ui,
    agent: AgentKind,
    model_label: &str,
    profile_tag: Option<&str>,
    open: bool,
    max_width: f32,
    p: &style::Palette,
) -> egui::Response {
    let fg = if open { p.text } else { p.text_muted };
    let base_chrome_w = 6.0 + 13.0 + 4.5 + 4.5 + 10.0 + 5.0;
    // Drop optional `· profile` suffix cleanly whenever horizontal room is tight so the model
    // name never gets crushed and text NEVER overflows into adjacent triggers!
    let g_prof = profile_tag.and_then(|t| {
        let g = ui.painter().layout_no_wrap(format!("· {t}"), style::mono(10.5), p.text_faint);
        (max_width >= base_chrome_w + 4.0 + g.size().x + 48.0).then_some(g)
    });
    let chrome_w = base_chrome_w + g_prof.as_ref().map_or(0.0, |g| 4.0 + g.size().x);
    let max_lbl_w = (max_width - chrome_w).max(20.0);
    let mut lbl_job = egui::text::LayoutJob::simple_singleline(model_label.to_string(), style::medium(12.0), fg);
    lbl_job.wrap = egui::text::TextWrapping::truncate_at_width(max_lbl_w);
    let g_lbl = ui.painter().layout_job(lbl_job);
    let w = (chrome_w + g_lbl.size().x).min(max_width).max(36.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if open || resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), p.hover);
    }
    let mut x = rect.left() + 6.0;
    let cy = rect.center().y;
    let logo_r = Rect::from_center_size(pos2(x + 6.5, cy), vec2(13.0, 13.0));
    if !agent_logo::paint(&painter, logo_r, agent, p.text, false) {
        painter.text(logo_r.center(), Align2::CENTER_CENTER, agent.mark(), style::mono(9.5), fg);
    }
    x += 13.0 + 4.5;
    let lw = g_lbl.size().x;
    painter.galley(pos2(x, cy - g_lbl.size().y * 0.5), g_lbl, fg);
    x += lw;
    if let Some(gp) = g_prof {
        x += 4.0;
        let pw = gp.size().x;
        painter.galley(pos2(x, cy - gp.size().y * 0.5), gp, p.text_faint);
        x += pw;
    }
    let caret_x = (x + 8.0).min(rect.right() - 7.0);
    painter.text(
        pos2(caret_x, cy),
        Align2::CENTER_CENTER,
        if open { icons::CARET_UP } else { icons::CARET_DOWN },
        style::icon_font(10.0),
        p.text_faint,
    );
    resp
}

fn paint_effort_bars(
    painter: &egui::Painter,
    origin_bottom_left: egui::Pos2,
    level: u8,
    total_bars: u8,
    width_and_gap: egui::Vec2,
    active_col: Color32,
    inactive_col: Color32,
) {
    let step = width_and_gap.x + width_and_gap.y;
    let n = total_bars.clamp(1, 5) as usize;
    let heights_5 = [4.0f32, 6.0, 8.0, 10.0, 12.2];
    let heights_4 = [4.5f32, 7.0, 9.5, 12.0];
    for idx in 0..n {
        let h = if n == 5 { heights_5[idx] } else { heights_4[idx] };
        let active = (idx as u8) < level;
        let x0 = origin_bottom_left.x + idx as f32 * step;
        let bar = Rect::from_min_max(
            pos2(x0, origin_bottom_left.y - h),
            pos2(x0 + width_and_gap.x, origin_bottom_left.y),
        );
        painter.rect_filled(bar, CornerRadius::same(1), if active { active_col } else { inactive_col });
    }
}

fn paint_effort_trigger(
    ui: &mut Ui,
    level: u8,
    total_bars: u8,
    label: &str,
    bars_only: bool,
    open: bool,
    p: &style::Palette,
) -> egui::Response {
    let fg = if open { p.text } else { p.text_muted };
    let bars_w = if total_bars >= 5 { 16.5 } else { 14.0 };
    let g = (!bars_only).then(|| ui.painter().layout_no_wrap(label.to_string(), style::medium(12.0), fg));
    let w = if let Some(ref g) = g {
        6.0 + bars_w + 5.0 + g.size().x + 6.0
    } else {
        5.0 + bars_w + 5.0
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if open || resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), p.hover);
    }
    let bx0 = rect.left() + if bars_only { 5.0 } else { 6.0 };
    let by_bot = rect.center().y + 5.0;
    let bar_spec = if total_bars >= 5 { vec2(1.8, 1.6) } else { vec2(2.0, 1.7) };
    paint_effort_bars(
        &painter,
        pos2(bx0, by_bot),
        level,
        total_bars,
        bar_spec,
        if open || resp.hovered() { p.text } else { p.text_muted },
        p.text_ghost,
    );
    if let Some(g) = g {
        painter.galley(pos2(bx0 + bars_w + 5.0, rect.center().y - g.size().y * 0.5), g, fg);
    }
    resp
}

fn paint_mode_trigger(
    ui: &mut Ui,
    dot_col: Color32,
    label: &str,
    max_width: f32,
    open: bool,
    p: &style::Palette,
) -> egui::Response {
    let fg = if open { p.text } else { p.text_muted };
    let max_lbl_w = (max_width - 22.0).max(16.0);
    let mut job = egui::text::LayoutJob::simple_singleline(truncate_line(label, 18), style::medium(12.0), fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_lbl_w);
    let g = ui.painter().layout_job(job);
    let w = (6.0 + 5.0 + 5.0 + g.size().x + 6.0).min(max_width).max(28.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if open || resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), p.hover);
    }
    painter.circle_filled(pos2(rect.left() + 8.5, rect.center().y), 2.5, dot_col);
    painter.galley(pos2(rect.left() + 16.0, rect.center().y - g.size().y * 0.5), g, fg);
    resp
}

/// Paints an optically centered crisp geometric upward arrow (rounded caps, zero font-baseline drift).
fn paint_up_arrow_vector(painter: &egui::Painter, center: egui::Pos2, col: Color32, stroke_w: f32) {
    let cx = center.x;
    let cy = center.y;
    let tip = pos2(cx, cy - 4.7);
    let left = pos2(cx - 4.3, cy - 0.3);
    let right = pos2(cx + 4.3, cy - 0.3);
    let bot = pos2(cx, cy + 4.8);
    let stroke = Stroke::new(stroke_w, col);
    painter.line_segment([pos2(cx, cy - 3.9), bot], stroke);
    painter.line_segment([left, tip], stroke);
    painter.line_segment([right, tip], stroke);
    let cap_r = stroke_w * 0.48;
    for pt in [tip, left, right, bot] {
        painter.circle_filled(pt, cap_r, col);
    }
}

fn paint_send_circle(
    ui: &mut Ui,
    running: bool,
    has_text: bool,
    p: &style::Palette,
    dark: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let hovered = resp.hovered();
    if (running || has_text) && hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let c = rect.center();
    let r = 14.5;
    let painter = ui.painter();

    if running {
        let fill = if hovered { style::tint(p.err, dark) } else { p.subtle };
        let ring = if hovered { style::soft(p.err, 0.55) } else { p.border_strong };
        let fg = if hovered { p.err } else { p.text };
        painter.circle_filled(c, r, fill);
        painter.circle_stroke(c, r, Stroke::new(1.0, ring));
        let sq = Rect::from_center_size(c, vec2(8.5, 8.5));
        painter.rect_filled(sq, CornerRadius::same(2), fg);
    } else if has_text {
        // Tactile high-contrast modern send button with soft depth & crisp geometric arrow.
        painter.circle_filled(
            pos2(c.x, c.y + 1.2),
            r,
            Color32::from_black_alpha(if dark { 64 } else { 22 }),
        );
        let fill = if dark {
            if hovered { Color32::WHITE } else { Color32::from_rgb(0xF1, 0xF2, 0xF5) }
        } else if hovered {
            Color32::from_rgb(0x10, 0x11, 0x14)
        } else {
            Color32::from_rgb(0x1C, 0x1E, 0x22)
        };
        let fg = if dark {
            Color32::from_rgb(0x11, 0x12, 0x15)
        } else {
            Color32::WHITE
        };
        painter.circle_filled(c, r, fill);
        if dark {
            painter.circle_stroke(
                c,
                r - 0.5,
                Stroke::new(0.8, Color32::from_rgba_unmultiplied(255, 255, 255, 65)),
            );
        }
        paint_up_arrow_vector(painter, c, fg, 1.95);
    } else {
        // Refined quiet idle circle: translucent glass + hairline ring + optically centered arrow.
        let fill = if dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 20 } else { 11 })
        } else {
            Color32::from_rgba_unmultiplied(24, 25, 28, if hovered { 18 } else { 10 })
        };
        let ring = if dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 42 } else { 26 })
        } else {
            p.border_strong
        };
        let fg = if hovered { p.text_muted } else { p.text_faint };
        painter.circle_filled(c, r, fill);
        painter.circle_stroke(c, r, Stroke::new(1.0, ring));
        paint_up_arrow_vector(painter, c, fg, 1.65);
    }
    resp
}

/// Paints a crisp 14×14 circular progress ring + percentage/token readout fed live from the agent SDK.
fn paint_context_usage_ring(
    ui: &mut Ui,
    usage: &ContextUsage,
    agent: AgentKind,
    protocol: &str,
    p: &style::Palette,
) -> egui::Response {
    let ratio = usage.fill_ratio();
    let label = if let Some(r) = ratio {
        let pct = r * 100.0;
        if pct < 10.0 {
            format!("{pct:.1}%")
        } else {
            format!("{pct:.0}%")
        }
    } else {
        format_tokens(usage.used_tokens.max(usage.session_total_tokens))
    };

    let arc_col = match ratio {
        Some(r) if r >= 0.90 => p.err,
        Some(r) if r >= 0.72 => p.warn,
        _ => p.text_muted,
    };
    let g = ui.painter().layout_no_wrap(label, style::mono(10.5), p.text_faint);
    let w = 7.0 + 13.0 + 5.5 + g.size().x + 7.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(7), p.hover);
    }

    let c = pos2(rect.left() + 7.0 + 6.5, rect.center().y);
    let radius = 5.5;
    ui.painter().circle_stroke(c, radius, Stroke::new(1.6, p.border_strong));

    let sweep = ratio.unwrap_or(0.25).clamp(0.03, 1.0);
    let segs = ((sweep * 28.0).ceil() as usize).max(4);
    let start_ang = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<egui::Pos2> = (0..=segs)
        .map(|k| {
            let a = start_ang + sweep * std::f32::consts::TAU * (k as f32 / segs as f32);
            pos2(c.x + a.cos() * radius, c.y + a.sin() * radius)
        })
        .collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.8, arc_col)));

    let fg = if resp.hovered() { p.text } else { p.text_faint };
    let g_draw = ui.painter().layout_no_wrap(g.text().to_string(), style::mono(10.5), fg);
    ui.painter().galley(
        pos2(rect.left() + 7.0 + 13.0 + 5.5, rect.center().y - g_draw.size().y * 0.5),
        g_draw,
        fg,
    );

    let mut tip_lines = Vec::new();
    if usage.window_tokens > 0 {
        let pct = usage.fill_ratio().unwrap_or(0.0) * 100.0;
        tip_lines.push(format!(
            "Context window: {} / {} ({:.1}%)",
            format_tokens(usage.used_tokens),
            format_tokens(usage.window_tokens),
            pct
        ));
    } else if usage.used_tokens > 0 {
        tip_lines.push(format!("Active context: {} tokens", format_tokens(usage.used_tokens)));
    }
    if usage.session_total_tokens > 0 {
        tip_lines.push(format!(
            "Session total: {} tokens",
            format_tokens(usage.session_total_tokens)
        ));
    }
    if usage.session_input_tokens > 0 || usage.session_output_tokens > 0 {
        let mut parts = vec![format!("In {}", format_tokens(usage.session_input_tokens))];
        if usage.session_cached_tokens > 0 {
            parts.push(format!("Cached {}", format_tokens(usage.session_cached_tokens)));
        }
        parts.push(format!("Out {}", format_tokens(usage.session_output_tokens)));
        tip_lines.push(parts.join(" · "));
    }
    if let Some(cost) = usage.session_cost_usd {
        tip_lines.push(format!("Session cost: {}", format_cost_usd(cost)));
    }
    tip_lines.push(format!("Live via {} ({protocol})", agent.label()));
    resp.on_hover_text(tip_lines.join("\n"))
}

/// Editorial turn footer: `[Logo] Model · Effort · 3.9s · 15.9k tok` + rich SDK hover tooltip + Retry & Copy buttons.
#[allow(clippy::too_many_arguments)]
fn render_turn_footer(
    ui: &mut Ui,
    agent: AgentKind,
    fallback_model: &str,
    fallback_effort: Option<&str>,
    metrics: Option<&TurnMetrics>,
    protocol: &str,
    just_copied: bool,
    show_retry: bool,
    p: &style::Palette,
) -> (bool, bool) {
    let model_lbl = metrics
        .and_then(|m| m.model_label.as_deref())
        .unwrap_or(fallback_model);
    let effort_lbl = metrics
        .and_then(|m| m.effort.as_deref())
        .or(fallback_effort)
        .map(effort_full_label);
    let dur_str = metrics.and_then(|m| m.duration_ms).map(format_duration_ms);
    let tok_str = metrics
        .filter(|m| m.total_tokens > 0)
        .map(|m| format!("{} tok", format_tokens(m.total_tokens)));
    let cost_str = metrics.and_then(|m| m.cost_usd).map(format_cost_usd);

    let mut copied_click = false;
    let mut retry_click = false;
    let row_w = ui.available_width().max(120.0);
    let _row = ui.allocate_ui_with_layout(vec2(row_w, 20.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(row_w);
        ui.set_max_width(row_w);
        ui.spacing_mut().item_spacing.x = 6.0;
        let right_actions_w = if show_retry { 118.0 } else { 62.0 };
        let mut left_budget = (row_w - right_actions_w - 14.0).max(40.0);
        let cost_w = cost_str.as_ref().map_or(0.0, |c| 16.0 + c.len() as f32 * 6.5);
        let tok_w = tok_str.as_ref().map_or(0.0, |t| 16.0 + t.len() as f32 * 6.5);
        let dur_w = dur_str.as_ref().map_or(0.0, |d| 28.0 + d.len() as f32 * 6.5);
        let eff_w = effort_lbl.map_or(0.0, |e| 16.0 + e.len() as f32 * 6.2);
        let min_model_w = 56.0_f32;
        let show_eff = effort_lbl.is_some() && left_budget >= min_model_w + eff_w + 18.0;
        if show_eff {
            left_budget -= eff_w;
        }
        let show_dur = dur_str.is_some() && left_budget >= min_model_w + dur_w + 18.0;
        if show_dur {
            left_budget -= dur_w;
        }
        let show_tok = tok_str.is_some() && left_budget >= min_model_w + tok_w + 18.0;
        if show_tok {
            left_budget -= tok_w;
        }
        let show_cost = cost_str.is_some() && left_budget >= min_model_w + cost_w + 18.0;
        if show_cost {
            left_budget -= cost_w;
        }
        let short_model = model_lbl.strip_prefix("OpenCode/").unwrap_or(model_lbl);
        let max_model_w = (left_budget - 18.0).clamp(36.0, 260.0);

        // Left metadata cluster with lazy detailed SDK breakdown tooltip on hover
        let meta_resp = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let lr = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover()).0;
                if !agent_logo::paint(ui.painter(), lr, agent, p.text_faint, true) {
                    ui.painter().text(
                        lr.center(),
                        Align2::CENTER_CENTER,
                        agent.mark(),
                        style::mono(9.0),
                        p.text_faint,
                    );
                }
                let mut ml_job = egui::text::LayoutJob::simple_singleline(
                    short_model.to_string(),
                    style::medium(11.0),
                    p.text_muted,
                );
                ml_job.wrap = egui::text::TextWrapping::truncate_at_width(max_model_w);
                ui.label(ml_job);
                if show_eff && let Some(eff) = effort_lbl {
                    ui.label(RichText::new("·").font(FontId::proportional(11.0)).color(p.text_ghost));
                    ui.label(RichText::new(eff).font(FontId::proportional(11.0)).color(p.text_faint));
                }
                if show_dur && let Some(dur) = &dur_str {
                    ui.label(RichText::new("·").font(FontId::proportional(11.0)).color(p.text_ghost));
                    ui.label(
                        RichText::new(icons::CLOCK)
                            .font(style::icon_font(10.5))
                            .color(p.text_faint),
                    );
                    ui.label(RichText::new(dur).font(style::mono(10.5)).color(p.text_faint));
                }
                if show_tok && let Some(tok) = &tok_str {
                    ui.label(RichText::new("·").font(FontId::proportional(11.0)).color(p.text_ghost));
                    ui.label(RichText::new(tok).font(style::mono(10.5)).color(p.text_faint));
                }
                if show_cost && let Some(cost) = &cost_str {
                    ui.label(RichText::new("·").font(FontId::proportional(11.0)).color(p.text_ghost));
                    ui.label(RichText::new(cost).font(style::mono(10.5)).color(p.text_faint));
                }
            })
            .response;

        if meta_resp.hovered() {
            meta_resp.on_hover_ui(|ui| {
                ui.label(format!(
                    "{} · {model_lbl}{}",
                    agent.label(),
                    effort_lbl.map(|e| format!(" ({e})")).unwrap_or_default()
                ));
                if let Some(dur) = &dur_str {
                    ui.label(format!("Duration: {dur}"));
                }
                if let Some(m) = metrics
                    && m.has_tokens()
                {
                    ui.label(format!("Total tokens: {}", format_tokens(m.total_tokens)));
                    let mut bd = Vec::new();
                    if m.input_tokens > 0 {
                        bd.push(format!("Input {}", format_tokens(m.input_tokens)));
                    }
                    if m.cached_tokens > 0 {
                        bd.push(format!("Cached {}", format_tokens(m.cached_tokens)));
                    }
                    if m.output_tokens > 0 {
                        bd.push(format!("Output {}", format_tokens(m.output_tokens)));
                    }
                    if m.thought_tokens > 0 {
                        bd.push(format!("Thinking {}", format_tokens(m.thought_tokens)));
                    }
                    if !bd.is_empty() {
                        ui.label(bd.join(" · "));
                    }
                }
                if let Some(cost) = &cost_str {
                    ui.label(format!("Cost: {cost}"));
                }
                ui.label(format!("Telemetry: {} ({protocol})", agent.label()));
            });
        }

        // Right: subtle Copy button (+ Retry on latest finished turn)
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (ico, lbl, fg) = if just_copied {
                (icons::CHECK, "Copied", p.ok)
            } else {
                (icons::COPY, "Copy", p.text_faint)
            };
            let g_lbl = ui.painter().layout_no_wrap(lbl.to_string(), FontId::proportional(10.5), fg);
            let bw = 6.0 + 11.0 + 4.0 + g_lbl.size().x + 6.0;
            let (br, r) = ui.allocate_exact_size(vec2(bw, 20.0), Sense::click());
            let hovered = r.hovered();
            if hovered {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                ui.painter().rect_filled(br, CornerRadius::same(5), p.hover);
            }
            let draw_fg = if just_copied {
                p.ok
            } else if hovered {
                p.text
            } else {
                p.text_faint
            };
            ui.painter().text(
                pos2(br.left() + 6.0 + 5.5, br.center().y),
                Align2::CENTER_CENTER,
                ico,
                style::icon_font(11.0),
                draw_fg,
            );
            let g_draw = if draw_fg == fg {
                g_lbl
            } else {
                ui.painter().layout_no_wrap(lbl.to_string(), FontId::proportional(10.5), draw_fg)
            };
            ui.painter().galley(
                pos2(br.left() + 6.0 + 11.0 + 4.0, br.center().y - g_draw.size().y * 0.5),
                g_draw,
                draw_fg,
            );
            if r.clicked() {
                copied_click = true;
            }

            if show_retry {
                let rg_lbl = ui.painter().layout_no_wrap("Retry".to_string(), FontId::proportional(10.5), p.text_faint);
                let rbw = 6.0 + 11.0 + 4.0 + rg_lbl.size().x + 6.0;
                let (rbr, rr) = ui.allocate_exact_size(vec2(rbw, 20.0), Sense::click());
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-btn-retry", rbr);
                let r_hov = rr.hovered();
                if r_hov {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    ui.painter().rect_filled(rbr, CornerRadius::same(5), p.hover);
                }
                let r_fg = if r_hov { p.text } else { p.text_faint };
                ui.painter().text(
                    pos2(rbr.left() + 6.0 + 5.5, rbr.center().y),
                    Align2::CENTER_CENTER,
                    icons::ARROW_CLOCKWISE,
                    style::icon_font(11.0),
                    r_fg,
                );
                let rg_draw = if r_hov {
                    ui.painter().layout_no_wrap("Retry".to_string(), FontId::proportional(10.5), r_fg)
                } else {
                    rg_lbl
                };
                ui.painter().galley(
                    pos2(rbr.left() + 6.0 + 11.0 + 4.0, rbr.center().y - rg_draw.size().y * 0.5),
                    rg_draw,
                    r_fg,
                );
                if rr.on_hover_text(t("Retry last prompt")).clicked() {
                    retry_click = true;
                }
            }
        });
    });
    #[cfg(debug_assertions)]
    crate::devtest::record("chat-turn-footer", _row.response.rect);
    (copied_click, retry_click)
}

fn format_relative_age(t: std::time::SystemTime) -> String {
    let Ok(el) = t.elapsed() else {
        return String::new();
    };
    let s = el.as_secs();
    if s < 60 {
        "just now".into()
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86_400 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86_400)
    }
}

fn ghost_icon_btn(ui: &mut Ui, icon: &str, size: f32, p: &style::Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, CornerRadius::same(7), p.hover);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        style::icon_font(size),
        if resp.hovered() { p.text } else { p.text_faint },
    );
    resp
}

fn quiet_text_btn(ui: &mut Ui, label: &str, fg: Color32, hover_bg: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), style::medium(11.5), fg);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 14.0, 22.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, CornerRadius::same(6), hover_bg);
    }
    ui.painter().galley(pos2(rect.left() + 7.0, rect.center().y - g.size().y * 0.5), g, fg);
    resp
}

fn quiet_pill_btn(ui: &mut Ui, label: &str, fg: Color32, bg: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), style::mono(10.5), fg);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 14.0, 22.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if bg != Color32::TRANSPARENT || resp.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            if bg != Color32::TRANSPARENT { bg } else { style::pal(ui).hover },
        );
    }
    ui.painter().galley(pos2(rect.left() + 7.0, rect.center().y - g.size().y * 0.5), g, fg);
    resp
}

fn paint_floating_card_surface(
    painter: &egui::Painter,
    rect: Rect,
    radius: CornerRadius,
    p: &style::Palette,
    dark: bool,
) {
    let shadow_rect = rect.translate(vec2(0.0, 4.0)).expand(1.5);
    painter.rect_filled(
        shadow_rect,
        CornerRadius::same(radius.nw.saturating_add(2)),
        Color32::from_black_alpha(if dark { 52 } else { 14 }),
    );
    painter.rect_filled(rect, radius, dock_surface_fill(p));
    painter.rect_stroke(rect, radius, Stroke::new(1.0, p.border), StrokeKind::Inside);
    if dark {
        painter.hline(
            (rect.left() + f32::from(radius.nw))..=(rect.right() - f32::from(radius.ne)),
            rect.top() + 1.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionBtnKind {
    Primary,
    Secondary,
    Danger,
}

fn action_pill_btn(
    ui: &mut Ui,
    label: &str,
    kind: ActionBtnKind,
    p: &style::Palette,
) -> egui::Response {
    let dark = p.is_dark();
    let font = if kind == ActionBtnKind::Primary {
        style::semibold(12.5)
    } else {
        style::medium(12.5)
    };
    let g_l = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.text);
    let pad_x = if kind == ActionBtnKind::Primary { 16.0 } else { 14.0 };
    let w = (g_l.size().x + pad_x * 2.0).max(66.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 31.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let rad = CornerRadius::same(9);
    let (bg, border, fg) = match kind {
        ActionBtnKind::Primary => {
            let fill = if resp.hovered() {
                if dark { Color32::WHITE } else { Color32::from_rgb(0x10, 0x11, 0x14) }
            } else {
                p.text
            };
            (fill, Stroke::NONE, style::opaque_palette(dark).canvas)
        }
        ActionBtnKind::Secondary => {
            let fill = if resp.hovered() { p.subtle } else { p.hover };
            let stroke = Stroke::new(1.0, if resp.hovered() { p.border_heavy } else { p.border_strong });
            (fill, stroke, if resp.hovered() { p.text } else { p.text_muted })
        }
        ActionBtnKind::Danger => {
            if resp.hovered() {
                (
                    style::tint(p.err, dark),
                    Stroke::new(1.0, style::soft(p.err, if dark { 0.45 } else { 0.35 })),
                    p.err,
                )
            } else {
                (
                    p.hover,
                    Stroke::new(1.0, p.border_strong),
                    p.text_muted,
                )
            }
        }
    };

    ui.painter().rect_filled(rect, rad, bg);
    if border != Stroke::NONE {
        ui.painter().rect_stroke(rect, rad, border, StrokeKind::Inside);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    resp
}

fn modal_option_row(
    ui: &mut Ui,
    title: &str,
    sub: &str,
    key_hint: Option<&str>,
    primary: bool,
    danger: bool,
    p: &style::Palette,
) -> egui::Response {
    let dark = p.is_dark();
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let bg = if danger && resp.hovered() {
        style::tint(p.err, dark)
    } else if primary {
        if resp.hovered() { p.hover } else { p.subtle }
    } else if resp.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    }
    let title_col = if danger && resp.hovered() { p.err } else { p.text };
    ui.painter().text(
        pos2(rect.left() + 12.0, rect.top() + 18.0),
        Align2::LEFT_CENTER,
        title,
        style::medium(12.5),
        title_col,
    );
    ui.painter().text(
        pos2(rect.left() + 12.0, rect.top() + 36.0),
        Align2::LEFT_CENTER,
        sub,
        FontId::proportional(11.5),
        p.text_muted,
    );
    if let Some(k) = key_hint {
        let kr = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(20.0, 20.0));
        ui.painter().rect_filled(kr, CornerRadius::same(5), p.hover);
        ui.painter().rect_stroke(kr, CornerRadius::same(5), Stroke::new(1.0, p.border), StrokeKind::Inside);
        ui.painter().text(kr.center(), Align2::CENTER_CENTER, k, style::mono(10.5), p.text_faint);
    }
    resp
}

fn popover_frame(p: &style::Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(p.menu)
        .corner_radius(CornerRadius::same(14))
        .stroke(Stroke::new(1.0, p.border_strong))
        .inner_margin(Margin::same(8))
        .shadow(egui::Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(if p.is_dark() { 130 } else { 32 }),
        })
}

fn clicked_outside(ctx: &egui::Context, pop_rect: Rect, trigger_rect: Rect) -> bool {
    ctx.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|pos| !pop_rect.contains(pos) && !trigger_rect.contains(pos))
    })
}

/// Moves `TextEdit`'s caret to the end of `composer_text` after programmatic mutations (`+` menu,
/// autocomplete insertion, history recall, file drop) so subsequent typing appends cleanly.
fn set_composer_cursor_end(ctx: &egui::Context, id: Id, char_count: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(char_count))));
    state.store(ctx, id);
}

fn effort_description(effort: &str) -> &'static str {
    match effort.to_ascii_lowercase().as_str() {
        "low" | "minimal" => "Fastest responses, minimal thinking",
        "medium" | "med" | "balanced" | "default" => "Balanced speed and reasoning depth",
        "high" => "Deep analysis for multi-file changes",
        "xhigh" | "extra_high" | "extra-high" => "Extended thinking for hard problems",
        "max" => "Maximum reasoning & verification budget",
        _ => "Adjust reasoning depth before sending",
    }
}

fn shorten_home(path: &std::path::Path) -> String {
    let s = path.display().to_string();
    let home = dirs::home_dir().unwrap_or_default().display().to_string();
    if !home.is_empty() && s.starts_with(&home) {
        format!("~{}", &s[home.len()..])
    } else {
        s
    }
}

fn format_activity_group_label(
    any_running: bool,
    any_item_running: bool,
    slice: &[ChatItem],
    step_count: usize,
    tool_count: usize,
    dur_badge: Option<&str>,
) -> String {
    if any_running {
        if any_item_running {
            let active_desc = slice
                .iter()
                .rev()
                .find_map(|it| match it {
                    ChatItem::ToolCall { title, target, status: ToolStatus::Running, .. } => {
                        let t = title.trim();
                        let g = target.trim();
                        let s = if g.is_empty() || g == t {
                            t.to_string()
                        } else {
                            format!("{t} {g}")
                        };
                        Some(truncate_line(&s, 48))
                    }
                    ChatItem::Thinking { done: false, .. } => Some("Thinking".into()),
                    _ => None,
                })
                .unwrap_or_else(|| "Working".into());
            return match dur_badge {
                Some(d) => format!("{active_desc} · {d}"),
                None => format!("{active_desc}…"),
            };
        }
        // Between steps while the turn is still running (previous tool/thinking finished, waiting on
        // the model's next step): keep present-tense "Working" rather than past-tense "Worked".
        let word = if step_count == 1 { "step" } else { "steps" };
        if step_count > 1 {
            return match dur_badge {
                Some(d) => format!("Working · {d} · {step_count} {word}"),
                None => format!("Working… · {step_count} {word}"),
            };
        }
        return match dur_badge {
            Some(d) => format!("Working · {d}"),
            None => "Working…".into(),
        };
    }

    if tool_count == 0 {
        return match dur_badge {
            Some(d) => format!("Thought for {d}"),
            None => "Thought".into(),
        };
    }
    if step_count == 1
        && let ChatItem::ToolCall { title, target, .. } = &slice[0]
    {
        let t = title.trim();
        let g = target.trim();
        let summary = if g.is_empty() || g == t {
            truncate_line(t, 42)
        } else {
            truncate_line(&format!("{t} {g}"), 42)
        };
        return match dur_badge {
            Some(d) => format!("Worked {d} · {summary}"),
            None => format!("Worked · {summary}"),
        };
    }
    let word = if step_count == 1 { "step" } else { "steps" };
    match dur_badge {
        Some(d) => format!("Worked {d} · {step_count} {word}"),
        None => format!("Worked · {step_count} {word}"),
    }
}

fn truncate_line(s: &str, max_chars: usize) -> String {
    let first = s.lines().next().unwrap_or(s);
    if first.chars().count() <= max_chars {
        first.to_string()
    } else {
        let mut out: String = first.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod markdown_tests {
    use super::*;

    #[test]
    fn parses_gfm_table_separators_and_escaped_cells() {
        assert_eq!(
            parse_table_separator("|---|:---:|---:|"),
            Some(vec![MdTableAlign::Left, MdTableAlign::Center, MdTableAlign::Right])
        );
        assert_eq!(parse_table_separator("| Topik | Contoh |"), None);
        assert_eq!(
            split_table_cells(r"| Key | a \| b | **Value** |"),
            vec!["Key", "a | b", "**Value**"]
        );
    }

    #[test]
    fn parses_numbered_list_and_inline_italic_safely() {
        assert_eq!(split_numbered_list_item("12. Check tests"), Some(("12", "Check tests")));
        assert_eq!(split_numbered_list_item("abc. not numbered"), None);
        assert_eq!(next_inline_token("a *hello* b"), Some((2, 4, 8, 0)));
        assert_eq!(next_inline_token("**bold** not italic"), Some((0, 1, 0, 0)));
        assert_eq!(next_inline_token("2 * 3 * 4"), None);
        assert_eq!(next_inline_token("see [foo](https://a.test) end"), Some((4, 2, 8, 24)));
    }

    #[test]
    fn parses_quota_notices_and_avoids_false_positives() {
        let notice = parse_quota_notice(
            "⚠️ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 5m12s.",
        )
        .expect("should detect quota notice");
        assert_eq!(notice.title, "Quota limit reached");
        assert_eq!(notice.reset_badge.as_deref(), Some("Resets in 5m 12s"));
        assert_eq!(
            notice.body,
            "Individual quota reached. Please upgrade your subscription to increase your limits."
        );

        let dup = parse_quota_notice(
            "⚠️ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4m59s.\n⚠️ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2m33s.",
        )
        .expect("should collapse duplicate quota notices");
        assert_eq!(dup.reset_badge.as_deref(), Some("Resets in 2m 33s"));

        let rate = parse_quota_notice("Rate limit reached for gpt-5. Try again in 30s.")
            .expect("should detect rate limit");
        assert_eq!(rate.title, "Rate limit reached");
        assert_eq!(rate.reset_badge.as_deref(), Some("Try again in 30s"));

        // Normal prose discussing quota must NOT become a quota card.
        assert!(parse_quota_notice("I updated the quota reached card in chat_ui.rs.").is_none());
        assert!(parse_quota_notice("## Quota limits\nHere is how quota reached errors work.").is_none());
    }

    #[test]
    fn identifies_image_attachment_extensions() {
        assert!(is_image_attachment_path(std::path::Path::new("/tmp/pasted-image.png")));
        assert!(is_image_attachment_path(std::path::Path::new("/tmp/photo.JPEG")));
        assert!(is_image_attachment_path(std::path::Path::new("/tmp/anim.webp")));
        assert!(!is_image_attachment_path(std::path::Path::new("/tmp/notes.md")));
        assert!(!is_image_attachment_path(std::path::Path::new("/tmp/main.rs")));
    }

    #[test]
    fn activity_group_label_shows_working_between_steps_while_turn_running() {
        let done_tool = ChatItem::ToolCall {
            id: 1,
            call_id: "c1".into(),
            kind: tc_chat::ToolKind::Read,
            title: "Read".into(),
            target: "src/main.rs".into(),
            input_preview: None,
            output: String::new(),
            diff: None,
            status: ToolStatus::Done,
            lines_added: 0,
            lines_removed: 0,
            duration_ms: Some(1200),
        };
        let done_think = ChatItem::Thinking {
            id: 2,
            text: "plan".into(),
            done: true,
            duration_ms: Some(4000),
        };
        let slice = [done_think, done_tool];

        // While turn is still running after 2 finished steps, must NOT say "Worked".
        assert_eq!(
            format_activity_group_label(true, false, &slice, 2, 1, Some("5.2s")),
            "Working · 5.2s · 2 steps"
        );
        // Once the turn finishes, switches cleanly to past tense "Worked".
        assert_eq!(
            format_activity_group_label(false, false, &slice, 2, 1, Some("5.2s")),
            "Worked 5.2s · 2 steps"
        );
    }

    #[test]
    fn classifies_non_quota_error_note_recovery_actions() {
        assert_eq!(
            classify_error_note_actions("Authentication required", true, true, true),
            ErrorNoteActions {
                sign_in: true,
                switch_account: true,
                retry: true,
            }
        );
        assert_eq!(
            classify_error_note_actions("Please sign in again", true, false, false),
            ErrorNoteActions {
                sign_in: true,
                switch_account: false,
                retry: false,
            }
        );
        assert_eq!(
            classify_error_note_actions("HTTP 429 Too Many Requests", true, true, true),
            ErrorNoteActions {
                sign_in: false,
                switch_account: true,
                retry: true,
            }
        );
        assert_eq!(
            classify_error_note_actions("Stream disconnected unexpectedly", true, true, true),
            ErrorNoteActions {
                sign_in: false,
                switch_account: false,
                retry: true,
            }
        );
    }

    #[test]
    fn formats_model_trigger_tooltip_cleanly() {
        assert_eq!(
            format_model_trigger_tooltip(
                "Gemini 4 Hydrogen",
                Some("agy5"),
                Some("user@example.com"),
                Some("ULTRA"),
                Some("Resets in 4m"),
            ),
            "Gemini 4 Hydrogen · agy5 (user@example.com · ULTRA) · Resets in 4m"
        );
        assert_eq!(
            format_model_trigger_tooltip("Sonnet 4", None, None, None, None),
            "Sonnet 4"
        );
    }
}
