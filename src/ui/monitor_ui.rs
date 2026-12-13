//! The usage of the agents' accounts at a glance: the global top-bar usage capsule (beside
//! `Run agent`) and the "Accounts & usage" dropdown popover it opens. Manage opens
//! Settings → Accounts.

use std::time::Instant;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use tc_core::agent::AgentKind;
use tc_core::model::FailoverMode;

use super::profiles_ui::{
    Meter, paint_agent_tile, paint_plan_badge, paint_profile_pill, paint_saved_vault_pill,
    profile_meters, profile_pill_width, saved_vault_pill_width, short_countdown,
};
use super::settings::{SettingsPage, galley};
use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::profiles::{self, AuthStatus};

/// The popover's width.
const POPOVER_W: f32 = 412.0;

fn popover_meter_color(pct: f32, p: &style::Palette) -> Color32 {
    if pct >= 90.0 {
        p.rate_limited
    } else if pct >= 70.0 {
        p.warn
    } else {
        p.accent
    }
}

/// Paints one clean, right-aligned meter row inside a nested popover account card.
/// - Percentage meters (Claude, Codex): fixed left label (`5h`/`Wk`/`30d`), crisp progress track
///   filling exact remaining width, and flush-right `pct%` + `↻ reset` column.
/// - Local telemetry meters (Antigravity): fixed left label, tabular tokens on left-middle, and
///   flush-right turns count so every card shares the exact same visual grid.
fn paint_popover_meter(
    painter: &egui::Painter,
    rect: Rect,
    m: &Meter,
    p: &style::Palette,
) {
    let font = style::mono(style::DATA);
    let cy = rect.center().y;
    let label_col = 28.0;

    // Left window label (`5h`, `Wk`, `30d`).
    let lg = painter.layout_no_wrap(m.label.clone(), font.clone(), p.text_faint);
    painter.galley(pos2(rect.left(), cy - lg.size().y / 2.0), lg, p.text_faint);

    if let Some(pct) = m.pct {
        // Measure flush-right metadata (`10%  ↻ 38m`) so every bar ends cleanly on a consistent edge.
        let pct_color = if pct >= 70.0 { popover_meter_color(pct, p) } else { p.text };
        let pct_galley = painter.layout_no_wrap(format!("{pct:.0}%"), font.clone(), pct_color);
        let reset_galley = m.reset.as_ref().map(|r| painter.layout_no_wrap(r.clone(), font.clone(), p.text_faint));
        let reset_w = reset_galley.as_ref().map_or(0.0, |g| 8.0 + 11.0 + 3.0 + g.size().x);
        let right_w = pct_galley.size().x.max(24.0) + reset_w;

        let bar_left = rect.left() + label_col + 6.0;
        let bar_right = (rect.right() - right_w - 10.0).max(bar_left + 32.0);
        let bar_h = 5.0;
        let bar = Rect::from_min_max(pos2(bar_left, cy - bar_h / 2.0), pos2(bar_right, cy + bar_h / 2.0));
        let radius = CornerRadius::same(3);
        painter.rect_filled(bar, radius, p.subtle);
        let frac = (pct / 100.0).clamp(0.0, 1.0);
        if pct.round() > 0.0 && frac > 0.0 {
            let fw = (bar.width() * frac).max(bar_h);
            painter.rect_filled(
                Rect::from_min_size(bar.min, vec2(fw, bar_h)),
                radius,
                popover_meter_color(pct, p),
            );
        }

        // Paint right-aligned `pct%` and optional `↻ countdown`.
        let mut rx = rect.right();
        if let Some(rg) = reset_galley {
            rx -= rg.size().x;
            painter.galley(pos2(rx, cy - rg.size().y / 2.0), rg, p.text_faint);
            rx -= 3.0 + 11.0;
            painter.text(pos2(rx + 5.5, cy), Align2::CENTER_CENTER, icons::ARROW_COUNTER_CLOCKWISE, style::icon_font(10.5), p.text_faint);
            rx -= 8.0;
        }
        rx -= pct_galley.size().x;
        painter.galley(pos2(rx, cy - pct_galley.size().y / 2.0), pct_galley, pct_color);
    } else {
        // Local-telemetry-only account (e.g. Antigravity CLI): clean tabular tokens + flush-right turns.
        let tok_text = m.tokens.clone().unwrap_or_else(|| "—".to_string());
        let tg = painter.layout_no_wrap(tok_text, font.clone(), p.text_muted);
        painter.galley(pos2(rect.left() + label_col + 6.0, cy - tg.size().y / 2.0), tg, p.text_muted);

        if m.turns > 0 {
            let turns_text = tf("{} turns", &[&m.turns.to_string()]);
            let ng = painter.layout_no_wrap(turns_text, font, p.text_faint);
            painter.galley(pos2(rect.right() - ng.size().x, cy - ng.size().y / 2.0), ng, p.text_faint);
        }
    }
}

fn meter_hover_tip(
    agent: AgentKind,
    m: &Meter,
    fetched_at_unix: Option<i64>,
    now_unix: i64,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(pct) = m.pct {
        parts.push(format!("{} {pct:.0}%", m.label));
    }
    if let Some(tok) = &m.tokens {
        parts.push(tok.clone());
    }
    if m.turns > 0 {
        parts.push(tf("{} turns", &[&m.turns.to_string()]));
    }
    if agent == AgentKind::Claude && m.pct.is_some() {
        if let Some(ts) = fetched_at_unix {
            let age = now_unix.saturating_sub(ts).max(0) as u64;
            let age_label = if age < 60 { format!("{age}s") } else { short_countdown(age) };
            parts.push(tf("Server quota synced {} ago · click Refresh to update", &[&age_label]));
        }
    } else if agent == AgentKind::Antigravity && m.pct.is_some() {
        if let Some(ts) = fetched_at_unix {
            let age = now_unix.saturating_sub(ts).max(0) as u64;
            let age_label = if age < 60 { format!("{age}s") } else { short_countdown(age) };
            parts.push(tf("Synced {} ago via agy usage", &[&age_label]));
        }
    } else if m.pct.is_none() {
        parts.push(t("Live local usage from logs (server quota % not exposed by CLI)").to_string());
    }
    parts.join(" · ")
}

impl App {
    /// The "Accounts & usage" popover, next to `monitor_pill_rect`: each account inside a clean
    /// Slate card with its plan, consistent status pill, and aligned usage meters, followed by
    /// the failover switch.
    pub fn monitor_popover_ui(&mut self, ctx: &egui::Context) {
        if !self.monitor_popover {
            return;
        }
        let Some(anchor) = self.monitor_pill_rect else {
            self.monitor_popover = false;
            return;
        };
        let on_top = self.dialog.is_none() && self.palette.is_none() && !self.updater.dialog_open;
        if on_top && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.monitor_popover = false;
            return;
        }
        // Countdowns tick gently while open (every 15 s; 1 s only when focused and a cooldown is <60 s).
        let now_check = Instant::now();
        let fast_tick = ctx.input(|i| i.focused)
            && self.profiles_rt.values().any(|rt| {
                rt.reset_remaining_secs(now_check).is_some_and(|s| s <= 60)
            });
        ctx.request_repaint_after(std::time::Duration::from_secs(if fast_tick { 1 } else { 15 }));

