//! The usage of the agents' accounts at a glance: the global top-bar usage capsule (beside
//! `Run agent`) and the "Accounts & usage" dropdown popover it opens. Manage opens
//! Settings → Accounts.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use tc_core::PaneId;
use tc_core::agent::AgentKind;
use tc_core::model::{AgentProfile, FailoverMode};

use super::profiles_ui::{
    Meter, group_meters, paint_agent_tile, paint_plan_badge, paint_profile_pill,
    profile_meters, profile_pill_width, short_countdown,
};
use super::settings::SettingsPage;
use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{count, t, tf};
use crate::profiles::{self, AuthStatus, ProfileRuntime, ProfileState};

/// The popover's width.
const POPOVER_W: f32 = 500.0;
const RESET_W: f32 = 76.0;

#[derive(Clone, Default, PartialEq, Eq)]
struct Focus {
    pane: Option<PaneId>,
    agent: Option<AgentKind>,
    profile: Option<String>,
    live: bool,
    generation: u64,
    session: Option<String>,
}

#[derive(Clone, Default)]
struct Picker {
    focus: Focus,
    provider: Option<AgentKind>,
    confirm: Option<(String, Choice)>,
    scroll_top: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    SignIn,
    Device,
    Switch,
    Handoff,
    NewTab,
}

// Codex keyring logins cannot always be verified from disk. A failed turn also
// doesn't imply a bad login. Let the user retry explicitly, without changing failover.
fn manual_target(pr: &AgentProfile, rt: &ProfileRuntime, auth: AuthStatus, now: Instant, unix: i64) -> bool {
    if pr.agent == AgentKind::Codex {
        return pr.enabled && auth != AuthStatus::NotSignedIn
            && !matches!(rt.effective_state(now), ProfileState::RateLimited | ProfileState::Cooldown)
            && !rt.is_quota_exhausted(pr, unix);
    }
    pr.enabled && rt.is_ready(pr, now) && auth != AuthStatus::Unknown
}

impl Choice {
    fn label(self) -> &'static str {
        match self {
            Self::SignIn => t("Sign in"),
            Self::Device => t("Use login"),
            Self::Switch => t("Switch"),
            Self::Handoff => t("Hand off"),
            Self::NewTab => t("New tab"),
        }
    }
}

struct Usage {
    groups: Vec<(String, Vec<Meter>)>,
    source: String,
    cached: bool,
}

pub(super) fn provider_tab(a: AgentKind) -> kit::Seg<'static> {
    let name = match a {
        AgentKind::Antigravity => "Agy",
        AgentKind::Claude => "Claude",
        AgentKind::Devin => "Devin",
        _ => a.label(),
    };
    kit::Seg::new(name, a.label()).agent(a)
}

impl Usage {
    // Each window has its own limiting model group. The popover retains the full breakdown.
    fn windows(&self) -> Vec<(&str, f32)> {
        let mut windows: Vec<(&str, f32)> = Vec::new();
        for (_, rows) in &self.groups {
            for m in rows {
                let Some(pct) = m.pct else { continue };
                if let Some((_, used)) = windows.iter_mut().find(|(label, _)| *label == m.label) {
                    *used = used.max(pct);
                } else {
                    windows.push((&m.label, pct));
                }
            }
        }
        windows.sort_by_key(|(label, _)| matches!(*label, "Wk" | "30d"));
        windows
    }

    fn new(pr: &AgentProfile, rt: &ProfileRuntime, saved: bool, unix: i64) -> Self {
        let stale = saved || !rt.fresh_quota(unix);
        let groups = if saved || rt.auth_status(pr) == AuthStatus::NotSignedIn {
            Vec::new()
        } else if !stale && !rt.usage.quota_groups.is_empty() {
            rt.usage.quota_groups.iter().map(|g| (g.name.clone(), group_meters(g, unix))).collect()
        } else {
            let meters = profile_meters(pr, rt, unix);
            if meters.is_empty() { Vec::new() } else { vec![(String::new(), meters)] }
        };
        let age = rt.usage.quota_fetched_at_unix.filter(|&ts| ts > 0 && !groups.is_empty()).map(|ts| unix.saturating_sub(ts).max(0) as u64);
        let source = if saved {
            t("Saved").into()
        } else if stale {
            t("Live quota unavailable").into()
        } else if let Some(age) = age {
            let ago = short_countdown(age);
            if age < 5 { t("Just updated").into() }
            else { tf("Updated {} ago", &[&ago]) }
        } else if groups.iter().flat_map(|(_, rows)| rows).any(|m| m.pct.is_some()) {
            if rt.usage.window_5h.used_percent.is_some() || rt.usage.window_weekly.used_percent.is_some() {
                t("CLI report").into()
            } else {
                t("Local budget").into()
            }
        } else if !groups.is_empty() {
            if pr.agent == AgentKind::Antigravity { t("Device activity").into() } else { t("Local activity").into() }
        } else {
            String::new()
        };
        Self { groups, source, cached: stale }
    }

    fn peak(&self) -> Option<(String, f32)> {
        self.groups.iter().flat_map(|(group, rows)| {
            rows.iter().filter_map(move |m| m.pct.map(|pct| (group, &m.label, pct)))
        }).max_by(|a, b| a.2.total_cmp(&b.2)).map(|(group, window, pct)| {
            let label = if group.is_empty() { window.clone() } else { format!("{} {window}", short_group_tag(group)) };
            (label, pct)
        })
    }
}

