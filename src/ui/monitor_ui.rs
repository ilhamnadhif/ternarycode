//! The usage of the agents' accounts at a glance: the "Accounts & usage" popover the sidebar's
//! usage meter opens. Manage opens Settings → Accounts.

use std::time::Instant;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, pos2, vec2};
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
        if frac > 0.0 {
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
        // Countdowns tick while it is open.
        ctx.request_repaint_after(std::time::Duration::from_secs(1));

        let screen = ctx.content_rect();
        let w = POPOVER_W.min(screen.width() - 24.0);
        let size_id = egui::Id::new("monitor-popover-height");
        let h = ctx.data(|d| d.get_temp::<f32>(size_id)).unwrap_or(280.0);
        let x = if anchor.center().x < screen.center().x { anchor.left() } else { anchor.right() - w };
        let x = x.clamp(12.0, (screen.right() - w - 12.0).max(12.0));
        let below = anchor.bottom() + 6.0;
        let y = if below + h <= screen.bottom() - 12.0 || anchor.top() - 6.0 - h < 12.0 { below } else { anchor.top() - 6.0 - h };
        let y = y.clamp(screen.top() + 12.0, (screen.bottom() - h - 12.0).max(screen.top() + 12.0));
        let max_scroll_h = (screen.height() - 140.0).clamp(160.0, 540.0);
        let now = Instant::now();
        let now_unix = profiles::now_unix_secs();
        let profiles = self.effective_profiles();
        let cur_agent_pane = self.current_pane().filter(|pid| self.panes.get(pid).is_some_and(|x| x.is_live() && x.tracker.agent.is_some_and(profiles::supports_profile)));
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
                                    crate::ade::invalidate_agy_quota_cache();
                                    self.usage_scan_at = None;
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
                                const GROUP_ORDER: [AgentKind; 4] = [
                                    AgentKind::Claude,
                                    AgentKind::Antigravity,
                                    AgentKind::Codex,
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
                                                if b.on_hover_text(tf("Switch live Antigravity OS keyring login to {}", &[&prof.id])).clicked() {
                                                    self.actions.push(Action::AgySwitchAccount(prof.id.clone()));
                                                    self.monitor_popover = false;
                                                }
                                            } else if auth == AuthStatus::NotSignedIn {
                                                let bw = kit::button_width(ui, None, t("Sign in"), None, true);
                                                let br = Rect::from_min_size(pos2(pill.left() - 6.0 - bw, cy - 11.0), vec2(bw, 22.0));
                                                right_limit = br.left() - 6.0;
                                                let b = ui
                                                    .scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                                                        ui.add_enabled_ui(!(is_agy && agy_busy), |ui| {
                                                            kit::button_ex(ui, kit::Kind::Ghost, None, t("Sign in"), true)
                                                        })
                                                        .inner
                                                    })
                                                    .inner;
                                                if b.on_hover_text(tf("Sign in to {}", &[&prof.id])).clicked() {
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
                                                    Some((
                                                        t("Active").to_string(),
                                                        p.ok,
                                                        Some(t("Currently active in Antigravity OS keyring").to_string()),
                                                    ))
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
                                                        ui.painter().circle_filled(pos2(ir_right + 3.0, icy), 2.5, p.ok);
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
}