        let screen = ctx.content_rect();
        let w = POPOVER_W.min(screen.width() - 24.0);
        let size_id = egui::Id::new("monitor-popover-height");
        let h = ctx.data(|d| d.get_temp::<f32>(size_id)).unwrap_or(280.0);
        let x = if anchor.center().x < screen.center().x { anchor.left() } else { anchor.right() - w };
        let x = x.clamp(12.0, (screen.right() - w - 12.0).max(12.0));
        let below = anchor.bottom() + 6.0;
        let y = if below + h <= screen.bottom() - 12.0 || anchor.top() - 6.0 - h < 12.0 { below } else { anchor.top() - 6.0 - h };
        let y = y.clamp(screen.top() + 12.0, (screen.bottom() - h - 12.0).max(screen.top() + 12.0));
        let max_scroll_h = (screen.bottom() - y - 110.0).clamp(160.0, 540.0);
        let now = Instant::now();
        let now_unix = profiles::now_unix_secs();
        let profiles = self.effective_profiles();
        let cur_agent_pane = self.current_pane().filter(|pid| self.panes.get(pid).is_some_and(|x| x.alive() && x.tracker.agent.is_some_and(profiles::supports_profile)));
        let cur_pane_agent = cur_agent_pane.and_then(|pid| self.panes.get(&pid)?.tracker.agent);
        let cur_pane_profile = cur_agent_pane.and_then(|pid| {
            let pane = self.panes.get(&pid)?;
            let agent = pane.tracker.agent?;
            self.resolved_pane_profile_id(pane, agent, &profiles)
        });