impl App {
    fn usage_focus(&self, profiles: &[AgentProfile]) -> Focus {
        let Some(pane) = self.target_pane().and_then(|id| self.panes.get(&id)) else { return Focus::default() };
        let plain_shell = pane.tracker.agent.is_none() && pane.resume.is_none() && !pane.has_pending_command()
            && matches!(pane.tracker.fg, tc_core::status::Foreground::Shell | tc_core::status::Foreground::Gone);
        let agent = if plain_shell { None } else { pane.tracker.agent.or(pane.last_agent) };
        Focus {
            pane: Some(pane.id),
            agent,
            profile: agent.and_then(|a| self.resolved_pane_profile_id(pane, a, profiles)),
            live: pane.is_live() && !pane.has_pending_command() && pane.tracker.agent.is_some_and(profiles::supports_profile),
            generation: pane.generation,
            session: pane.agent_session.clone(),
        }
    }

    pub fn top_bar_usage_capsule(&mut self, ui: &mut Ui) {
        let profiles = self.effective_profiles();
        let focus = self.usage_focus(&profiles);
        let pr = profiles.iter().find(|pr| Some(&pr.id) == focus.profile.as_ref());
        let fallback = ProfileRuntime::default();
        let rt = pr.and_then(|pr| self.profiles_rt.get(&pr.id)).unwrap_or(&fallback);
        let now = Instant::now();
        let unix = profiles::now_unix_secs();
        let saved = pr.is_some_and(|pr| pr.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&pr.id));
        let usage = pr.map(|pr| Usage::new(pr, rt, saved, unix));
        let peak = usage.as_ref().and_then(Usage::peak);
        let failed = focus.agent == Some(AgentKind::Antigravity) && !saved && self.agy_quota_fail_streak > 0;
        let cached = failed || usage.as_ref().is_some_and(|u| u.cached);
        let limited = matches!(rt.effective_state(now), ProfileState::RateLimited | ProfileState::Cooldown)
            || (!saved && pr.is_some_and(|pr| rt.auth_status(pr) != AuthStatus::NotSignedIn && rt.is_quota_exhausted(pr, unix)));
        let name = pr.map_or_else(|| focus.agent.map_or(t("Accounts"), AgentKind::label), |pr| pr.id.as_str());
        let p = style::pal(ui);
        let avail = ui.available_width();
        if avail < 92.0 {
            self.monitor_pill_rect = None;
            return;
        }
        let budget = (avail - 140.0).max(184.0).min(avail - 16.0);
        let windows = usage.as_ref().map(Usage::windows).unwrap_or_default();
        let metric = if !windows.is_empty() {
            let text = windows.iter().map(|(window, pct)| format!("{window} {}%", crate::profiles::quota_percent(*pct))).collect::<Vec<_>>().join("  ·  ");
            let color = if limited { p.rate_limited } else if cached { p.text_muted }
                else if let Some((_, pct)) = &peak && *pct >= 70.0 { popover_meter_color(*pct, &p) } else { p.text };
            Some((text, color))
        } else if limited {
            Some((t("Limited").to_string(), p.rate_limited))
        } else if failed {
            Some((t("Sync failed").into(), p.warn))
        } else if saved {
            Some((t("Saved").into(), p.text_muted))
        } else if pr.is_some_and(|pr| self.effective_profile_auth(pr, rt) == AuthStatus::NotSignedIn) {
            Some((t("Sign in").into(), p.warn))
        } else if let Some(m) = usage.as_ref().and_then(|u| u.groups.first()).and_then(|(_, rows)| rows.first())
            && let Some(tok) = &m.tokens
        {
            Some((format!("{}  {tok}", m.label), p.text_muted))
        } else {
            None
        };
        let metric = metric.map(|(s, c)| {
            let full = ui.painter().layout_no_wrap(s, style::mono_semibold(style::DATA), c);
            if windows.len() == 2 && 68.0 + full.size().x > budget {
                let stacked = windows.iter().map(|(window, pct)| format!("{window} {}%", crate::profiles::quota_percent(*pct))).collect::<Vec<_>>().join("\n");
                ui.painter().layout_no_wrap(stacked, style::mono_semibold(9.5), c)
            } else { full }
        }).filter(|g| 68.0 + g.size().x <= budget);
        let metric_w = metric.as_ref().map_or(0.0, |g| 30.0 + g.size().x);
        let label_room = budget - 45.0 - metric_w;
        let label = (label_room >= 32.0 || metric.is_none()).then(||
            clipped(ui, name, style::mono_semibold(11.5), p.text, label_room.clamp(10.0, 132.0)));
        let width = 45.0 + label.as_ref().map_or(-7.0, |g| g.size().x) + metric_w;
        let (r, resp) = ui.allocate_exact_size(vec2(width.ceil(), style::CONTROL_H), Sense::click());
        self.monitor_pill_rect = Some(r);
        #[cfg(debug_assertions)]
        {
            crate::devtest::record("usage-meter", r);
            crate::devtest::record(format!("usage-focus:{}", focus.profile.as_deref().unwrap_or("none")), r);
            if metric.is_some() {
                for (window, _) in &windows {
                    crate::devtest::record(format!("usage-window:{name}:{window}"), r);
                }
            }
            if let Some((_, pct)) = &peak {
                crate::devtest::record(format!("usage-peak:{name}:{}", crate::profiles::quota_percent(*pct)), r);
            }
        }
        let painter = ui.painter();
        let cy = r.center().y;
        let edge = if self.monitor_popover { p.accent } else if limited { p.rate_limited } else if resp.hovered() { p.border_strong } else { p.border };
        painter.rect(r, CornerRadius::same(style::RADIUS_ROW), if resp.hovered() { p.subtle } else { p.hover },
            Stroke::new(1.0, edge), StrokeKind::Inside);
        let at = pos2(r.left() + 14.0, cy);
        if let Some(agent) = focus.agent {
            kit::paint_agent_avatar(painter, Rect::from_center_size(at, vec2(14.0, 14.0)), Some(agent), &p);
        } else {
            painter.text(at, Align2::CENTER_CENTER, icons::USER_CIRCLE, style::icon_font(15.0), p.text_muted);
        }
        let x = r.left() + 26.0;
        let split = x + label.as_ref().map_or(0.0, |g| g.size().x + 7.0);
        if let Some(label) = label { painter.galley(pos2(x, cy - label.size().y * 0.5), label, p.text); }
        if let Some(g) = metric {
            painter.vline(split, cy - 6.0..=cy + 6.0, Stroke::new(1.0, p.border_strong));
            let center = pos2(split + 12.0, cy);
            if cached || limited || peak.is_none() {
                let (icon, color) = if limited { (icons::HOURGLASS_MEDIUM, p.rate_limited) }
                    else if failed { (icons::WARNING, p.warn) }
                    else { (icons::CLOCK, p.text_muted) };
                painter.text(center, Align2::CENTER_CENTER, icon, style::icon_font(12.0), color);
            } else {
                paint_usage_ring(painter, center, 5.0, 1.9, peak.map(|v| v.1), &p);
            }
            painter.galley(pos2(split + 22.0, cy - g.size().y * 0.5), g, p.text);
        }
        painter.text(pos2(r.right() - 10.0, cy), Align2::CENTER_CENTER, icons::CARET_DOWN, style::icon_font(10.0), p.text_muted);
        if resp.clicked() {
            self.monitor_popover = !self.monitor_popover;
            if self.monitor_popover {
                ui.data_mut(|d| d.remove::<Picker>(egui::Id::new("usage-picker")));
                self.request_usage_refresh(now);
                if self.codex_poll_at.is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(5)) {
                    self.codex_poll_at = None;
                }
                if !self.agy_quota_refreshing && self.agy_quota_retry_at.is_none_or(|at| at <= now)
                    && self.agy_login_pending.is_none() && !crate::ade::recently_polled_agy(Duration::from_secs(15))
                    && self.active_agy_profile_id().is_some_and(|id| !self.agy_unauthenticated.contains(&id))
                {
                    self.refresh_agy_usage_now(ui.ctx());
                }
            }
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui(|ui| {
            ui.strong(t("Accounts & usage"));
            if let Some(usage) = usage {
                ui.label(tf("Session account: {}", &[name]));
                if focus.agent == Some(AgentKind::Antigravity) && let Some(id) = self.active_agy_profile_id() {
                    ui.label(tf("Device login: {}", &[&id]));
                }
                if failed { ui.label(t("Sync failed. Showing the last available report.")); }
                if !usage.source.is_empty() {
                    ui.label(usage.source);
                }
                for (group, rows) in usage.groups {
                    if !group.is_empty() { ui.strong(group); }
                    for m in rows { ui.label(meter_tip(&m)); }
                }
            } else {
                ui.label(t("No account linked to this terminal"));
            }
        });
    }

    pub fn monitor_popover_ui(&mut self, ctx: &egui::Context) {
        if !self.monitor_popover { return; }
        let Some(anchor) = self.monitor_pill_rect else {
            self.monitor_popover = false;
            return;
        };
        let profiles = self.effective_profiles();
        let focus = self.usage_focus(&profiles);
        let profiles: Vec<_> = profiles.into_iter()
            .filter(|pr| !focus.pane.is_some_and(|id| self.chats.contains_key(&id)) || tc_chat::supported(pr.agent))
            .collect();
        let mut agents = Vec::new();
        for pr in &profiles {
            if !agents.contains(&pr.agent) { agents.push(pr.agent); }
        }
        let default_provider = focus.agent.filter(|a| agents.contains(a)).or_else(|| {
            profiles.iter().filter(|pr| pr.enabled).min_by_key(|pr| {
                let rt = self.profiles_rt.get(&pr.id);
                let open = rt.is_some_and(|rt| !rt.active_panes.is_empty());
                let verified = rt.is_some_and(|rt| matches!(self.effective_profile_auth(pr, rt), AuthStatus::SignedIn | AuthStatus::ApiKey));
                (!open, !verified, pr.fallback_order)
            }).map(|pr| pr.agent)
        }).or_else(|| agents.first().copied());
        let state_id = egui::Id::new("usage-picker");
        let mut picker = ctx.data(|d| d.get_temp::<Picker>(state_id))
            .filter(|s| s.focus == focus && s.provider.is_some_and(|a| agents.contains(&a)))
            .unwrap_or(Picker {
                provider: default_provider,
                focus, confirm: None, scroll_top: true,
            });
        let on_top = self.dialog.is_none() && self.palette.is_none() && !self.updater.dialog_open;
        if on_top && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            && picker.confirm.take().is_none()
        {
            self.monitor_popover = false;
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        let screen = ctx.content_rect().shrink(10.0);
        let w = POPOVER_W.min(screen.width());
        let x = (anchor.right() - w).clamp(screen.left(), (screen.right() - w).max(screen.left()));
        let y = anchor.bottom() + 6.0;
        let area = egui::Area::new(egui::Id::new("monitor-popover")).order(egui::Order::Foreground)
            .fixed_pos(pos2(x, y)).show(ctx, |ui| {
                let p = style::pal(ui);
                egui::Frame::NONE.fill(p.menu).stroke(Stroke::new(1.0, p.border_strong))
                    .corner_radius(CornerRadius::same(12)).shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                        ui.set_width(w - 30.0);
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(t("Accounts & usage")).font(style::semibold(style::HEADING)).color(p.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let manage = kit::button_ex(ui, kit::Kind::Ghost, None, t("Manage"), true);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("usage-manage", manage.rect);
                                if manage.clicked() {
                                    super::profiles_ui::select_provider(ui.ctx(), picker.provider);
                                    self.open_settings_at(SettingsPage::Accounts);
                                }
                                let agy = picker.provider == Some(AgentKind::Antigravity);
                                let busy = if agy { self.agy_quota_refreshing || self.agy_vault_busy } else {
                                    self.usage_scan_running || picker.provider == Some(AgentKind::Codex) && !self.codex_polling.is_empty()
                                };
                                if busy {
                                    ui.add(egui::Spinner::new().size(16.0)).on_hover_text(t("Refreshing usage…"));
                                } else {
                                    let rf = kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Refresh usage"), false, 24.0);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record("usage-refresh", rf.rect);
                                    if rf.clicked() { self.force_usage_refresh_now(ui.ctx(), agy); }
                                }
                            });
                        });
                        if agents.len() > 1 {
                            let active = agents.iter().position(|a| Some(*a) == picker.provider).unwrap_or_default();
                            let options: Vec<_> = agents.iter().copied().map(provider_tab).collect();
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), kit::SEGMENTED_H), Sense::hover());
                            #[cfg(debug_assertions)]
                            for (a, rr) in agents.iter().zip(kit::segment_rects(r, options.len())) {
                                crate::devtest::record(format!("usage-provider:{}", a.slug()), rr);
                            }
                            if let Some(i) = kit::segmented_in(ui, r, ui.id().with("accounts-provider"), &options, active) {
                                picker.provider = Some(agents[i]);
                                picker.confirm = None;
                                picker.scroll_top = true;
                            }
                        }
                        let Some(agent) = picker.provider else { return };
                        let device = self.active_agy_profile_id();
                        let mut rows: Vec<_> = profiles.iter().filter(|pr| pr.agent == agent).collect();
                        rows.sort_by_key(|pr| (picker.focus.profile.as_ref() != Some(&pr.id), device.as_ref() != Some(&pr.id), !pr.enabled));
                        let context = if agent == AgentKind::Antigravity && self.agy_login_pending.is_some() {
                            t("Finish signing in to refresh the device quota").to_string()
                        } else if agent == AgentKind::Antigravity && self.agy_vault_busy {
                            t("Updating the shared device login…").to_string()
                        } else if agent == AgentKind::Antigravity {
                            tf("Device login: {}  ·  Only this login reports live quota", &[device.as_deref().unwrap_or("—")])
                        } else if let Some(id) = picker.focus.pane.filter(|_| picker.focus.agent.is_some()) {
                            let label = self.panes[&id].name();
                            tf("Current tab: {}  ·  {}", &[&label, picker.focus.profile.as_deref().unwrap_or(t("No account"))])
                        } else {
                            t("No account linked to this terminal").into()
                        };
                        line(ui, &context, p.text_muted, style::medium(style::SMALL), 16.0);
                        let max_h = (screen.bottom() - ui.cursor().top() - 66.0).clamp(96.0, 494.0);
                        let mut scroll = egui::ScrollArea::vertical().id_salt("usage-rows").auto_shrink([false, true]).max_height(max_h);
                        if std::mem::take(&mut picker.scroll_top) { scroll = scroll.vertical_scroll_offset(0.0); }
                        scroll.show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for (i, pr) in rows.iter().enumerate() {
                                if i > 0 && picker.focus.profile.as_ref() != Some(&rows[i - 1].id) { divider(ui); }
                                ui.push_id(&pr.id, |ui| self.usage_row(ui, pr, &mut picker));
                            }
                        });
                        divider(ui);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, icons::LIGHTNING, style::icon_font(14.0), p.text_muted);
                            ui.label(egui::RichText::new(t("Auto-switch on limit")).font(style::medium(style::SMALL)).color(p.text_muted))
                                .on_hover_text(t("Claude and Codex can switch accounts. Antigravity and Devin use the device login. See Accounts → Switching for cross-provider handoffs."));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let mut auto = self.settings.failover.mode == FailoverMode::Auto;
                                let switch = kit::switch(ui, &mut auto);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("auto-switch", switch.rect);
                                if switch.changed() {
                                    self.settings.failover.mode = if auto { FailoverMode::Auto } else { FailoverMode::Manual };
                                    self.settings_changed();
                                    self.push_companion_now();
                                }
                            });
                        });
                    });
            });
        ctx.data_mut(|d| d.insert_temp(state_id, picker));
        let rect = area.response.rect;
        #[cfg(debug_assertions)]
        crate::devtest::record("monitor-popover", rect);
        if on_top && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| !rect.contains(at) && !anchor.contains(at))) {
            self.monitor_popover = false;
        }
    }

    fn usage_row(&mut self, ui: &mut Ui, pr: &AgentProfile, picker: &mut Picker) {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let now = Instant::now();
        let unix = profiles::now_unix_secs();
        let rt = self.profiles_rt.get(&pr.id).cloned().unwrap_or_default();
        let auth = self.effective_profile_auth(pr, &rt);
        let is_agy = pr.agent == AgentKind::Antigravity;
        let device = is_agy && self.is_agy_profile_active(&pr.id);
        let saved = is_agy && !device && self.is_agy_profile_saved(&pr.id);
        let current = picker.focus.profile.as_ref() == Some(&pr.id);
        let usage = Usage::new(pr, &rt, is_agy && !device, unix);
        let ready = manual_target(pr, &rt, auth, now, unix);
        let choice = if !pr.enabled || (is_agy && (self.agy_vault_busy || self.agy_login_pending.is_some())) {
            None
        } else if auth == AuthStatus::NotSignedIn {
            Some(Choice::SignIn)
        } else if saved && (current || !picker.focus.live || picker.focus.agent != Some(pr.agent)) {
            Some(Choice::Device)
        } else if current || (!ready && !saved && pr.agent != AgentKind::Codex) {
            None
        } else if picker.focus.live {
            Some(if picker.focus.agent == Some(pr.agent) { Choice::Switch } else { Choice::Handoff })
        } else if self.active.is_some() {
            Some(Choice::NewTab)
        } else {
            None
        };
        let blocked = !ready && !saved && choice.is_some_and(|c| c != Choice::SignIn);
        let fill = if current { style::over(p.menu, p.accent, if dark { 0.10 } else { 0.065 }) } else { Color32::TRANSPARENT };
        let outline = if current { Stroke::new(1.0, style::soft(p.accent, 0.38)) } else { Stroke::NONE };
        egui::Frame::NONE.fill(fill).stroke(outline).corner_radius(CornerRadius::same(9))
            .inner_margin(egui::Margin::symmetric(11, 9)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                #[cfg(debug_assertions)]
                if let Some((_, pct)) = usage.peak() {
                    crate::devtest::record(format!("usage-row:{}:{}", pr.id, profiles::quota_percent(pct)), r);
                }
                let cy = r.center().y;
                let mut right = r.right();
                if let Some(choice) = choice {
                    let label = choice.label();
                    let w = kit::button_width(ui, None, label, None, true);
                    let br = Rect::from_min_size(pos2(right - w, r.top()), vec2(w, 24.0));
                    let b = ui.scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                        if blocked { ui.disable(); }
                        kit::button_ex(ui, kit::Kind::Secondary, None, label, true)
                    }).inner;
                    if blocked {
                        b.clone().on_disabled_hover_text(t("This account is limited. Wait for the quota to reset."));
                    }
                    #[cfg(debug_assertions)]
                    if ui.is_rect_visible(b.rect) { crate::devtest::record(format!("usage-action:{}", pr.id), b.rect); }
                    right = br.left() - 9.0;
                    if b.clicked() {
                        match choice {
                            Choice::NewTab => {
                                let preset = self.preset_for_agent(pr.agent);
                                self.monitor_popover = false;
                                self.run_agent_preset_with_profile(ui.ctx(), preset, crate::actions::Launch::New, Some(3), Some(pr.id.clone()));
                            }
                            Choice::SignIn if !is_agy => {
                                self.actions.push(Action::LoginProfile(pr.id.clone()));
                                self.monitor_popover = false;
                            }
                            _ => picker.confirm = Some((pr.id.clone(), choice)),
                        }
                    }
                }
                let state = rt.effective_state(now);
                let exhausted = auth != AuthStatus::NotSignedIn && rt.is_quota_exhausted(pr, unix);
                let attention = !pr.enabled || auth == AuthStatus::NotSignedIn || exhausted
                    || matches!(state, ProfileState::RateLimited | ProfileState::Cooldown | ProfileState::Error);
                let pill = if saved || ((current || device) && !attention) {
                    let text = if current && saved { t("At launch") } else if current { t("This tab") }
                        else if device { t("Device login") } else { t("Saved") };
                    let color = if current { p.accent_text } else if device { p.ok } else { p.text_muted };
                    let icon = if current { Some(icons::CHECK) } else if saved { Some(icons::LOCK_SIMPLE) } else { None };
                    let w = kit::pill_width(ui.painter(), icon, text);
                    kit::paint_pill(ui.painter(), pos2(right - w, cy), icon, text, color, style::tint(color, dark))
                } else {
                    let w = profile_pill_width(ui.painter(), state, pr.enabled, auth, exhausted, &p);
                    paint_profile_pill(ui.painter(), pos2(right - w, cy), state, pr.enabled, auth, exhausted, &p, dark)
                };
                #[cfg(debug_assertions)]
                if current { crate::devtest::record(format!("usage-selected:{}", pr.id), pill); }
                paint_agent_tile(ui.painter(), Rect::from_center_size(pos2(r.left() + 10.0, cy), vec2(20.0, 20.0)), Some(pr.agent), "", &p);
                let x = r.left() + 28.0;
                let color = if pr.enabled { p.text } else { p.text_faint };
                let g = clipped(ui, &pr.id, style::mono_semibold(12.0), color, pill.left() - x - 8.0);
                let end = x + g.size().x + 8.0;
                ui.painter().galley(pos2(x, cy - g.size().y / 2.0), g, color);
                if let Some(plan) = self.profile_display_plan(pr, &rt)
                    && end + ui.painter().layout_no_wrap(plan.to_uppercase(), style::mono(style::DATA), p.text).size().x + 18.0 <= pill.left()
                {
                    paint_plan_badge(ui.painter(), pos2(end, cy), &plan, 17.0, &p);
                }
                let mut meta = Vec::new();
                if !rt.active_panes.is_empty() {
                    meta.push(count(rt.active_panes.len(), t("1 open"), t("{} open")));
                }
                if let Some(identity) = self.profile_display_identity(pr, &rt) {
                    meta.push(identity);
                }
                let source = if device && self.agy_quota_refreshing || self.codex_polling.contains(&pr.id) {
                    t("Syncing…").into()
                } else if device && self.agy_quota_fail_streak > 0 {
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("usage-sync-failed:{}", pr.id), r);
                    if let Some(next) = self.agy_quota_retry_at.and_then(|at| at.checked_duration_since(now)) {
                        tf("Sync failed · retry in {}", &[&short_countdown(next.as_secs())])
                    } else { t("Sync failed").into() }
                } else {
                    usage.source
                };
                if !meta.is_empty() || !source.is_empty() {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                    let tint = if device && self.agy_quota_fail_streak > 0 { p.warn } else { p.text_faint };
                    let g = clipped(ui, &source, style::medium(style::LABEL), tint, r.width() * 0.55);
                    let x = r.right() - g.size().x;
                    ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, tint);
                    let left = meta.join(" · ");
                    let g = clipped(ui, &left, FontId::proportional(style::SMALL), p.text_muted, x - r.left() - 8.0);
                    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text_muted);
                    resp.on_hover_text(format!("{left}\n{source}"));
                }
                if let Some((id, intended)) = &picker.confirm && id == &pr.id {
                    if !blocked && choice == Some(*intended) {
                        if pr.agent == AgentKind::Codex && auth == AuthStatus::Unknown {
                            ui.colored_label(p.warn, t("Login unverified. Codex may ask you to sign in."));
                        }
                        self.confirm_usage_change(ui, pr, *intended, picker);
                    } else {
                        picker.confirm = None;
                    }
                }
                for (i, (name, rows)) in usage.groups.iter().enumerate() {
                    let has_quota = rows.iter().any(|m| m.pct.is_some());
                    if !name.is_empty() || has_quota {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                        let title = if name.is_empty() { t("Quota") } else { name.as_str() };
                        let g = clipped(ui, title, style::medium(style::LABEL), p.text_muted, r.width() - 125.0);
                        ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text_muted);
                        if i == 0 && has_quota {
                            for (end, text) in [(r.right() - RESET_W, t("Used")), (r.right(), t("Resets in"))] {
                                ui.painter().text(pos2(end, r.center().y), Align2::RIGHT_CENTER, text, style::medium(style::LABEL), p.text_faint);
                            }
                        }
                    }
                    for m in rows {
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                        paint_popover_meter(&ui.painter_at(r), r, m, &p);
                        resp.on_hover_text(meter_tip(m));
                    }
                }
                if usage.groups.is_empty() && auth != AuthStatus::NotSignedIn {
                    let msg = if saved { t("Use this login to refresh its quota") }
                        else if pr.agent == AgentKind::Devin { t("Check credits and ACUs with /usage in Devin") }
                        else if self.usage_scan_running && rt.usage_updated.is_none() { t("Checking usage…") }
                        else { t("No usage reported yet") };
                    line(ui, msg, p.text_faint, style::medium(style::LABEL), 16.0);
                }
                if current && saved {
                    line(ui, t("This tab started with this login. Its current login is unverified."), p.text_muted, style::medium(style::LABEL), 16.0);
                }
                if let Some(detail) = self.profile_status_detail(&rt, now) {
                    line(ui, &detail, p.rate_limited, style::medium(style::SMALL), 16.0);
                } else if current && (exhausted || !pr.enabled) {
                    line(ui, if !pr.enabled { t("Account disabled") } else { t("Quota exhausted") }, p.warn, style::medium(style::SMALL), 16.0);
                }
            });
    }

    /// Settings and the usage menu both confirm against the tab that is live now.
    pub(super) fn settings_codex_switch(&mut self, ui: &mut Ui, profiles: &[AgentProfile],
        pr: &AgentProfile, rt: &ProfileRuntime, edge: egui::Pos2) -> Option<f32>
    {
        if pr.agent != AgentKind::Codex || !pr.enabled { return None; }
        let focus = self.usage_focus(profiles);
        if !focus.live || focus.agent != Some(pr.agent) || focus.profile.as_ref() == Some(&pr.id) { return None; }
        let auth = self.effective_profile_auth(pr, rt);
        let enabled = manual_target(pr, rt, auth, Instant::now(), profiles::now_unix_secs());
        let w = kit::button_width(ui, Some(icons::USER_SWITCH), t("Switch"), None, true);
        let br = Rect::from_min_size(edge - vec2(w, 12.0), vec2(w, 24.0));
        let button = ui.scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
            if !enabled { ui.disable(); }
            kit::button_ex(ui, kit::Kind::Secondary, Some(icons::USER_SWITCH), t("Switch"), true)
        }).inner.on_disabled_hover_text(t("This account is limited. Wait for the quota to reset."));
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("profile-switch:{}", pr.id), button.rect);
        if enabled {
            let id = egui::Id::new(("confirm-codex", &pr.id, focus.pane, focus.generation, &focus.session, &focus.profile));
            egui::Popup::menu(&button).id(id).width(340.0).show(|ui| {
                ui.ctx().move_to_top(ui.layer_id());
                ui.strong(tf("Switch this tab to {}?", &[&pr.id]));
                if auth == AuthStatus::Unknown {
                    ui.colored_label(style::pal(ui).warn, t("Login unverified. Codex may ask you to sign in."));
                }
                let mut picker = Picker { focus, ..Default::default() };
                self.confirm_usage_change(ui, pr, Choice::Switch, &mut picker);
            });
        }
        Some(br.left() - 10.0)
    }

    fn confirm_usage_change(&mut self, ui: &mut Ui, pr: &AgentProfile, choice: Choice, picker: &mut Picker) {
        let p = style::pal(ui);
        let native = picker.focus.pane.is_some_and(|id| self.chats.contains_key(&id));
        let note = match choice {
            Choice::Switch if native => t("Resume this conversation with the selected account. Your draft stays in this tab."),
            Choice::Handoff if native => t("Attach recent conversation context to your next message. Your draft stays in this tab."),
            Choice::Device | Choice::SignIn => t("Changes the shared Antigravity login on this device. Open sessions keep their launch labels."),
            Choice::Switch if pr.agent == AgentKind::Antigravity => t("Restart this tab with the selected device login and discard unsent text. Other Antigravity tabs may need to restart."),
            Choice::Switch => t("Resume this session on the selected account. Unsent text will be discarded."),
            Choice::Handoff => t("Share the task and recent output with the new provider. Unsent text will be discarded."),
            Choice::NewTab => return,
        };
        egui::Frame::NONE.inner_margin(9).fill(p.subtle).corner_radius(7).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(note).color(p.text).size(style::SMALL));
            ui.horizontal(|ui| {
                let confirm = kit::button_ex(ui, kit::Kind::Primary, None, choice.label(), true);
                let cancel = kit::button_ex(ui, kit::Kind::Ghost, None, t("Cancel"), true);
                #[cfg(debug_assertions)]
                {
                    crate::devtest::record("usage-confirm", confirm.rect);
                    crate::devtest::record("usage-cancel", cancel.rect);
                }
                if cancel.clicked() { picker.confirm = None; }
                if confirm.clicked() {
                    let action = match choice {
                        Choice::Device => Action::AgySwitchAccount(pr.id.clone()),
                        Choice::SignIn => Action::LoginProfile(pr.id.clone()),
                        _ => {
                            let Some(pane) = picker.focus.pane else { return };
                            if pr.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&pr.id) {
                                Action::SetPaneProfile(pane, pr.id.clone())
                            } else {
                                Action::ResumeWithProfile { pane, profile_id: pr.id.clone() }
                            }
                        }
                    };
                    self.actions.push(action);
                    self.monitor_popover = false;
                }
            });
        });
    }
}