        let area_resp = egui::Area::new(egui::Id::new("monitor-popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(x, y))
            .show(ctx, |ui| {
                let p = style::pal(ui);
                let dark = ui.visuals().dark_mode;
                egui::Frame::NONE
                    .fill(p.menu)
                    .stroke(Stroke::new(1.0, p.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(w - 28.0);
                        ui.spacing_mut().item_spacing.y = 12.0;

                        // Header: title on left, subtle refresh + Manage on right.
                        ui.horizontal(|ui| {
                            let g = galley(ui, t("Accounts & usage"), style::semibold(style::HEADING), p.text, None, 20.0);
                            let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                            ui.painter().galley(r.min, g, p.text);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let m = kit::button_ex(ui, kit::Kind::Ghost, None, t("Manage"), true);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("usage-manage", m.rect);
                                if m.clicked() {
                                    self.open_settings_at(SettingsPage::Accounts);
                                }
                                let rf = kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Refresh usage"), false, 24.0);
                                if rf.clicked() {
                                    self.force_usage_refresh_now(ui.ctx(), true);
                                }
                            });
                        });

                        // Nested Slate account cards grouped cleanly by provider (Claude -> Antigravity -> Codex -> OpenCode).
                        egui::ScrollArea::vertical()
                            .id_salt("monitor-popover-scroll")
                            .max_height(max_scroll_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                let agy_count = profiles.iter().filter(|pr| pr.agent == AgentKind::Antigravity).count();
                                const GROUP_ORDER: [AgentKind; 5] = [
                                    AgentKind::Claude,
                                    AgentKind::Antigravity,
                                    AgentKind::Codex,
                                    AgentKind::Devin,
                                    AgentKind::OpenCode,
                                ];
                                let mut first_group = true;
                                for group_agent in GROUP_ORDER {
                                    let mut group_profiles: Vec<&tc_core::model::AgentProfile> = profiles
                                        .iter()
                                        .filter(|pr| pr.agent == group_agent)
                                        .collect();
                                    if group_profiles.is_empty() {
                                        continue;
                                    }
                                    if group_agent == AgentKind::Antigravity {
                                        group_profiles.sort_by_key(|pr| {
                                            (
                                                !self.is_agy_profile_active(&pr.id),
                                                pr.fallback_order,
                                                pr.id.as_str(),
                                            )
                                        });
                                    } else {
                                        group_profiles.sort_by_key(|pr| (pr.fallback_order, pr.id.as_str()));
                                    }
                                    if !first_group {
                                        ui.add_space(4.0);
                                    }
                                    first_group = false;

                                    // Clean provider group header (`Claude Code`, `Antigravity CLI`, `Codex`, `OpenCode`).
                                    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                                    let hcy = hr.center().y;
                                    let logo_r = Rect::from_center_size(pos2(hr.left() + 7.0, hcy), vec2(12.0, 12.0));
                                    let painted_logo = super::agent_logo::paint(ui.painter(), logo_r, group_agent, p.text_muted, false);
                                    let label_x = if painted_logo { hr.left() + 18.0 } else { hr.left() + 2.0 };
                                    let hg = galley(ui, group_agent.label(), style::semibold(style::SMALL), p.text_muted, None, 15.0);
                                    let hw = hg.size().x;
                                    ui.painter().galley(pos2(label_x, hcy - hg.size().y / 2.0), hg, p.text_muted);
                                    if group_profiles.len() > 1 {
                                        let cg = galley(
                                            ui,
                                            &group_profiles.len().to_string(),
                                            style::mono(style::DATA - 1.0),
                                            p.text_faint,
                                            None,
                                            13.0,
                                        );
                                        let pill_r = Rect::from_min_size(
                                            pos2(label_x + hw + 6.0, hcy - 7.5),
                                            vec2(cg.size().x + 8.0, 15.0),
                                        );
                                        ui.painter().rect_filled(pill_r, CornerRadius::same(7), p.subtle);
                                        ui.painter().galley(pill_r.center() - cg.size() / 2.0, cg, p.text_faint);
                                    }

                                    for prof in group_profiles {
                                    let rt = self.profiles_rt.get(&prof.id).cloned().unwrap_or_default();
                                    let auth = self.effective_profile_auth(prof, &rt);
                                    let is_agy = prof.agent == AgentKind::Antigravity;
                                    let is_active_agy = is_agy && self.is_agy_profile_active(&prof.id);
                                    let is_inactive_saved_agy =
                                        is_agy && !is_active_agy && self.is_agy_profile_saved(&prof.id);
                                    let agy_busy = self.agy_vault_busy;
                                    let meters = profile_meters(prof, &rt, now_unix, now, true);
                                    let identity = self.profile_display_identity(prof, &rt);
                                    let plan_badge = self.profile_display_plan(prof, &rt);
                                    let eff_state = rt.effective_state(now);
                                    let exhausted = rt.is_quota_exhausted(prof, now_unix);
                                    let status_detail = self.profile_status_detail(&rt, now);
                                    let base_fill = if dark { p.hover } else { p.surface };
                                    let card_fill = if is_active_agy && agy_count > 1 {
                                        style::over(base_fill, p.ok, if dark { 0.06 } else { 0.045 })
                                    } else {
                                        base_fill
                                    };
                                    let card_stroke = if eff_state == profiles::ProfileState::Error {
                                        style::soft(p.err, 0.45)
                                    } else if is_active_agy && agy_count > 1 {
                                        style::soft(p.ok, 0.35)
                                    } else {
                                        p.border
                                    };
                                    egui::Frame::NONE
                                        .fill(card_fill)
                                        .stroke(Stroke::new(1.0, card_stroke))
                                        .corner_radius(CornerRadius::same(9))
                                        .inner_margin(egui::Margin::symmetric(12, 10))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing.y = 6.0;

                                            // Row 1: Agent logo, account id, plan pill … Switch/Sign in + consistent state pill.
                                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                                            let cy = r.center().y;
                                            let pill = if is_inactive_saved_agy {
                                                let pw = saved_vault_pill_width(ui.painter());
                                                paint_saved_vault_pill(ui.painter(), pos2(r.right() - pw, cy), &p, dark)
                                            } else {
                                                let pw = profile_pill_width(ui.painter(), eff_state, prof.enabled, auth, exhausted, &p);
                                                paint_profile_pill(ui.painter(), pos2(r.right() - pw, cy), eff_state, prof.enabled, auth, exhausted, &p, dark)
                                            };
                                            let mut right_limit = pill.left() - 6.0;
                                            if is_inactive_saved_agy {
                                                let bw = kit::button_width(ui, Some(icons::USER_SWITCH), t("Switch"), None, true);
                                                let br = Rect::from_min_size(pos2(pill.left() - 6.0 - bw, cy - 11.0), vec2(bw, 22.0));
                                                right_limit = br.left() - 6.0;
                                                let b = ui
                                                    .scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                                                        ui.add_enabled_ui(!agy_busy, |ui| {
                                                            kit::button_ex(ui, kit::Kind::Ghost, Some(icons::USER_SWITCH), t("Switch"), true)
                                                        })
                                                        .inner
                                                    })
                                                    .inner;
                                                let tip = if agy_busy {
                                                    t("Keyring operation in progress…").to_string()
                                                } else {
                                                    tf("Switch live Antigravity OS keyring login to {}", &[&prof.id])
                                                };
                                                if b.on_hover_text(tip).clicked() {
                                                    self.actions.push(Action::AgySwitchAccount(prof.id.clone()));
                                                    self.monitor_popover = false;
                                                }
                                            } else if auth == AuthStatus::NotSignedIn {
                                                let is_signing_in_agy = is_agy
                                                    && self
                                                        .agy_login_pending
                                                        .as_ref()
                                                        .is_some_and(|pending| pending.profile_id == prof.id);
                                                let label = if is_signing_in_agy { t("Signing in…") } else { t("Sign in") };
                                                let bw = kit::button_width(ui, None, label, None, true);
                                                let br = Rect::from_min_size(pos2(pill.left() - 6.0 - bw, cy - 11.0), vec2(bw, 22.0));
                                                right_limit = br.left() - 6.0;
                                                let b = ui
                                                    .scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                                                        ui.add_enabled_ui(!(is_agy && agy_busy), |ui| {
                                                            kit::button_ex(ui, kit::Kind::Ghost, None, label, true)
                                                        })
                                                        .inner
                                                    })
                                                    .inner;
                                                let tip = if is_agy && agy_busy {
                                                    t("Keyring operation in progress…").to_string()
                                                } else if is_signing_in_agy {
                                                    t("Complete sign-in in your browser window (click to retry)").to_string()
                                                } else {
                                                    tf("Sign in to {}", &[&prof.id])
                                                };
                                                if b.on_hover_text(tip).clicked() {
                                                    self.actions.push(Action::LoginProfile(prof.id.clone()));
                                                    self.monitor_popover = false;
                                                }
                                            } else if let Some(pane_id) = cur_agent_pane
                                                && prof.enabled
                                                && !(is_agy && cur_pane_agent == Some(AgentKind::Antigravity))
                                                && (!is_agy || is_active_agy)
                                                && cur_pane_profile.as_deref() != Some(prof.id.as_str())
                                                && rt.is_ready(prof, now)
                                            {
                                                let cross = cur_pane_agent.is_some_and(|a| a != prof.agent);
                                                let bw = kit::button_width(ui, Some(icons::ARROWS_CLOCKWISE), t("Switch"), None, true);
                                                let br = Rect::from_min_size(pos2(pill.left() - 6.0 - bw, cy - 11.0), vec2(bw, 22.0));
                                                right_limit = br.left() - 6.0;
                                                let b = ui.scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                                                    kit::button_ex(ui, kit::Kind::Ghost, Some(icons::ARROWS_CLOCKWISE), t("Switch"), true)
                                                }).inner;
                                                let tip = if cross {
                                                    tf("Hand over the conversation in view to {}", &[&prof.id])
                                                } else {
                                                    tf("Resume the pane in view on {}", &[&prof.id])
                                                };
                                                if b.on_hover_text(tip).clicked() {
                                                    self.actions.push(Action::ResumeWithProfile { pane: pane_id, profile_id: prof.id.clone() });
                                                    self.monitor_popover = false;
                                                }
                                            }
                                            let left_clip = Rect::from_min_max(r.min, pos2(right_limit.max(r.left()), r.bottom())).intersect(ui.clip_rect());
                                            let lp = ui.painter().with_clip_rect(left_clip);
                                            let av = Rect::from_min_size(pos2(r.left(), cy - 9.0), vec2(18.0, 18.0));
                                            paint_agent_tile(&lp, av, Some(prof.agent), "", &p);
                                            let idc = if prof.enabled { p.text } else { p.text_faint };
                                            let ig = galley(ui, &prof.id, style::mono_semibold(style::DATA), idc, None, 14.0);
                                            let mut lx = av.right() + 8.0;
                                            let iw = ig.size().x;
                                            lp.galley(pos2(lx, cy - 7.0), ig, idc);
                                            lx += iw + 7.0;
                                            if let Some(plan) = plan_badge.as_deref() {
                                                let _ = paint_plan_badge(&lp, pos2(lx, cy), plan, 16.0, &p);
                                            }

                                            // Row 2: Account email / identity on left + contextual metadata (Active / tokens / open panes) on right.
                                            let best_tok = rt
                                                .usage
                                                .window_weekly
                                                .tokens
                                                .total()
                                                .max(rt.usage.window_5h.tokens.total());
                                            let best_turns = rt
                                                .usage
                                                .window_weekly
                                                .turns
                                                .max(rt.usage.window_5h.turns);
                                            let meta_right: Option<(String, Color32, Option<String>)> =
                                                if is_active_agy && agy_count > 1 {
                                                    if agy_busy {
                                                        Some((
                                                            t("Switching…").to_string(),
                                                            p.info,
                                                            Some(t("Updating Antigravity OS keyring snapshot…").to_string()),
                                                        ))
                                                    } else if self.agy_quota_refreshing {
                                                        Some((
                                                            t("Syncing…").to_string(),
                                                            p.accent,
                                                            Some(t("Fetching live Antigravity quota…").to_string()),
                                                        ))
                                                    } else {
                                                        Some((
                                                            t("Active").to_string(),
                                                            p.ok,
                                                            Some(t("Currently active in Antigravity OS keyring").to_string()),
                                                        ))
                                                    }
                                                } else if is_inactive_saved_agy {
                                                    if let Some(ts) = rt.usage.quota_fetched_at_unix.filter(|&t| t > 0) {
                                                        let age = now_unix.saturating_sub(ts).max(0) as u64;
                                                        let age_lbl = if age < 60 {
                                                            format!("{age}s")
                                                        } else {
                                                            short_countdown(age)
                                                        };
                                                        Some((
                                                            tf("Synced {} ago", &[&age_lbl]),
                                                            p.text_faint,
                                                            Some(tf(
                                                                "Last synced {} ago · click Switch to refresh live quota",
                                                                &[&age_lbl],
                                                            )),
                                                        ))
                                                    } else {
                                                        Some((
                                                            t("OS keyring").to_string(),
                                                            p.text_faint,
                                                            Some(t("Saved in OS keyring vault — click Switch to sync live usage").to_string()),
                                                        ))
                                                    }
                                                } else if best_tok > 0 {
                                                    let label = tf("{} tok", &[&profiles::format_tokens(best_tok)]);
                                                    let tip = if best_turns > 0 {
                                                        Some(format!(
                                                            "{label} · {}",
                                                            tf("{} turns", &[&best_turns.to_string()])
                                                        ))
                                                    } else {
                                                        None
                                                    };
                                                    Some((label, p.text_faint, tip))
                                                } else if !rt.active_panes.is_empty() {
                                                    let n = rt.active_panes.len();
                                                    let lbl = if n == 1 {
                                                        t("1 open").to_string()
                                                    } else {
                                                        tf("{} open", &[&n.to_string()])
                                                    };
                                                    Some((lbl, p.text_faint, None))
                                                } else {
                                                    None
                                                };

                                            if identity.is_some() || meta_right.is_some() {
                                                let (ir, iresp) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                                                let icy = ir.center().y;
                                                let mut ir_right = ir.right();
                                                if let Some((ref mtxt, mcol, _)) = meta_right {
                                                    let mg = ui.painter().layout_no_wrap(
                                                        mtxt.clone(),
                                                        style::mono(style::DATA - 0.5),
                                                        mcol,
                                                    );
                                                    let mw = mg.size().x;
                                                    ir_right -= mw;
                                                    ui.painter().galley(pos2(ir_right, icy - mg.size().y / 2.0), mg, mcol);
                                                    if is_active_agy && agy_count > 1 {
                                                        ir_right -= 8.0;
                                                        ui.painter().circle_filled(pos2(ir_right + 3.0, icy), 2.5, mcol);
                                                    }
                                                    ir_right -= 8.0;
                                                }
                                                if let Some(ref ident) = identity {
                                                    let ix = ir.left();
                                                    let id_clip = Rect::from_min_max(
                                                        pos2(ix, ir.top()),
                                                        pos2(ir_right.max(ix), ir.bottom()),
                                                    )
                                                    .intersect(ui.clip_rect());
                                                    let ip = ui.painter().with_clip_rect(id_clip);
                                                    ip.text(
                                                        pos2(ix + 5.5, icy),
                                                        Align2::CENTER_CENTER,
                                                        icons::USER,
                                                        style::icon_font(11.0),
                                                        p.text_faint,
                                                    );
                                                    let text_x = ix + 15.0;
                                                    let avail = (ir_right - text_x).max(20.0);
                                                    let mut job = egui::text::LayoutJob::simple_singleline(
                                                        ident.clone(),
                                                        FontId::proportional(style::SMALL),
                                                        p.text_muted,
                                                    );
                                                    job.wrap = egui::text::TextWrapping::truncate_at_width(avail);
                                                    let eg = ui.painter().layout_job(job);
                                                    ip.galley(pos2(text_x, icy - eg.size().y / 2.0), eg, p.text_muted);
                                                }
                                                let mut tip_parts: Vec<String> = Vec::new();
                                                if let Some(ref ident) = identity {
                                                    tip_parts.push(ident.clone());
                                                }
                                                if let Some((_, _, Some(ref mtip))) = meta_right {
                                                    tip_parts.push(mtip.clone());
                                                }
                                                if !tip_parts.is_empty() {
                                                    iresp.on_hover_text(tip_parts.join(" · "));
                                                }
                                            }

                                            // Row 2..N: Native per-model quota groups (Antigravity `agy usage`) OR standard aligned meters.
                                            if !rt.usage.quota_groups.is_empty() {
                                                for (g_ix, grp) in rt.usage.quota_groups.iter().enumerate() {
                                                    if g_ix > 0 {
                                                        ui.add_space(2.0);
                                                    }
                                                    let gl = galley(ui, &grp.name, style::medium(style::LABEL), p.text_muted, None, 14.0);
                                                    let (gr, gresp) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
                                                    ui.painter().galley(gr.min, gl, p.text_muted);
                                                    if let Some(desc) = &grp.description {
                                                        gresp.on_hover_text(desc);
                                                    }
                                                    for b in &grp.buckets {
                                                        let expired = b.resets_at_unix.is_some_and(|ts| ts <= now_unix);
                                                        let used_pct = if expired {
                                                            0.0
                                                        } else {
                                                            ((1.0 - b.remaining_fraction) * 100.0).clamp(0.0, 100.0)
                                                        };
                                                        let rem_pct = if expired {
                                                            100
                                                        } else {
                                                            (b.remaining_fraction * 100.0).round() as u32
                                                        };
                                                        let lbl = match b.window.as_str() {
                                                            "5h" => "5h".to_string(),
                                                            "weekly" => "Wk".to_string(),
                                                            other => other.to_string(),
                                                        };
                                                        let reset = (!expired)
                                                            .then_some(b.resets_at_unix)
                                                            .flatten()
                                                            .and_then(|ts| {
                                                                let rem = ts.saturating_sub(now_unix);
                                                                (rem > 0).then(|| short_countdown(rem as u64))
                                                            });
                                                        let bm = Meter {
                                                            label: lbl,
                                                            pct: Some(used_pct),
                                                            tokens: None,
                                                            turns: 0,
                                                            reset,
                                                        };
                                                        let (mr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
                                                        let painter = ui.painter().with_clip_rect(mr.expand(2.0).intersect(ui.clip_rect()));
                                                        paint_popover_meter(&painter, mr, &bm, &p);
                                                        let mut tip = format!("{}: {} · {rem_pct}% remaining", grp.name, b.name);
                                                        if let Some(bd) = &b.description {
                                                            tip.push('\n');
                                                            tip.push_str(bd);
                                                        }
                                                        resp.on_hover_text(tip);
                                                    }
                                                }
                                            } else if meters.is_empty() {
                                                let msg = if is_inactive_saved_agy {
                                                    t("Switch once to sync usage")
                                                } else if auth == AuthStatus::NotSignedIn {
                                                    t("Sign in to use this account")
                                                } else {
                                                    t("No usage reported yet")
                                                };
                                                let g = galley(ui, msg, style::mono(style::DATA), p.text_ghost, None, 14.0);
                                                let (mr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
                                                ui.painter().galley(pos2(mr.left(), mr.top()), g, p.text_ghost);
                                            } else {
                                                for m in &meters {
                                                    let (mr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
                                                    let painter = ui.painter().with_clip_rect(mr.expand(2.0).intersect(ui.clip_rect()));
                                                    paint_popover_meter(&painter, mr, m, &p);
                                                    let tip = meter_hover_tip(prof.agent, m, rt.usage.quota_fetched_at_unix, now_unix);
                                                    if !tip.is_empty() {
                                                        resp.on_hover_text(tip);
                                                    }
                                                }
                                            }

                                            // Optional contextual detail line for Error / RateLimited / Cooldown cards.
                                            if let Some(ref detail) = status_detail {
                                                let tint_col = match eff_state {
                                                    profiles::ProfileState::Error => p.err,
                                                    profiles::ProfileState::RateLimited => p.rate_limited,
                                                    _ => p.cooldown,
                                                };
                                                let (dr, dresp) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
                                                let dcy = dr.center().y;
                                                let dp = ui.painter().with_clip_rect(dr.intersect(ui.clip_rect()));
                                                dp.text(
                                                    pos2(dr.left() + 5.5, dcy),
                                                    Align2::CENTER_CENTER,
                                                    icons::WARNING,
                                                    style::icon_font(11.0),
                                                    tint_col,
                                                );
                                                let mut job = egui::text::LayoutJob::simple_singleline(
                                                    detail.clone(),
                                                    FontId::proportional(style::SMALL - 0.5),
                                                    tint_col,
                                                );
                                                job.wrap = egui::text::TextWrapping::truncate_at_width((dr.width() - 16.0).max(20.0));
                                                let dg = ui.painter().layout_job(job);
                                                dp.galley(pos2(dr.left() + 15.0, dcy - dg.size().y / 2.0), dg, tint_col);
                                                dresp.on_hover_text(detail);
                                            }
                                        });
                                    }
                                }
                            });

                        // Subtle divider + Failover switch footer.
                        let (div_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                        ui.painter().rect_filled(div_r, CornerRadius::ZERO, p.border);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (ir, _) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                            ui.painter().text(ir.center(), Align2::CENTER_CENTER, icons::LIGHTNING, style::icon_font(14.0), p.text_muted);
                            let g = galley(ui, t("Failover: switch automatically"), FontId::proportional(style::SMALL), p.text_muted, None, 16.0);
                            let (gr, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                            ui.painter().galley(gr.min, g, p.text_muted);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let mut auto = self.settings.failover.mode == FailoverMode::Auto;
                                if kit::switch(ui, &mut auto).changed() {
                                    self.settings.failover.mode = if auto { FailoverMode::Auto } else { FailoverMode::Manual };
                                    self.settings_changed();
                                    self.push_companion_now();
                                }
                            });
                        });
                    });
            });

        let rect = area_resp.response.rect;
        if (rect.height() - h).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(size_id, rect.height()));
            ctx.request_repaint();
        }
        #[cfg(debug_assertions)]
        crate::devtest::record("monitor-popover", rect);
        // Close on click outside both the popover and its anchor.
        let outside = on_top
            && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pt| !rect.contains(pt) && !anchor.contains(pt)));
        if outside {
            self.monitor_popover = false;
        }
    }

    /// Global top-bar usage capsule placed immediately to the left of `Run agent`: shows the
    /// active account's live quota rings (provider-aware, responsive across Wide / Medium /
    /// Compact widths) and opens the "Accounts & usage" dropdown popover on click.
    pub fn top_bar_usage_capsule(&mut self, ui: &mut Ui) {
        let Some(data) = self.top_bar_usage_data() else {
            return;
        };
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let avail = ui.available_width();
        // Reserve generous space on the left for the project switcher, branch chip & window drag.
        let budget = (avail - 240.0).max(0.0);
        if budget < 66.0 && avail < 140.0 {
            return;
        }

        let painter = ui.painter();
        let id_font = style::mono_semibold(11.5);
        let grp_font = style::semibold(10.0);
        let wl_font = FontId::proportional(10.0);
        let val_font = style::mono_semibold(11.0);

        let av_sz = 14.0_f32;
        let ring_r = 5.2_f32;
        let ring_d = ring_r * 2.0 + 2.0; // outer diameter including stroke
        let pad_l = 8.0_f32;
        let pad_r = 8.0_f32;
        let caret_w = 10.0_f32;

        // Pre-build render items for each tier so we can pick the richest tier that fits cleanly.
        let build_tier = |tier: CapsuleTier| -> Option<CapsuleLayout> {
            let mut items: Vec<CapsuleItem> = Vec::new();
            let mut w = pad_l + av_sz;

            if tier != CapsuleTier::Compact {
                let g = painter.layout_no_wrap(data.account_id.clone(), id_font.clone(), p.text);
                w += 5.0 + g.size().x;
                items.push(CapsuleItem::Account(g));
            }

            match tier {
                CapsuleTier::Full | CapsuleTier::Primary => {
                    if !data.groups.is_empty() {
                        // In Primary tier, pick the group with highest peak pressure (defaulting to first).
                        let selected_indices: Vec<usize> = if tier == CapsuleTier::Full {
                            (0..data.groups.len()).collect()
                        } else {
                            let best_idx = data
                                .groups
                                .iter()
                                .enumerate()
                                .max_by(|(_, a), (_, b)| {
                                    let pa = a.peak_pct();
                                    let pb = b.peak_pct();
                                    pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
                                })
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                            vec![best_idx]
                        };

                        for (pos, g_idx) in selected_indices.into_iter().enumerate() {
                            let grp = &data.groups[g_idx];
                            items.push(CapsuleItem::Sep);
                            w += 13.0; // 6 + 1 + 6

                            if let Some(ref tag) = grp.short_tag {
                                let tg = painter.layout_no_wrap(tag.clone(), grp_font.clone(), p.text_faint);
                                w += tg.size().x + 5.0;
                                items.push(CapsuleItem::GroupTag(tg));
                            }

                            let compress_zero = pos > 0
                                && grp.buckets.len() > 1
                                && grp.buckets.iter().all(|b| b.pct.is_some_and(|v| v.round() <= 0.0));
                            if compress_zero {
                                let vg = painter.layout_no_wrap("0%".to_string(), val_font.clone(), p.text_faint);
                                w += ring_d + 3.0 + vg.size().x;
                                items.push(CapsuleItem::Metric {
                                    pct: Some(0.0),
                                    wl: None,
                                    val: vg,
                                    val_col: p.text_faint,
                                });
                            } else {
                                for (b_ix, b) in grp.buckets.iter().enumerate() {
                                    if b_ix > 0 {
                                        w += 7.0;
                                    }
                                    let (val_str, val_col) = format_capsule_value(b, data.limited, &p);
                                    let wl_g = painter.layout_no_wrap(b.label.clone(), wl_font.clone(), p.text_faint);
                                    let val_g = painter.layout_no_wrap(val_str, val_font.clone(), val_col);
                                    w += ring_d + 3.0 + wl_g.size().x + 3.0 + val_g.size().x;
                                    items.push(CapsuleItem::Metric {
                                        pct: b.pct,
                                        wl: Some(wl_g),
                                        val: val_g,
                                        val_col,
                                    });
                                }
                            }
                        }
                    }
                }
                CapsuleTier::Compact => {
                    if let Some(peak_b) = data.peak_bucket() {
                        let (val_str, val_col) = format_capsule_value(peak_b, data.limited, &p);
                        let val_g = painter.layout_no_wrap(val_str, val_font.clone(), val_col);
                        w += 6.0 + ring_d + 4.0 + val_g.size().x;
                        items.push(CapsuleItem::Metric {
                            pct: peak_b.pct,
                            wl: None,
                            val: val_g,
                            val_col,
                        });
                    } else {
                        let g = painter.layout_no_wrap(data.account_id.clone(), id_font.clone(), p.text);
                        w += 5.0 + g.size().x;
                        items.push(CapsuleItem::Account(g));
                    }
                }
            }

            w += 5.0 + caret_w + pad_r;
            Some(CapsuleLayout { width: w.ceil(), items })
        };

        let effective_budget = if budget >= 66.0 { budget } else { (avail - 80.0).max(0.0) };
        let mut fallback_compact: Option<CapsuleLayout> = None;
        let mut chosen: Option<CapsuleLayout> = None;
        for tier in [CapsuleTier::Full, CapsuleTier::Primary, CapsuleTier::Compact] {
            if let Some(lay) = build_tier(tier) {
                if lay.width <= effective_budget {
                    chosen = Some(lay);
                    break;
                }
                if tier == CapsuleTier::Compact && lay.width <= avail {
                    fallback_compact = Some(lay);
                }
            }
        }
        let Some(layout) = chosen.or(fallback_compact) else {
            return;
        };

        let h = style::CONTROL_H;
        let (rect, resp) = ui.allocate_exact_size(vec2(layout.width, h), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record("usage-meter", rect);

        let open = self.monitor_popover;
        let crit = data.limited || data.peak_pct >= 95.0;
        let warn = !crit && data.peak_pct >= 80.0;
        let (fill, stroke_col) = if open {
            (p.subtle, style::soft(p.accent, if dark { 0.72 } else { 0.58 }))
        } else if crit {
            (
                style::soft(p.rate_limited, if resp.hovered() { 0.16 } else { 0.10 }),
                style::soft(p.rate_limited, if resp.hovered() { 0.60 } else { 0.42 }),
            )
        } else if warn {
            (
                style::soft(p.warn, if resp.hovered() { 0.15 } else { 0.08 }),
                style::soft(p.warn, if resp.hovered() { 0.55 } else { 0.36 }),
            )
        } else if resp.hovered() {
            (p.subtle, p.border_strong)
        } else {
            (p.hover, p.border)
        };

        let rad = CornerRadius::same(style::RADIUS_ROW);
        let painter = ui.painter();
        painter.rect_filled(rect, rad, fill);
        painter.rect_stroke(rect, rad, Stroke::new(1.0, stroke_col), StrokeKind::Inside);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let cy = rect.center().y;
        let mut x = rect.left() + pad_l;
        if let Some(agent) = data.agent {
            kit::paint_agent_avatar(
                painter,
                Rect::from_center_size(pos2(x + av_sz * 0.5, cy), vec2(av_sz, av_sz)),
                Some(agent),
                &p,
            );
        } else {
            painter.text(
                pos2(x + av_sz * 0.5, cy),
                Align2::CENTER_CENTER,
                icons::USER_CIRCLE,
                style::icon_font(13.0),
                p.text_muted,
            );
        }
        x += av_sz;

        let mut prev_was_metric = false;
        for item in layout.items {
            match item {
                CapsuleItem::Account(g) => {
                    x += 5.0;
                    let gw = g.size().x;
                    painter.galley(pos2(x, cy - g.size().y * 0.5), g, p.text);
                    x += gw;
                    prev_was_metric = false;
                }
                CapsuleItem::Sep => {
                    x += 6.0;
                    painter.vline(x, (cy - 6.5)..=(cy + 6.5), Stroke::new(1.0, p.border_strong));
                    x += 7.0;
                    prev_was_metric = false;
                }
                CapsuleItem::GroupTag(g) => {
                    let gw = g.size().x;
                    painter.galley(pos2(x, cy - g.size().y * 0.5), g, p.text_faint);
                    x += gw + 5.0;
                    prev_was_metric = false;
                }
                CapsuleItem::Metric { pct, wl, val, val_col } => {
                    if prev_was_metric {
                        x += 7.0;
                    } else if wl.is_none() && x == rect.left() + pad_l + av_sz {
                        // Compact tier directly after avatar
                        x += 6.0;
                    }
                    let ring_c = pos2(x + ring_d * 0.5, cy);
                    paint_usage_ring(painter, ring_c, ring_r, 1.9, pct, data.limited, &p);
                    x += ring_d;
                    if let Some(wg) = wl {
                        x += 3.0;
                        let ww = wg.size().x;
                        painter.galley(pos2(x, cy - wg.size().y * 0.5), wg, p.text_faint);
                        x += ww + 3.0;
                    } else {
                        x += 4.0;
                    }
                    let vw = val.size().x;
                    painter.galley(pos2(x, cy - val.size().y * 0.5), val, val_col);
                    x += vw;
                    prev_was_metric = true;
                }
            }
        }

        // Trailing caret on the right edge
        painter.text(
            pos2(rect.right() - pad_r - caret_w * 0.4, cy),
            Align2::CENTER_CENTER,
            icons::CARET_DOWN,
            style::icon_font(9.5),
            if resp.hovered() || open { p.text_muted } else { p.text_faint },
        );

        if data.any_reset {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(30));
        }

        if resp.clicked() {
            self.monitor_popover = !self.monitor_popover;
            if self.monitor_popover {
                self.request_usage_refresh(Instant::now());
                if !crate::ade::has_fresh_agy_quota_cache(std::time::Duration::from_secs(12))
                    && !self.agy_quota_refreshing
                    && self
                        .active_agy_profile_id()
                        .as_deref()
                        .is_none_or(|id| !self.agy_unauthenticated.contains(id))
                {
                    self.agy_quota_retry_at = None;
                    self.agy_quota_fail_streak = 0;
                    self.refresh_agy_usage_now(ui.ctx());
                }
            }
        }
        if resp.hovered() {
            resp.on_hover_ui(|ui| {
                ui.label(format!("{} — {}", data.title, t("Accounts & usage")));
                for grp in &data.groups {
                    for b in &grp.buckets {
                        ui.label(&b.tooltip);
                    }
                }
                if data.groups.is_empty() {
                    ui.label(t("Click to view and switch accounts"));
                }
            });
        }
        self.monitor_pill_rect = Some(rect);
    }

    /// Selects the account & live quota windows shown in the global top-bar usage capsule:
    /// prefers the focused agent pane's account, else the active/highest-used signed-in account,
    /// else a clean "Accounts" fallback so the Accounts & usage popover is always one click away.
    fn top_bar_usage_data(&self) -> Option<TopBarUsageData> {
        let profiles = self.effective_profiles();
        if profiles.is_empty() {
            return None;
        }
        let current = self.current_pane().and_then(|id| self.panes.get(&id));
        let foreground = current.and_then(|pane| pane.tracker.agent.or(pane.last_agent).or_else(|| {
            matches!(pane.tracker.fg, tc_core::status::Foreground::Program { .. }).then_some(AgentKind::Custom)
        }));
        let pick_id = current.and_then(|pane| {
            if let Some(agent) = foreground {
                self.resolved_pane_profile_id(pane, agent, &profiles)
            } else {
                pane.active_profile.clone()
            }
        });
        let now = Instant::now();
        let now_unix = profiles::now_unix_secs();

        let mut best: Option<(&tc_core::model::AgentProfile, &crate::profiles::ProfileRuntime, bool, bool, bool, f32)> = None;
        for pr in profiles.iter().filter(|pr| pr.enabled) {
            if foreground.is_some_and(|agent| agent != pr.agent) {
                continue;
            }
            if pr.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&pr.id) {
                continue;
            }
            let Some(rt) = self.profiles_rt.get(&pr.id) else {
                continue;
            };
            let signed_in = self.effective_profile_auth(pr, rt) != AuthStatus::NotSignedIn;
            let p5 = rt.quota_5h_used_pct(pr);
            let pw = rt.quota_weekly_used_pct(pr);
            let has_quota = p5.is_some() || pw.is_some() || !rt.usage.quota_groups.is_empty();
            let eff = rt.effective_state(now);
            let running = matches!(
                eff,
                crate::profiles::ProfileState::Running | crate::profiles::ProfileState::RateLimited
            ) || rt.is_quota_exhausted(pr, now_unix);
            let group_peak = rt
                .usage
                .quota_groups
                .iter()
                .flat_map(|g| g.buckets.iter())
                .map(|b| {
                    let expired = b.resets_at_unix.is_some_and(|ts| ts <= now_unix);
                    if expired { 0.0 } else { ((1.0 - b.remaining_fraction) * 100.0).clamp(0.0, 100.0) }
                })
                .fold(0.0_f32, f32::max);
            let score = p5.unwrap_or(0.0).max(pw.unwrap_or(0.0)).max(group_peak);

            if pick_id.as_deref() == Some(pr.id.as_str()) {
                best = Some((pr, rt, running, signed_in, has_quota, score));
                break;
            }
            if !signed_in {
                continue;
            }
            let better = match best {
                None => true,
                Some((_, _, b_run, b_signed, b_quota, b_score)) => {
                    (running, signed_in, has_quota, score) > (b_run, b_signed, b_quota, b_score)
                }
            };
            if better {
                best = Some((pr, rt, running, signed_in, has_quota, score));
            }
        }

        let Some((pr, rt, _, _, _, _)) = best else {
            return Some(TopBarUsageData {
                agent: foreground,
                account_id: foreground.map_or_else(|| t("Accounts"), AgentKind::label).to_string(),
                title: foreground.map_or_else(|| t("Accounts"), AgentKind::label).to_string(),
                groups: Vec::new(),
                limited: false,
                peak_pct: 0.0,
                any_reset: false,
            });
        };

        let limited = matches!(
            rt.effective_state(now),
            crate::profiles::ProfileState::RateLimited | crate::profiles::ProfileState::Cooldown
        ) || rt.is_quota_exhausted(pr, now_unix);

        let mut groups: Vec<TopUsageGroup> = Vec::new();
        let mut any_reset = false;
        if !rt.usage.quota_groups.is_empty() {
            for grp in &rt.usage.quota_groups {
                let mut buckets = Vec::new();
                for b in &grp.buckets {
                    let expired = b.resets_at_unix.is_some_and(|ts| ts <= now_unix);
                    let used_pct = if expired {
                        0.0
                    } else {
                        ((1.0 - b.remaining_fraction) * 100.0).clamp(0.0, 100.0)
                    };
                    let rem_pct = if expired {
                        100
                    } else {
                        (b.remaining_fraction * 100.0).round() as u32
                    };
                    let reset = (!expired)
                        .then_some(b.resets_at_unix)
                        .flatten()
                        .and_then(|ts| {
                            let rem = ts.saturating_sub(now_unix);
                            (rem > 0).then(|| profiles::format_countdown(rem as u64))
                        });
                    if reset.is_some() {
                        any_reset = true;
                    }
                    let mut tip = format!("{}: {} · {}% used ({rem_pct}% left)", grp.name, b.name, used_pct.round() as u32);
                    if let Some(ref rs) = reset {
                        tip.push_str(&format!(" · resets in {rs}"));
                    }
                    buckets.push(TopUsageBucket {
                        label: short_window_tag(&b.window),
                        pct: Some(used_pct),
                        fallback_metric: String::new(),
                        tooltip: tip,
                    });
                }
                if !buckets.is_empty() {
                    groups.push(TopUsageGroup {
                        short_tag: Some(short_group_tag(&grp.name)),
                        buckets,
                    });
                }
            }
        } else {
            let p5 = rt.quota_5h_used_pct(pr);
            let pw = rt.quota_weekly_used_pct(pr);
            let mut buckets = Vec::new();
            let r5 = rt.window_5h_reset_secs(now_unix, now).map(profiles::format_countdown);
            let rw = rt.window_weekly_reset_secs(now_unix).map(profiles::format_countdown);
            let l5 = rt.window_5h_label();
            let lw = rt.window_weekly_label();
            if let Some(v5) = p5 {
                if r5.is_some() {
                    any_reset = true;
                }
                let mut tip = format!("{l5} window: {}% used", v5.round() as u32);
                if let Some(ref rs) = r5 {
                    tip.push_str(&format!(" · resets in {rs}"));
                }
                buckets.push(TopUsageBucket {
                    label: short_window_tag(&l5),
                    pct: Some(v5),
                    fallback_metric: String::new(),
                    tooltip: tip,
                });
            }
            if let Some(vw) = pw {
                if rw.is_some() {
                    any_reset = true;
                }
                let mut tip = format!("{lw} window: {}% used", vw.round() as u32);
                if let Some(ref rs) = rw {
                    tip.push_str(&format!(" · resets in {rs}"));
                }
                buckets.push(TopUsageBucket {
                    label: short_window_tag(&lw),
                    pct: Some(vw),
                    fallback_metric: String::new(),
                    tooltip: tip,
                });
            }
            if buckets.is_empty() {
                let t5 = rt.usage.window_5h.tokens.total();
                let tw = rt.usage.window_weekly.tokens.total();
                let m5 = if t5 > 0 {
                    profiles::format_tokens(t5)
                } else {
                    format!("{}t", rt.usage.window_5h.turns)
                };
                let mw = if tw > 0 {
                    profiles::format_tokens(tw)
                } else {
                    format!("{}t", rt.usage.window_weekly.turns)
                };
                if t5 > 0 || rt.usage.window_5h.turns > 0 {
                    buckets.push(TopUsageBucket {
                        label: short_window_tag(&l5),
                        pct: None,
                        fallback_metric: m5.clone(),
                        tooltip: format!("5h local usage: {m5}"),
                    });
                }
                if tw > 0 || rt.usage.window_weekly.turns > 0 {
                    buckets.push(TopUsageBucket {
                        label: short_window_tag(&lw),
                        pct: None,
                        fallback_metric: mw.clone(),
                        tooltip: format!("Weekly local usage: {mw}"),
                    });
                }
            }
            if !buckets.is_empty() {
                groups.push(TopUsageGroup { short_tag: None, buckets });
            }
        }

        let peak_pct = groups
            .iter()
            .flat_map(|g| g.buckets.iter())
            .filter_map(|b| b.pct)
            .fold(0.0_f32, f32::max);
        let short_name = pr.agent.label().split_whitespace().next().unwrap_or(pr.agent.label());
        Some(TopBarUsageData {
            agent: Some(pr.agent),
            account_id: pr.id.clone(),
            title: format!("{short_name} · {}", pr.id),
            groups,
            limited,
            peak_pct,
            any_reset,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CapsuleTier {
    Full,
    Primary,
    Compact,
}

enum CapsuleItem {
    Account(std::sync::Arc<egui::Galley>),
    Sep,
    GroupTag(std::sync::Arc<egui::Galley>),
    Metric {
        pct: Option<f32>,
        wl: Option<std::sync::Arc<egui::Galley>>,
        val: std::sync::Arc<egui::Galley>,
        val_col: Color32,
    },
}

struct CapsuleLayout {
    width: f32,
    items: Vec<CapsuleItem>,
}

struct TopUsageBucket {
    label: String,
    pct: Option<f32>,
    fallback_metric: String,
    tooltip: String,
}

struct TopUsageGroup {
    short_tag: Option<String>,
    buckets: Vec<TopUsageBucket>,
}

impl TopUsageGroup {
    fn peak_pct(&self) -> f32 {
        self.buckets.iter().filter_map(|b| b.pct).fold(0.0_f32, f32::max)
    }
}

struct TopBarUsageData {
    agent: Option<AgentKind>,
    account_id: String,
    title: String,
    groups: Vec<TopUsageGroup>,
    limited: bool,
    peak_pct: f32,
    any_reset: bool,
}

impl TopBarUsageData {
    fn peak_bucket(&self) -> Option<&TopUsageBucket> {
        self.groups
            .iter()
            .flat_map(|g| g.buckets.iter())
            .max_by(|a, b| {
                a.pct
                    .unwrap_or(-1.0)
                    .partial_cmp(&b.pct.unwrap_or(-1.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }
}

fn short_window_tag(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    if low == "5h" || low.starts_with("5-") || low.contains("5 hour") {
        "5h".to_string()
    } else if low == "daily" || low == "24h" || (low.contains("day") && !low.contains("7") && !low.contains("30")) {
        "Daily".to_string()
    } else if low == "weekly" || low == "wk" || low.contains("week") || low.contains("7-day") || low.contains("7d") {
        "Wk".to_string()
    } else if low.contains("30") || low.contains("month") {
        "30d".to_string()
    } else {
        raw.split_whitespace().next().unwrap_or(raw).to_string()
    }
}

fn short_group_tag(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("gemini models") || trimmed.eq_ignore_ascii_case("gemini") {
        "Gem".to_string()
    } else if trimmed.eq_ignore_ascii_case("claude and gpt models") || trimmed.eq_ignore_ascii_case("claude & gpt") {
        "C/G".to_string()
    } else {
        let base = trimmed
            .strip_suffix(" models")
            .or_else(|| trimmed.strip_suffix(" Models"))
            .unwrap_or(trimmed);
        base.chars().take(6).collect()
    }
}

fn capsule_gauge_color(pct: f32, limited: bool, p: &style::Palette) -> Color32 {
    if limited || pct >= 95.0 {
        p.rate_limited
    } else if pct >= 80.0 {
        p.warn
    } else {
        p.accent
    }
}

fn format_capsule_value(b: &TopUsageBucket, limited: bool, p: &style::Palette) -> (String, Color32) {
    if let Some(pct) = b.pct {
        let rounded = pct.round() as u32;
        let col = if limited || pct >= 95.0 {
            p.rate_limited
        } else if pct >= 80.0 {
            p.warn
        } else if rounded > 0 {
            p.text
        } else {
            p.text_faint
        };
        (format!("{rounded}%"), col)
    } else {
        (b.fallback_metric.clone(), p.text_muted)
    }
}

/// Anti-aliased circular progress ring starting at 12 o'clock with smooth rounded caps (never draws
/// a phantom dot at `0%`).
fn paint_usage_ring(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    stroke_w: f32,
    pct: Option<f32>,
    limited: bool,
    p: &style::Palette,
) {
    let dark = p.is_dark();
    let track_col = if dark {
        Color32::from_rgba_unmultiplied(255, 255, 255, 30)
    } else {
        Color32::from_rgba_unmultiplied(24, 26, 32, 30)
    };
    painter.circle_stroke(center, radius, Stroke::new(stroke_w, track_col));
    let Some(pct) = pct else { return };
    if pct.round() <= 0.0 {
        return;
    }
    let ratio = (pct / 100.0).clamp(0.0, 1.0);
    if ratio <= 0.005 {
        return;
    }
    let col = capsule_gauge_color(pct, limited, p);
    let segs = ((ratio * 28.0).ceil() as usize).max(4);
    let start = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<egui::Pos2> = (0..=segs)
        .map(|k| {
            let a = start + ratio * std::f32::consts::TAU * (k as f32 / segs as f32);
            pos2(center.x + a.cos() * radius, center.y + a.sin() * radius)
        })
        .collect();
    let cap_r = stroke_w * 0.48;
    if let Some(&first) = pts.first() {
        painter.circle_filled(first, cap_r, col);
    }
    if let Some(&last) = pts.last() {
        painter.circle_filled(last, cap_r, col);
    }
    painter.add(egui::Shape::line(pts, Stroke::new(stroke_w, col)));
}