fn meter_tip(m: &Meter) -> String {
    let mut parts = vec![m.label.clone()];
    if let Some(pct) = m.pct {
        parts.push(tf("{}% used", &[&format!("{pct:.1}")]));
    }
    if let Some(tok) = &m.tokens { parts.push(tok.clone()); }
    if m.turns > 0 { parts.push(count(m.turns as usize, t("1 turn"), t("{} turns"))); }
    if let Some(reset) = &m.reset { parts.push(tf("Resets in {}", &[reset])); }
    if parts.len() == 1 { parts.push(t("Waiting for the next quota report").into()); }
    parts.join(" · ")
}

fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::ZERO, style::pal(ui).border);
}

fn clipped(ui: &Ui, text: &str, font: FontId, col: Color32, w: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w.max(0.0));
    ui.painter().layout_job(job)
}

fn line(ui: &mut Ui, text: &str, col: Color32, font: FontId, h: f32) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let g = clipped(ui, text, font, col, r.width());
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, col);
    resp.on_hover_text(text);
}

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
        let pct_galley = painter.layout_no_wrap(format!("{}%", crate::profiles::quota_percent(pct)), font.clone(), pct_color);
        let reset_galley = m.reset.as_ref().map(|r| painter.layout_no_wrap(r.clone(), font.clone(), p.text_faint));
        let right_w = 34.0 + RESET_W;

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
        let rx = rect.right() - RESET_W;
        if let Some(rg) = reset_galley {
            painter.galley(pos2(rect.right() - rg.size().x, cy - rg.size().y / 2.0), rg, p.text_faint);
        } else {
            painter.text(rect.right_center(), Align2::RIGHT_CENTER, "—", font, p.text_ghost);
        }
        painter.galley(pos2(rx - pct_galley.size().x, cy - pct_galley.size().y / 2.0), pct_galley, pct_color);
    } else if m.tokens.is_none() && m.turns == 0 {
        painter.text(rect.right_center(), Align2::RIGHT_CENTER, t("Awaiting update"), font, p.text_faint);
    } else {
        // Local-telemetry-only account (e.g. Antigravity CLI): clean tabular tokens + flush-right turns.
        let tok_text = m.tokens.clone().unwrap_or_else(|| "—".to_string());
        let tg = painter.layout_no_wrap(tok_text, font.clone(), p.text_muted);
        painter.galley(pos2(rect.left() + label_col + 6.0, cy - tg.size().y / 2.0), tg, p.text_muted);

        if m.turns > 0 {
            let turns_text = count(m.turns as usize, t("1 turn"), t("{} turns"));
            let ng = painter.layout_no_wrap(turns_text, font, p.text_faint);
            painter.galley(pos2(rect.right() - ng.size().x, cy - ng.size().y / 2.0), ng, p.text_faint);
        }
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

/// Anti-aliased circular progress ring starting at 12 o'clock with smooth rounded caps (never draws
/// a phantom dot at `0%`).
fn paint_usage_ring(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    stroke_w: f32,
    pct: Option<f32>,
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
    let col = popover_meter_color(pct, p);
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

#[cfg(test)]
mod tests {
    use super::*;
    use tc_agent::sessions::{QuotaBucket, QuotaGroup};

    #[test]
    fn manual_codex_retry_keeps_quota_and_sign_in_guards() {
        let pr = AgentProfile { agent: AgentKind::Codex, enabled: true, ..Default::default() };
        let now = Instant::now();
        let mut rt = ProfileRuntime::default();
        let allowed = |rt: &ProfileRuntime| manual_target(&pr, rt, rt.auth_status(&pr), now, profiles::now_unix_secs());
        assert!(allowed(&rt));
        rt.usage.signed_in = Some(false);
        assert!(!allowed(&rt));
        rt.usage.signed_in = Some(true);
        rt.state = ProfileState::Error;
        assert!(allowed(&rt));
        assert!(!rt.is_ready(&pr, now));
        rt.state = ProfileState::RateLimited;
        assert!(!allowed(&rt));
        rt.state = ProfileState::Idle;
        rt.usage.window_5h.used_percent = Some(100.0);
        assert!(!allowed(&rt));
    }

    #[test]
    fn both_windows_are_visible_for_every_account_provider() {
        let unix = profiles::now_unix_secs();
        let mut rt = ProfileRuntime::default();
        rt.usage.signed_in = Some(true);
        rt.usage.quota_fetched_at_unix = Some(unix);
        rt.usage.window_5h.used_percent = Some(12.0);
        rt.usage.window_weekly.used_percent = Some(2.0);
        for agent in AgentKind::ALL.into_iter().filter(|a| profiles::supports_profile(*a)) {
            let pr = AgentProfile { agent, ..Default::default() };
            assert_eq!(Usage::new(&pr, &rt, false, unix).windows(), [("5h", 12.0), ("Wk", 2.0)], "{agent:?}");
        }
    }

    #[test]
    fn capsule_keeps_each_window_and_takes_the_highest_live_usage_per_group() {
        let pr = AgentProfile { agent: AgentKind::Antigravity, ..Default::default() };
        let mut rt = ProfileRuntime::default();
        rt.usage.quota_fetched_at_unix = Some(100);
        for (short, long) in [(0.25, 1.0), (0.5, 0.5)] {
            rt.usage.quota_groups.push(QuotaGroup {
                buckets: vec![
                    QuotaBucket { window: "weekly".into(), remaining_fraction: long, ..Default::default() },
                    QuotaBucket { window: "5h".into(), remaining_fraction: short, ..Default::default() },
                ], ..Default::default()
            });
        }
        assert_eq!(Usage::new(&pr, &rt, false, 100).windows(), [("5h", 75.0), ("Wk", 50.0)]);
    }

    #[test]
    fn missing_or_signed_out_quota_is_not_a_zero_and_a_limit_is_not_a_window() {
        let unix = profiles::now_unix_secs();
        let pr = AgentProfile { agent: AgentKind::Codex, limit_weekly_tokens: Some(100), ..Default::default() };
        let mut rt = ProfileRuntime::default();
        assert!(Usage::new(&pr, &rt, false, unix).groups.is_empty());
        rt.state = ProfileState::RateLimited;
        rt.reset_at = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(rt.window_5h_reset_secs(unix), None);
        rt.usage.window_weekly.used_percent = Some(65.0);
        rt.usage.window_weekly.window_minutes = Some(43200);
        rt.usage.quota_fetched_at_unix = Some(unix - 600);
        let card = Usage::new(&pr, &rt, false, unix);
        assert_eq!(rt.quota_remaining_pct(&pr), Some(35.0));
        assert!(card.peak().is_none());
        assert!(card.windows().is_empty());
        assert!(card.cached);
        rt.usage.signed_in = Some(false);
        assert!(Usage::new(&pr, &rt, false, unix).groups.is_empty());
    }

    #[test]
    fn expired_agy_windows_do_not_mask_real_zeros_or_inherit_device_activity() {
        let unix = profiles::now_unix_secs();
        let pr = AgentProfile { agent: AgentKind::Antigravity, ..Default::default() };
        let mut rt = ProfileRuntime::default();
        rt.usage.window_5h.turns = 10;
        assert!(Usage::new(&pr, &rt, true, unix).groups.is_empty());
        rt.usage.quota_fetched_at_unix = Some(unix);
        rt.usage.quota_groups.push(QuotaGroup {
            name: "Gemini Models".into(),
            buckets: vec![
                QuotaBucket { window: "5h".into(), remaining_fraction: 0.0, resets_at_unix: Some(unix), ..Default::default() },
                QuotaBucket { window: "weekly".into(), remaining_fraction: 1.0, ..Default::default() },
            ],
            ..Default::default()
        });
        let saved = Usage::new(&pr, &rt, true, unix);
        assert!(saved.cached);
        assert!(saved.groups.is_empty());
        let live = Usage::new(&pr, &rt, false, unix);
        assert_eq!(live.groups[0].1[0].pct, None);
        assert_eq!(live.peak(), Some(("Gem Wk".into(), 0.0)));
        assert_eq!(live.windows(), [("Wk", 0.0)]);
        assert!(!Usage::new(&pr, &rt, false, unix).cached);
    }
}
