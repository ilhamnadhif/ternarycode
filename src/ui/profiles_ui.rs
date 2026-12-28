//! Agent accounts (profiles): Settings → Accounts (their usage, the failover policy, the
//! accounts in failover order, and the account editor).

use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use tc_core::agent::AgentKind;
use tc_core::model::{AgentProfile, FailoverMode};
use tc_core::status::Status;

use super::settings::{any_hit, card, galley, gap, group_head, hit, mono_field, raised, section, text};
use super::{agent_logo, icons, kit, status, style};
use crate::actions::Action;
use crate::ade::ProfileDraft;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::profiles::{self, AuthStatus, ConnectionTest, LogLevel, ProfileState};

/// An agent's avatar (16, 20 or 28 square): its logo on the active fill, or `letters` (a
/// terminal when there are none).
pub(super) fn paint_agent_tile(painter: &egui::Painter, rect: Rect, agent: Option<AgentKind>, letters: &str, p: &style::Palette) {
    let s = rect.width();
    let r = if s >= 26.0 { 7 } else if s >= 19.0 { 5 } else { 4 };
    painter.rect_filled(rect, CornerRadius::same(r), p.subtle);
    let m = (s * 0.68).round();
    let logo = Rect::from_center_size(rect.center(), vec2(m, m));
    if agent.is_some_and(|a| agent_logo::paint(painter, logo, a, p.text, false)) {
        return;
    }
    if letters.is_empty() {
        painter.text(rect.center(), Align2::CENTER_CENTER, icons::TERMINAL, style::icon_font((s * 0.72).round()), p.text_muted);
    } else {
        painter.text(rect.center(), Align2::CENTER_CENTER, letters, style::mono_semibold((s * 0.4).round()), p.text_muted);
    }
}

/// An account's state as a pill: In use (running), Ready, Not signed in, Limited, Cooling down,
/// Error, or Off when it is left out of the failover order.
enum Pill {
    State(Status, &'static str),
    Icon(&'static str, &'static str, Color32),
}

fn profile_pill(state: ProfileState, enabled: bool, auth: AuthStatus, exhausted: bool, p: &style::Palette) -> Pill {
    if !enabled {
        return Pill::State(Status::Idle, t("Off"));
    }
    match state {
        ProfileState::RateLimited => Pill::Icon(icons::HOURGLASS_MEDIUM, t("Limited"), p.rate_limited),
        ProfileState::Cooldown => Pill::Icon(icons::HOURGLASS_MEDIUM, t("Cooling down"), p.cooldown),
        ProfileState::Error => Pill::State(Status::Failed(1), t("Error")),
        _ if exhausted => Pill::Icon(icons::HOURGLASS_MEDIUM, t("Limited"), p.rate_limited),
        ProfileState::Running => Pill::State(Status::Running, t("Running")),
        ProfileState::Idle if auth == AuthStatus::NotSignedIn => Pill::Icon(icons::KEY, t("Not signed in"), p.warn),
        ProfileState::Idle if auth == AuthStatus::Unknown => Pill::State(Status::Idle, t("Unverified")),
        ProfileState::Idle => Pill::State(Status::Done, t("Ready")),
    }
}

/// How wide [`paint_profile_pill`] draws.
pub(super) fn profile_pill_width(painter: &egui::Painter, state: ProfileState, enabled: bool, auth: AuthStatus, exhausted: bool, p: &style::Palette) -> f32 {
    match profile_pill(state, enabled, auth, exhausted, p) {
        Pill::State(s, text) => kit::state_pill_width(painter, s, text),
        Pill::Icon(i, text, _) => kit::pill_width(painter, Some(i), text),
    }
}

/// Paints an account's state pill with its left edge at `left_center`.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_profile_pill(painter: &egui::Painter, left_center: egui::Pos2, state: ProfileState, enabled: bool, auth: AuthStatus, exhausted: bool, p: &style::Palette, dark: bool) -> Rect {
    match profile_pill(state, enabled, auth, exhausted, p) {
        Pill::State(s, text) => kit::paint_state_pill(painter, left_center, s, text, p, dark),
        Pill::Icon(i, text, c) => kit::paint_pill(painter, left_center, Some(i), text, c, style::tint(c, dark)),
    }
}

/// Paints a subtle muted pill ("Saved") for an inactive Antigravity profile stored in OS keyring vault.
pub(super) fn saved_vault_pill_width(painter: &egui::Painter) -> f32 {
    kit::pill_width(painter, Some(icons::LOCK_SIMPLE), t("Saved"))
}

pub(super) fn paint_saved_vault_pill(
    painter: &egui::Painter,
    left_center: egui::Pos2,
    p: &style::Palette,
    dark: bool,
) -> Rect {
    kit::paint_pill(
        painter,
        left_center,
        Some(icons::LOCK_SIMPLE),
        t("Saved"),
        p.text_muted,
        style::tint(p.text_muted, dark),
    )
}

/// A plan as a small accent badge ("MAX", "PRO"), `h` high; returns its rectangle.
pub(super) fn paint_plan_badge(painter: &egui::Painter, left_center: egui::Pos2, plan: &str, h: f32, p: &style::Palette) -> Rect {
    let g = painter.layout_no_wrap(plan.to_uppercase(), style::mono(style::DATA), p.accent_text);
    let pad = if h >= 18.0 { 6.0 } else { 5.0 };
    let r = Rect::from_min_size(pos2(left_center.x, left_center.y - h / 2.0), vec2(g.size().x + pad * 2.0, h));
    painter.rect_filled(r, CornerRadius::same(if h >= 18.0 { 5 } else { 4 }), p.accent_tint);
    painter.galley(r.center() - g.size() / 2.0, g, p.accent_text);
    r
}

/// A reset countdown as the meters show it: "3d 14h", "4h 2m", "14m", "40s".
pub(super) fn short_countdown(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    } else if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// One usage window as a meter: its label, a bar (when a quota % is known), the share used,
/// real tokens/turns and the reset countdown.
pub(super) struct Meter {
    pub label: String,
    pub pct: Option<f32>,
    pub tokens: Option<String>,
    pub turns: u32,
    pub reset: Option<String>,
}

/// The bar's colour: the rate-limit colour from 90 %, amber from 70 % (`amber`), else the accent.
pub(super) fn meter_color(pct: f32, amber: bool, p: &style::Palette) -> Color32 {
    if pct >= 90.0 {
        p.rate_limited
    } else if amber && pct >= 70.0 {
        p.warn
    } else {
        p.accent
    }
}

/// Paints a meter with its left edge at `left_center`: when a quota percentage is known, draws
/// label + bar + `%` + optional tokens + reset; when only real token/turn usage is known (e.g.
/// Antigravity CLI), draws label + tokens/turns + reset without a misleading empty bar.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_meter(painter: &egui::Painter, left_center: egui::Pos2, m: &Meter, bar_w: f32, bar_h: f32, pct_w: f32, amber: bool, p: &style::Palette) -> f32 {
    let font = style::mono(style::DATA);
    let cy = left_center.y;
    let mut x = left_center.x;
    let g = painter.layout_no_wrap(m.label.clone(), font.clone(), p.text_faint);
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_faint);
    x += 24.0 + 8.0;
    if let Some(pct) = m.pct {
        let bar = Rect::from_min_size(pos2(x, cy - bar_h / 2.0), vec2(bar_w, bar_h));
        let r = CornerRadius::same((bar_h / 2.0).ceil() as u8);
        painter.rect_filled(bar, r, p.subtle);
        let f = (pct / 100.0).clamp(0.0, 1.0);
        if f > 0.0 {
            painter.rect_filled(Rect::from_min_size(bar.min, vec2((bar_w * f).max(bar_h), bar_h)), r, meter_color(pct, amber, p));
        }
        x += bar_w + 8.0;
        let g = painter.layout_no_wrap(format!("{}%", crate::profiles::quota_percent(pct)), font.clone(), p.text_muted);
        let gw = g.size().x;
        painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_muted);
        x += if pct_w > 0.0 { pct_w.max(gw) } else { gw } + 8.0;
        if let Some(tok) = &m.tokens {
            let g = painter.layout_no_wrap(tok.clone(), font.clone(), p.text_faint);
            let gw = g.size().x;
            painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_faint);
            x += gw.max(60.0) + 8.0;
        }
    } else {
        let summary = match (&m.tokens, m.turns) {
            (Some(tok), n) if n > 0 => format!("{tok} · {}", tf("{} turns", &[&n.to_string()])),
            (Some(tok), _) => tok.clone(),
            (None, n) if n > 0 => tf("{} turns", &[&n.to_string()]),
            (None, _) => "—".to_string(),
        };
        let g = painter.layout_no_wrap(summary, font.clone(), p.text_muted);
        let gw = g.size().x;
        painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_muted);
        x += gw + 10.0;
    }
    if let Some(reset) = &m.reset {
        painter.text(pos2(x + 5.5, cy), Align2::CENTER_CENTER, icons::ARROW_COUNTER_CLOCKWISE, style::icon_font(11.0), p.text_faint);
        x += 11.0 + 4.0;
        let g = painter.layout_no_wrap(reset.clone(), font, p.text_faint);
        let gw = g.size().x;
        painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_faint);
        x += gw;
    } else {
        x -= if m.pct.is_some() { 8.0 } else { 10.0 };
    }
    x - left_center.x
}

/// How wide a meter is with a bar of no width (what the rest takes).
fn meter_rest(painter: &egui::Painter, m: &Meter, pct_w: f32) -> f32 {
    let font = style::mono(style::DATA);
    let w = |s: &str| painter.layout_no_wrap(s.to_string(), font.clone(), Color32::PLACEHOLDER).size().x;
    let mut x = 24.0 + 8.0;
    if let Some(pct) = m.pct {
        let pw = w(&format!("{}%", crate::profiles::quota_percent(pct)));
        x += 8.0 + if pct_w > 0.0 { pct_w.max(pw) } else { pw };
        if let Some(tok) = &m.tokens {
            x += 8.0 + w(tok).max(60.0);
        }
    } else {
        let summary = match (&m.tokens, m.turns) {
            (Some(tok), n) if n > 0 => format!("{tok} · {}", tf("{} turns", &[&n.to_string()])),
            (Some(tok), _) => tok.clone(),
            (None, n) if n > 0 => tf("{} turns", &[&n.to_string()]),
            (None, _) => "—".to_string(),
        };
        x += w(&summary);
    }
    if let Some(reset) = &m.reset {
        x += (if m.pct.is_some() { 8.0 } else { 10.0 }) + 11.0 + 4.0 + w(reset);
    }
    x
}

/// An account's usage windows (5h and the week, or what the provider has), as meters.
pub(super) fn profile_meters(prof: &AgentProfile, rt: &profiles::ProfileRuntime, now_unix: i64) -> Vec<Meter> {
    let mut out = Vec::new();
    let fresh = rt.fresh_quota(now_unix);
    if rt.has_window_5h(prof) {
        let pct = rt.quota_5h_used_pct(prof);
        let tok = rt.usage.window_5h.tokens.total();
        out.push(Meter {
            label: rt.window_5h_label(),
            pct,
            tokens: (tok > 0).then(|| tf("{} tok", &[&profiles::format_tokens(tok)])),
            turns: rt.usage.window_5h.turns,
            reset: rt.window_5h_reset_secs(now_unix).map(short_countdown),
        });
    }
    if rt.has_window_weekly(prof) {
        let pct = rt.quota_weekly_used_pct(prof);
        let tok = rt.usage.window_weekly.tokens.total();
        let label = if rt.window_weekly_label() == "Weekly" { "Wk".to_string() } else { rt.window_weekly_label() };
        out.push(Meter {
            label,
            pct,
            tokens: (tok > 0).then(|| tf("{} tok", &[&profiles::format_tokens(tok)])),
            turns: rt.usage.window_weekly.turns,
            reset: rt.window_weekly_reset_secs(now_unix).map(short_countdown),
        });
    }
    if !fresh {
        out.retain_mut(|m| {
            m.pct = None;
            m.reset = None;
            m.tokens.is_some() || m.turns > 0
        });
    }
    out
}

pub(super) fn group_meters(group: &tc_agent::sessions::QuotaGroup, now_unix: i64) -> Vec<Meter> {
    group.buckets.iter().map(|b| {
        let valid = b.resets_at_unix.is_none_or(|ts| ts > now_unix);
        let label = if b.window == "weekly" { "Wk".into() } else { b.window.clone() };
        let pct = valid.then(|| ((1.0 - b.remaining_fraction) * 100.0).clamp(0.0, 100.0));
        let reset = b.resets_at_unix.filter(|_| valid).map(|ts| short_countdown(ts.saturating_sub(now_unix) as u64));
        Meter { label, pct, tokens: None, turns: 0, reset }
    }).collect()
}

/// What the ⋯ menu of an account asked for.
enum RowAction {
    Clear,
    Test,
    SignIn,
    AgySwitch,
    AgySave,
    AgyRestartChats,
    Edit,
    Delete,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum AccountView {
    #[default]
    Accounts,
    Switching,
    Activity,
}

fn view_id() -> egui::Id { egui::Id::new("settings-account-view") }

pub(super) fn reset_view(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<AccountView>(view_id()));
}

fn filter_id() -> egui::Id { egui::Id::new("settings-account-provider") }

pub(super) fn account_filter(ctx: &egui::Context) -> Option<AgentKind> {
    ctx.data(|d| d.get_temp::<Option<AgentKind>>(filter_id())).flatten()
}

pub(super) fn select_provider(ctx: &egui::Context, agent: Option<AgentKind>) {
    ctx.data_mut(|d| {
        d.insert_temp(filter_id(), agent);
        d.remove::<usize>(egui::Id::new("profiles-drag-idx"));
        d.remove::<String>(egui::Id::new("profiles-delete-confirm"));
    });
}

// Reorder only the visible slots. An interleaved provider retains its global priority.
fn reorder<T>(items: &mut [T], slots: &[usize], from: usize, to: usize) {
    if from < to {
        for i in from..to { items.swap(slots[i], slots[i + 1]); }
    } else {
        for i in (to..from).rev() { items.swap(slots[i], slots[i + 1]); }
    }
}

impl App {
    pub(super) fn account_tabs(&self, ui: &mut Ui, rect: Rect) -> bool {
        let profiles = self.effective_profiles();
        let mut agents = Vec::new();
        for pr in &profiles {
            if !agents.contains(&pr.agent) { agents.push(pr.agent); }
        }
        let current = ui.data(|d| d.get_temp::<Option<AgentKind>>(filter_id()));
        let active = current.filter(|a| a.is_none_or(|kind| agents.contains(&kind))).unwrap_or_else(|| {
            self.target_pane().and_then(|id| self.panes.get(&id))
                .and_then(|p| p.tracker.agent.or(p.last_agent)).filter(|a| agents.contains(a))
                .or_else(|| agents.first().copied())
        });
        if current != Some(active) { select_provider(ui.ctx(), active); }
        if agents.len() <= 1 { return false; }
        let selected = agents.iter().position(|a| Some(*a) == active).unwrap_or(agents.len());
        let mut tabs: Vec<_> = agents.iter().map(|&a| super::monitor_ui::provider_tab(a)).collect();
        tabs.push(kit::Seg::new(t("All"), t("All accounts in global failover order")));
        #[cfg(debug_assertions)]
        for (i, r) in kit::segment_rects(rect, tabs.len()).into_iter().enumerate() {
            crate::devtest::record(format!("accounts-provider:{}", agents.get(i).map_or("all", |a| a.slug())), r);
        }
        if let Some(i) = kit::segmented_in(ui, rect, ui.id().with("account-groups"), &tabs, selected) {
            select_provider(ui.ctx(), agents.get(i).copied());
        }
        true
    }

    fn add_account(&mut self, ui: &mut Ui) {
        let add = if ui.available_width() < 150.0 {
            kit::icon_button_ex(ui, icons::PLUS, t("Add account"), false, 28.0)
        } else {
            kit::button_ex(ui, kit::Kind::Secondary, Some(icons::PLUS), t("Add account"), true)
        };
        #[cfg(debug_assertions)]
        crate::devtest::record("profiles-add", add.rect);
        if add.clicked() {
            let agent = account_filter(ui.ctx()).unwrap_or(AgentKind::Claude);
            self.profile_draft = Some(ProfileDraft::new_for(agent, &self.effective_profiles()));
        }
    }

    /// This row stays outside the scrolling list, even for a provider with many accounts.
    pub(super) fn account_navigation(&mut self, ui: &mut Ui, row: Rect) -> AccountView {
        let mut view = ui.data(|d| d.get_temp::<AccountView>(view_id())).unwrap_or_default();
        let items = [(AccountView::Accounts, t("Accounts")), (AccountView::Switching, t("Switching")),
            (AccountView::Activity, t("Activity"))];
        ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
            let tabs = kit::tab_strip(ui, &mut view, &items);
            #[cfg(debug_assertions)]
            for ((id, _), tab) in items.iter().zip(&tabs) {
                crate::devtest::record(format!("account-view:{id:?}"), tab.rect);
            }
            let space = Rect::from_min_max(pos2(tabs[2].rect.right() + 6.0, row.top()), row.right_bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(space).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                self.add_account(ui);
            });
        });
        ui.data_mut(|d| d.insert_temp(view_id(), view));
        view
    }

    pub(super) fn accounts_page(&mut self, ui: &mut Ui, search: &str, view: AccountView) {
        // Countdowns tick while the page is open.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        // Esc cancels an active drag before closing Settings.
        let drag_id = egui::Id::new("profiles-drag-idx");
        if ui.data(|d| d.get_temp::<usize>(drag_id).is_some())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            ui.data_mut(|d| d.remove::<usize>(drag_id));
        }
        let searching = !search.trim().is_empty();
        if searching || view == AccountView::Accounts {
            let summary = [(t("Agents running"), ""), (t("Healthy accounts"), ""), (t("Rate-limited"), ""),
                (t("Tokens · 5h"), ""), (t("Tokens · long window"), "")];
            if any_hit(search, &summary) {
                self.usage_summary(ui, account_filter(ui.ctx()).filter(|_| !searching));
            }
            self.accounts_list(ui, search);
            if searching && hit(search, t("Add account"), "") {
                gap(ui);
                ui.horizontal(|ui| self.add_account(ui));
            }
        }
        if searching || view == AccountView::Switching { self.failover_policy(ui, search); }
        if searching || view == AccountView::Activity { self.sessions_and_events(ui, search); }
    }

    /// The numbers at the top: agents running, healthy accounts, rate-limited ones, tokens in
    /// the 5-hour window and in the week.
    fn usage_summary(&mut self, ui: &mut Ui, provider: Option<AgentKind>) {
        let p = style::pal(ui);
        let now = Instant::now();
        let mut profiles = self.effective_profiles();
        profiles.retain(|pr| provider.is_none_or(|a| pr.agent == a));
        let (running, limited) = self.telemetry_summary(provider);
        let (total_5h, total_weekly) = match provider {
            Some(a) => self.provider_windows.get(&a).copied().unwrap_or_default(),
            None => self.deduped_window_totals(),
        };
        let enabled = profiles.iter().filter(|pr| pr.enabled).count();
        let healthy = profiles
            .iter()
            .filter(|pr| {
                if !pr.enabled || (pr.agent == AgentKind::Antigravity && !self.is_agy_profile_active(&pr.id)) {
                    return false;
                }
                let rt = self.profiles_rt.get(&pr.id);
                let auth = rt
                    .map(|r| self.effective_profile_auth(pr, r))
                    .unwrap_or_else(|| self.effective_profile_auth(pr, &Default::default()));
                matches!(auth, AuthStatus::SignedIn | AuthStatus::ApiKey) && rt.is_none_or(|r| r.is_ready(pr, now))
            })
            .count();
        let cells = [
            (t("Agents running"), running.to_string(), p.text),
            (t("Healthy accounts"), format!("{healthy} / {enabled}"), if healthy > 0 { p.ok } else { p.text }),
            (t("Rate-limited"), limited.to_string(), if limited > 0 { p.rate_limited } else { p.text }),
            (t("Tokens · 5h"), profiles::format_tokens(total_5h), p.text),
            (t("Tokens · long window"), profiles::format_tokens(total_weekly), p.text),
        ];
        raised(ui, 16, |ui| {
            let w = ui.available_width();
            let cell_w = (w - 12.0 * 4.0) / 5.0;
            let (r, _) = ui.allocate_exact_size(vec2(w, 16.0 + 4.0 + 24.0), Sense::hover());
            for (i, (label, value, c)) in cells.iter().enumerate() {
                let x = r.left() + i as f32 * (cell_w + 12.0);
                let lg = galley(ui, label, FontId::proportional(style::SMALL), p.text_faint, None, 16.0);
                let cell_clip = Rect::from_min_size(pos2(x, r.top()), vec2(cell_w, r.height())).intersect(ui.clip_rect());
                ui.painter().with_clip_rect(cell_clip).galley(pos2(x, r.top()), lg, p.text_faint);
                let vg = galley(ui, value, style::semibold(style::TITLE), *c, None, 24.0);
                ui.painter().with_clip_rect(cell_clip).galley(pos2(x, r.top() + 20.0), vg, *c);
            }
        });
    }

    /// "When an account hits its limit": switch automatically or ask, fall back to another
    /// provider, and how long a limited account rests.
    fn failover_policy(&mut self, ui: &mut Ui, search: &str) {
        let labels = [
            (t("Switch"), t("Claude and Codex can resume on another account. Switching discards unsent text.")),
            (t("Fall back to another provider"), t("If no account is ready, share the task and recent terminal output with another provider.")),
            (t("Retry a limited account after"), ""),
        ];
        let mut changed = false;
        section(ui, search, Some(t("When an account hits its limit")), Some(t("Claude, Codex, Antigravity and Devin")), &labels, |c| {
            c.row(labels[0].0, labels[0].1, |ui| {
                let modes = [kit::Seg::new(t("Automatically"), "").icon(icons::LIGHTNING), kit::Seg::new(t("Ask me"), "").icon(icons::HAND)];
                let current = usize::from(self.settings.failover.mode == FailoverMode::Manual);
                if let Some(i) = kit::segmented(ui, &modes, current) {
                    self.settings.failover.mode = if i == 0 { FailoverMode::Auto } else { FailoverMode::Manual };
                    changed = true;
                }
            });
            c.row(labels[1].0, labels[1].1, |ui| {
                changed |= kit::switch(ui, &mut self.settings.failover.cross_provider).changed();
            });
            c.row(labels[2].0, "", |ui| {
                const MINS: [u32; 4] = [15, 30, 60, 120];
                let names = [t("15 minutes"), t("30 minutes"), t("1 hour"), t("2 hours")];
                let now = self.settings.failover.default_cooldown_mins;
                let current = match MINS.iter().position(|m| *m == now) {
                    Some(i) => names[i].to_string(),
                    None => tf("{} minutes", &[&now.to_string()]),
                };
                if let Some(i) = kit::select(ui, "failover-cooldown", &current, &names, 140.0) {
                    self.settings.failover.default_cooldown_mins = MINS[i];
                    changed = true;
                }
            });
        });
        if changed {
            self.settings_changed();
            self.push_companion_now();
        }
    }

    /// "Accounts, in failover order": a row per account (drag its grip to reorder), its usage
    /// under it.
    fn accounts_list(&mut self, ui: &mut Ui, search: &str) {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let now = Instant::now();
        let now_unix = profiles::now_unix_secs();
        let profiles = self.effective_profiles();
        let home = crate::paths::home_dir();
        let data = crate::paths::data_dir();
        let filter = account_filter(ui.ctx()).filter(|_| search.trim().is_empty());
        let title = t("Accounts, in failover order");
        let title_hit = !search.trim().is_empty() && hit(search, title, "");
        let shown: Vec<usize> = (0..profiles.len())
            .filter(|i| {
                let pr = &profiles[*i];
                filter.is_none_or(|a| pr.agent == a) && (title_hit || hit(search, &pr.id, &pr.name)
                    || pr.account_hint.as_deref().is_some_and(|h| hit(search, h, "")))
            })
            .collect();
        if shown.is_empty() {
            return;
        }

        let mut drag_reorder: Option<(usize, usize)> = None;
        let mut toggle_enabled: Option<String> = None;
        let mut row_action: Option<(String, RowAction)> = None;
        let mut delete_id: Option<String> = None;
        let drag_id = egui::Id::new("profiles-drag-idx");
        let confirm_id = egui::Id::new("profiles-delete-confirm");
        let mut confirm: Option<String> = ui.data(|d| d.get_temp(confirm_id));
        let mut dragging: Option<usize> = ui.data(|d| d.get_temp::<usize>(drag_id));
        if dragging.is_some_and(|i| i >= shown.len()) || !search.trim().is_empty() {
            dragging = None;
            ui.data_mut(|d| d.remove::<usize>(drag_id));
        }
        let can_drag = shown.len() > 1 && search.trim().is_empty();
        let agy_count = profiles.iter().filter(|pr| pr.agent == AgentKind::Antigravity).count();
        let open_agy_chats = self.open_agy_chat_count();
        let agy_busy = self.agy_vault_busy || self.agy_login_pending.is_some();
        let mut row_rects: Vec<Rect> = Vec::with_capacity(profiles.len());

        gap(ui);
        group_head(ui, title, can_drag.then_some(t("Drag to reorder")));
        let table = card(ui, "", |c| {
            for (rank, &idx) in shown.iter().enumerate() {
                let prof = &profiles[idx];
                let rt = self.profiles_rt.get(&prof.id).cloned().unwrap_or_default();
                let auth = self.effective_profile_auth(prof, &rt);
                let is_agy = prof.agent == AgentKind::Antigravity;
                let is_active_agy = is_agy && self.is_agy_profile_active(&prof.id);
                let is_saved_agy = is_agy && self.is_agy_profile_saved(&prof.id);
                let is_inactive_saved_agy = is_agy && !is_active_agy && is_saved_agy;
                let is_dragged = dragging == Some(rank);
                let dir = crate::paths::contract_tilde(&profiles::resolved_config_dir(prof, &home, data));
                let meters = if (is_agy && !is_active_agy) || auth == AuthStatus::NotSignedIn {
                    Vec::new()
                } else {
                    profile_meters(prof, &rt, now_unix)
                };
                c.divider();
                let fill = if is_dragged {
                    p.accent_tint
                } else if is_active_agy && agy_count > 1 {
                    style::soft(p.ok, if dark { 0.06 } else { 0.045 })
                } else {
                    Color32::TRANSPARENT
                };
                let resp = egui::Frame::NONE.fill(fill).inner_margin(egui::Margin::symmetric(16, 12)).show(c.ui, |ui| {
                    let w = ui.available_width();
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 10.0;
                    // Row 1: grip, rank, avatar, id, hint, plan, state … switch/sign-in, enabled, ⋯
                    let (r1, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                    let cy = r1.center().y;
                    let handle = Rect::from_min_size(r1.min, vec2(14.0 + 10.0 + 22.0, 24.0));
                    let hr = ui.interact(handle, egui::Id::new(("profile-grip", &prof.id)), if can_drag { Sense::drag() } else { Sense::hover() });
                    let lit = is_dragged || (can_drag && hr.hovered());
                    ui.painter().text(pos2(r1.left() + 7.0, cy), Align2::CENTER_CENTER, icons::DOTS_SIX_VERTICAL, style::icon_font(14.0), if lit { p.text_muted } else { p.text_ghost });
                    let rank_text = galley(ui, &format!("#{}", rank + 1), style::mono(style::DATA), p.text_faint, None, 14.0);
                    ui.painter().galley(pos2(r1.left() + 24.0, cy - 7.0), rank_text, p.text_faint);
                    if can_drag {
                        if hr.drag_started() {
                            dragging = Some(rank);
                            ui.data_mut(|d| d.insert_temp(drag_id, rank));
                        }
                        if is_dragged {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        } else if hr.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                        }
                        hr.on_hover_text(t("Drag to reorder"));
                    }
                    let avatar = Rect::from_min_size(pos2(r1.left() + 56.0, cy - 10.0), vec2(20.0, 20.0));
                    paint_agent_tile(ui.painter(), avatar, Some(prof.agent), "", &p);
                    // The right side first, so the text at the left knows its room.
                    let mut right = r1.right();
                    let more = Rect::from_min_size(pos2(right - 24.0, cy - 12.0), vec2(24.0, 24.0));
                    let more_resp = ui.scope_builder(egui::UiBuilder::new().max_rect(more), |ui| kit::icon_button_ex(ui, icons::DOTS_THREE, t("More"), false, 24.0)).inner;
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("profile-more:{}", prof.id), more_resp.rect);
                    right = more.left() - 10.0;
                    let sw = Rect::from_min_size(pos2(right - 26.0, cy - 8.0), vec2(26.0, 16.0));
                    let mut en = prof.enabled;
                    let swr = ui.scope_builder(egui::UiBuilder::new().max_rect(sw), |ui| kit::switch(ui, &mut en)).inner;
                    if swr.changed() {
                        toggle_enabled = Some(prof.id.clone());
                    }
                    swr.on_hover_text(t("In the failover order"));
                    right = sw.left() - 10.0;
                    if is_inactive_saved_agy {
                        let bw = kit::button_width(ui, Some(icons::USER_SWITCH), t("Use login"), None, true);
                        let br = Rect::from_min_size(pos2(right - bw, cy - 11.0), vec2(bw, 22.0));
                        let b = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                                ui.add_enabled_ui(prof.enabled && !agy_busy, |ui| {
                                    kit::button_ex(ui, kit::Kind::Secondary, Some(icons::USER_SWITCH), t("Use login"), true)
                                })
                                .inner
                            })
                            .inner;
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("agy-switch:{}", prof.id), b.rect);
                        let tip = if agy_busy {
                            t("Keyring operation in progress…").to_string()
                        } else {
                            tf("Use {} for the shared device login. Open tabs keep their launch account labels.", &[&prof.id])
                        };
                        if b.on_hover_text(tip).clicked() {
                            row_action = Some((prof.id.clone(), RowAction::AgySwitch));
                        }
                        right = br.left() - 10.0;
                    } else if auth == AuthStatus::NotSignedIn {
                        let is_signing_in_agy = is_agy
                            && self
                                .agy_login_pending
                                .as_ref()
                                .is_some_and(|pending| pending.profile_id == prof.id);
                        let label = if is_signing_in_agy { t("Signing in…") } else { t("Sign in") };
                        let bw = kit::button_width(ui, Some(icons::KEY), label, None, true);
                        let br = Rect::from_min_size(pos2(right - bw, cy - 11.0), vec2(bw, 22.0));
                        let b = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(br), |ui| {
                                ui.add_enabled_ui(!(is_agy && agy_busy), |ui| {
                                    kit::button_ex(ui, kit::Kind::Ghost, Some(icons::KEY), label, true)
                                })
                                .inner
                            })
                            .inner;
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("profile-signin:{}", prof.id), b.rect);
                        let tip = if is_agy && agy_busy {
                            t("Keyring operation in progress…").to_string()
                        } else if is_signing_in_agy {
                            t("Complete sign-in in your browser window (click to retry)").to_string()
                        } else if is_agy && agy_count > 1 {
                            tf("Back up active Antigravity account to vault and sign in to {}", &[&prof.id])
                        } else {
                            tf("Sign in to {}", &[&prof.id])
                        };
                        if b.on_hover_text(tip).clicked() {
                            row_action = Some((prof.id.clone(), RowAction::SignIn));
                        }
                        right = br.left() - 10.0;
                    } else if let Some(left) = self.settings_codex_switch(ui, &profiles, prof, &rt, pos2(right, cy)) {
                        right = left;
                    } else {
                        let (auth_text, auth_c) = if is_active_agy && agy_count > 1 {
                            if agy_busy {
                                (t("Switching…"), p.info)
                            } else {
                                (t("Device login"), p.ok)
                            }
                        } else {
                            match auth {
                                AuthStatus::SignedIn => (t("Signed in"), p.ok),
                                AuthStatus::ApiKey => (t("API key"), p.text_muted),
                                AuthStatus::NotSignedIn | AuthStatus::Unknown => ("", p.text_faint),
                            }
                        };
                        if !auth_text.is_empty() {
                            let g = galley(ui, auth_text, FontId::proportional(style::SMALL), auth_c, None, 16.0);
                            right -= g.size().x;
                            ui.painter().galley(pos2(right, cy - 8.0), g, auth_c);
                            right -= 10.0;
                        }
                    }
                    let eff_state = rt.effective_state(now);
                    let exhausted = auth != AuthStatus::NotSignedIn && rt.is_quota_exhausted(prof, now_unix);
                    let mut x = avatar.right() + 10.0;
                    let left_clip = Rect::from_min_max(pos2(x, r1.top()), pos2(right.max(x), r1.bottom())).intersect(ui.clip_rect());
                    let lp = ui.painter().with_clip_rect(left_clip);
                    let id_c = if prof.enabled { p.text } else { p.text_faint };
                    let idg = galley(ui, &prof.id, style::mono_semibold(style::DATA), id_c, None, 14.0);
                    let id_rect = Rect::from_min_size(pos2(x, cy - 7.0), idg.size());
                    lp.galley(id_rect.min, idg, id_c);
                    let id_tip = if is_active_agy {
                        t("Active in OS keyring (gemini / antigravity)").to_string()
                    } else if is_inactive_saved_agy {
                        t("Use this device login to read its current quota.").to_string()
                    } else if is_agy {
                        t("Not signed in yet (click Sign in to add this account)").to_string()
                    } else {
                        tf("Sign-in folder: {}", &[&dir])
                    };
                    ui.interact(id_rect.intersect(left_clip), egui::Id::new(("profile-id", &prof.id)), Sense::hover()).on_hover_text(id_tip);
                    x = id_rect.right() + 10.0;
                    let pill_w = if is_inactive_saved_agy {
                        saved_vault_pill_width(ui.painter())
                    } else {
                        profile_pill_width(ui.painter(), eff_state, prof.enabled, auth, exhausted, &p)
                    };
                    let plan = self.profile_display_plan(prof, &rt);
                    let plan_w = plan.as_ref().map_or(0.0, |s| ui.painter().layout_no_wrap(s.to_uppercase(), style::mono(style::DATA), p.accent_text).size().x + 12.0 + 10.0);
                    let hint = self.profile_display_identity(prof, &rt).unwrap_or_default();
                    let hint_room = right - x - plan_w - pill_w - 10.0;
                    if hint_room > 24.0 && !hint.is_empty() {
                        let mut job = egui::text::LayoutJob::simple_singleline(hint, FontId::proportional(style::SMALL), p.text_faint);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(hint_room);
                        let g = ui.painter().layout_job(job);
                        let gw = g.size().x;
                        lp.galley(pos2(x, cy - g.size().y / 2.0), g, p.text_faint);
                        x += gw + 10.0;
                    }
                    if let Some(plan) = &plan
                        && x + plan_w + pill_w <= right
                    {
                        let b = paint_plan_badge(&lp, pos2(x, cy), plan, 18.0, &p);
                        x = b.right() + 10.0;
                    }
                    if x + pill_w <= right {
                        if is_inactive_saved_agy {
                            paint_saved_vault_pill(&lp, pos2(x, cy), &p, dark);
                        } else {
                            paint_profile_pill(&lp, pos2(x, cy), eff_state, prof.enabled, auth, exhausted, &p, dark);
                        }
                    }
                    // The ⋯ menu.
                    let has_inline_signin = !is_inactive_saved_agy && auth == AuthStatus::NotSignedIn;
                    egui::Popup::menu(&more_resp).align(egui::RectAlign::BOTTOM_END).width(240.0).show(|ui| {
                        kit::menu_body(ui);
                        ui.set_min_width(220.0);
                        if is_active_agy
                            && ui
                                .add_enabled_ui(!agy_busy, |ui| {
                                    kit::menu_item(ui, Some(icons::FLOPPY_DISK), t("Save snapshot to keyring"), None, false)
                                })
                                .inner
                                .clicked()
                        {
                            row_action = Some((prof.id.clone(), RowAction::AgySave));
                        }
                        if is_active_agy
                            && open_agy_chats > 0
                            && kit::menu_item(ui, Some(icons::ARROWS_CLOCKWISE), t("Reconnect open Antigravity chats"), None, false).clicked()
                        {
                            row_action = Some((prof.id.clone(), RowAction::AgyRestartChats));
                        }
                        if matches!(rt.state, ProfileState::RateLimited | ProfileState::Cooldown)
                            && kit::menu_item(ui, Some(icons::ARROW_COUNTER_CLOCKWISE), t("Clear cooldown"), None, false).clicked()
                        {
                            row_action = Some((prof.id.clone(), RowAction::Clear));
                        }
                        if (!is_agy || is_active_agy)
                            && kit::menu_item(ui, Some(icons::PLUGS_CONNECTED), t("Test connection"), None, false).clicked()
                        {
                            row_action = Some((prof.id.clone(), RowAction::Test));
                        }
                        if !has_inline_signin {
                            let sign = if auth == AuthStatus::SignedIn { t("Sign in again") } else { t("Sign in") };
                            if ui
                                .add_enabled_ui(!(is_agy && agy_busy), |ui| {
                                    kit::menu_item(ui, Some(icons::KEY), sign, None, false)
                                })
                                .inner
                                .clicked()
                            {
                                row_action = Some((prof.id.clone(), RowAction::SignIn));
                            }
                        }
                        let edit = kit::menu_item(ui, Some(icons::PENCIL_SIMPLE), t("Edit…"), None, false);
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("profile-edit:{}", prof.id), edit.rect);
                        if edit.clicked() {
                            row_action = Some((prof.id.clone(), RowAction::Edit));
                        }
                        kit::menu_sep(ui);
                        let reason = self.profile_delete_blocker(prof, &profiles);
                        let can_delete = reason.is_none();
                        let del = ui.add_enabled_ui(can_delete, |ui| kit::menu_item(ui, Some(icons::TRASH), t("Delete…"), None, can_delete)).inner;
                        #[cfg(debug_assertions)]
                        if can_delete { crate::devtest::record(format!("profile-remove:{}", prof.id), del.rect); }
                        let del = if let Some(reason) = reason { del.on_disabled_hover_text(reason) } else { del };
                        if del.clicked() {
                            row_action = Some((prof.id.clone(), RowAction::Delete));
                        }
                    });

                    // Row 2: the usage windows (including native multi-group quotas), under the avatar.
                    let indent = 56.0;
                    let room = w - indent;
                    if auth != AuthStatus::NotSignedIn && is_active_agy && rt.fresh_quota(now_unix) && !rt.usage.quota_groups.is_empty() {
                        for grp in &rt.usage.quota_groups {
                            let group_meters = group_meters(grp, now_unix);
                            if group_meters.is_empty() {
                                continue;
                            }
                            let (gr, _) = ui.allocate_exact_size(vec2(w, 14.0), Sense::hover());
                            let gg = galley(ui, &grp.name, style::medium(style::LABEL), p.text_muted, None, 14.0);
                            ui.painter().galley(pos2(gr.left() + indent, gr.top()), gg, p.text_muted);
                            let (r2, _) = ui.allocate_exact_size(vec2(w, 14.0), Sense::hover());
                            let rest: f32 = group_meters.iter().map(|m| meter_rest(ui.painter(), m, 36.0)).sum::<f32>()
                                + 24.0 * (group_meters.len() - 1) as f32;
                            let bars = group_meters.len().max(1);
                            let bar_w = ((room - rest) / bars as f32).clamp(40.0, 120.0);
                            let mut x = r2.left() + indent;
                            let painter = ui.painter().with_clip_rect(r2.intersect(ui.clip_rect()));
                            for m in &group_meters {
                                x += paint_meter(&painter, pos2(x, r2.center().y), m, bar_w, 5.0, 36.0, true, &p) + 24.0;
                            }
                        }
                    } else if meters.is_empty() {
                        let (r2, _) = ui.allocate_exact_size(vec2(w, 14.0), Sense::hover());
                        let msg = if is_inactive_saved_agy {
                            t("Use this device login to read its current quota.")
                        } else if auth == AuthStatus::NotSignedIn {
                            t("Sign in to use this account")
                        } else if self.codex_polling.contains(&prof.id) {
                            t("Checking usage…")
                        } else if !rt.fresh_quota(now_unix) {
                            t("Live quota unavailable")
                        } else {
                            t("No usage reported yet")
                        };
                        let g = galley(ui, msg, style::mono(style::DATA), p.text_ghost, None, 14.0);
                        ui.painter().galley(pos2(r2.left() + indent, r2.top()), g, p.text_ghost);
                    } else {
                        let (r2, _) = ui.allocate_exact_size(vec2(w, 14.0), Sense::hover());
                        let rest: f32 = meters.iter().map(|m| meter_rest(ui.painter(), m, 36.0)).sum::<f32>() + 24.0 * (meters.len() - 1) as f32;
                        let bars = meters.iter().filter(|m| m.pct.is_some()).count().max(1);
                        let bar_w = ((room - rest) / bars as f32).clamp(40.0, 120.0);
                        let mut x = r2.left() + indent;
                        let painter = ui.painter().with_clip_rect(r2.intersect(ui.clip_rect()));
                        for m in &meters {
                            x += paint_meter(&painter, pos2(x, r2.center().y), m, bar_w, 5.0, 36.0, true, &p) + 24.0;
                        }
                    }
                    // A connection test's answer.
                    if let Some(conn) = &rt.connection {
                        let (msg, c) = match conn {
                            ConnectionTest::Testing(_) => (t("Testing connection…").to_string(), p.info),
                            ConnectionTest::Ok(m) => (m.clone(), p.ok),
                            ConnectionTest::Err(e) => (e.clone(), p.err),
                        };
                        ui.horizontal(|ui| {
                            ui.add_space(indent);
                            text(ui, &msg, style::mono(style::DATA), c, 14.0, true);
                        });
                    }
                    // Delete asks first, here in the row.
                    if confirm.as_deref() == Some(prof.id.as_str()) {
                        ui.horizontal(|ui| {
                            ui.add_space(indent);
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let del_msg = if is_agy {
                                tf("Delete {}? Its saved OS keyring vault entry will be removed.", &[&prof.id])
                            } else {
                                tf("Delete {}? Its sign-in folder stays on this computer.", &[&prof.id])
                            };
                            text(ui, &del_msg, FontId::proportional(style::SMALL), p.text, 16.0, true);
                        });
                        ui.horizontal(|ui| {
                            if kit::button_ex(ui, kit::Kind::Ghost, None, t("Cancel"), true).clicked() {
                                confirm = None;
                            }
                            let d = kit::button_ex(ui, kit::Kind::DangerFilled, Some(icons::TRASH), t("Delete"), true);
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("profile-delete:{}", prof.id), d.rect);
                            if d.clicked() {
                                delete_id = Some(prof.id.clone());
                                confirm = None;
                            }
                        });
                    }
                });
                row_rects.push(resp.response.rect);
            }
        });
        let table_rect = table.rect;

        // Dragging: a line where the account would land and the account under the pointer.
        if let Some(from) = dragging {
            let cancel = !ui.input(|i| i.focused);
            if cancel {
                ui.data_mut(|d| d.remove::<usize>(drag_id));
            } else {
                let pointer_pos = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
                let still_down = ui.input(|i| i.pointer.primary_down());
                if let Some(pos) = pointer_pos {
                    let in_zone = table_rect.expand(40.0).contains(pos);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    let slot = row_rects.iter().position(|r| pos.y < r.center().y).unwrap_or(row_rects.len());
                    let line_y = if slot == 0 {
                        row_rects.first().map_or(table_rect.top(), |r| r.top())
                    } else if slot >= row_rects.len() {
                        row_rects.last().map_or(table_rect.bottom(), |r| r.bottom())
                    } else {
                        row_rects[slot].top()
                    };
                    if in_zone && slot != from && slot != from + 1 {
                        let x0 = table_rect.left() + 10.0;
                        let x1 = table_rect.right() - 10.0;
                        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("profiles-drop-line")));
                        painter.hline(x0..=x1, line_y, Stroke::new(2.0, p.accent));
                        painter.circle_filled(pos2(x0, line_y), 3.5, p.accent);
                        painter.circle_filled(pos2(x1, line_y), 3.5, p.accent);
                    }
                    if let Some(prof) = profiles.get(shown[from]) {
                        egui::Area::new(egui::Id::new("profiles-drag-ghost"))
                            .order(egui::Order::Tooltip)
                            .interactable(false)
                            .fixed_pos(pos + vec2(14.0, -14.0))
                            .show(ui.ctx(), |ui| {
                                egui::Frame::NONE
                                    .fill(p.menu)
                                    .stroke(Stroke::new(1.0, p.accent))
                                    .corner_radius(CornerRadius::same(7))
                                    .inner_margin(egui::Margin::symmetric(10, 5))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let (mr, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                                            paint_agent_tile(ui.painter(), mr, Some(prof.agent), "", &p);
                                            ui.label(RichText::new(&prof.id).font(style::mono_semibold(style::DATA)).color(p.text));
                                        });
                                    });
                            });
                    }
                    if !still_down {
                        if in_zone {
                            let target = if slot > from { slot - 1 } else { slot };
                            if target != from && target < shown.len() {
                                drag_reorder = Some((from, target));
                            }
                        }
                        ui.data_mut(|d| d.remove::<usize>(drag_id));
                    }
                } else if !still_down {
                    ui.data_mut(|d| d.remove::<usize>(drag_id));
                }
            }
        }

        if let Some((id, action)) = row_action {
            match action {
                RowAction::Clear => self.actions.push(Action::ClearProfileCooldown(id)),
                RowAction::Test => self.actions.push(Action::TestProfile(id)),
                RowAction::SignIn => self.actions.push(Action::LoginProfile(id)),
                RowAction::AgySwitch => self.actions.push(Action::AgySwitchAccount(id)),
                RowAction::AgySave => self.actions.push(Action::AgySaveAccount(id)),
                RowAction::AgyRestartChats => self.actions.push(Action::AgyRestartChats),
                RowAction::Edit => {
                    if let Some(prof) = profiles.iter().find(|x| x.id == id) {
                        self.profile_draft = Some(ProfileDraft::from_profile(prof));
                        ui.data_mut(|d| d.insert_temp(egui::Id::new("profile-editor-scroll"), true));
                    }
                }
                RowAction::Delete => confirm = Some(id),
            }
        }
        ui.data_mut(|d| match &confirm {
            Some(c) => {
                d.insert_temp(confirm_id, c.clone());
            }
            None => d.remove::<String>(confirm_id),
        });
        if let Some((from, to)) = drag_reorder {
            self.ensure_mutable_profiles();
            self.settings.profiles.sort_by_key(|x| (x.fallback_order, x.id.clone()));
            let slots: Vec<_> = self.settings.profiles.iter().enumerate()
                .filter(|(_, p)| profiles::supports_profile(p.agent) && filter.is_none_or(|a| a == p.agent))
                .map(|(i, _)| i).collect();
            if from < slots.len() && to < slots.len() && from != to {
                reorder(&mut self.settings.profiles, &slots, from, to);
                for (i, p_item) in self.settings.profiles.iter_mut().enumerate() {
                    p_item.fallback_order = (i + 1) as u32;
                }
                self.settings_changed();
                self.push_companion_now();
            }
        }
        if let Some(id) = toggle_enabled {
            self.ensure_mutable_profiles();
            if let Some(slot) = self.settings.profiles.iter_mut().find(|x| x.id == id) {
                slot.enabled = !slot.enabled;
                self.settings_changed();
                self.recompute_usage_totals();
                self.push_companion_now();
            }
        }
        if let Some(id) = delete_id {
            self.delete_profile(&id);
        }
    }

    fn profile_has_session(&self, id: &str) -> bool {
        self.panes.values().any(|p| p.active_profile.as_deref() == Some(id)
            && (p.tracker.agent.is_some() || p.resume.is_some() || p.has_pending_command() || self.team.link(p.id).is_some()))
    }

    fn profile_delete_blocker(&self, pr: &AgentProfile, profiles: &[AgentProfile]) -> Option<&'static str> {
        if profiles.len() <= 1 {
            return Some(t("At least one account is needed"));
        }
        if self.automations.iter().any(|a| a.profile_id.as_ref() == Some(&pr.id)) {
            return Some(t("Reassign automations using this account first."));
        }
        if self.profile_has_session(&pr.id) {
            return Some(t("Switch or close the sessions using this account before deleting it."));
        }
        if self.agy_vault_busy || (pr.agent == AgentKind::Antigravity && self.agy_login_pending.is_some()) {
            return Some(t("Wait for the device login change to finish."));
        }
        if pr.agent == AgentKind::Antigravity && self.is_agy_profile_active(&pr.id)
            && profiles.iter().any(|p| p.agent == AgentKind::Antigravity && p.id != pr.id)
        {
            return Some(t("Use another Antigravity login before deleting the device account."));
        }
        None
    }

    fn delete_profile(&mut self, id: &str) {
        self.ensure_mutable_profiles();
        let Some(pr) = self.settings.profiles.iter().find(|p| p.id == id) else { return };
        if let Some(reason) = self.profile_delete_blocker(pr, &self.settings.profiles) {
            self.toast(reason.into());
            return;
        }
        if pr.agent == AgentKind::Antigravity {
            self.agy_delete_vault_entry(id.to_string());
            return;
        }
        self.finish_profile_delete(id);
    }

    pub(crate) fn finish_profile_delete(&mut self, id: &str) {
        if let Some(p) = self.profile_by_id(id) {
            self.delete_profile_sdk_cache(p.agent, id);
            if let Some(value) = &p.api_key && !self.settings.profiles.iter().any(|q| q.id != id && q.api_key.as_ref() == Some(value))
                && let Err(e) = crate::profile_secrets::remove(value) {
                self.toast_err(e);
            }
        }
        self.settings.profiles.retain(|x| x.id != id);
        self.profiles_rt.remove(id);
        for pane in self.panes.values_mut() {
            if pane.active_profile.as_deref() == Some(id) {
                pane.active_profile = None;
            }
            if pane.rate_limit.as_ref().is_some_and(|b| b.from_profile == id) {
                pane.rate_limit = None;
            }
        }
        for proj in &mut self.projects {
            proj.recent_chats.retain(|s| s.profile_id.as_deref() != Some(id));
            if proj.active_profile.as_deref() == Some(id) {
                proj.active_profile = None;
            }
        }
        for list in self.project_sessions.values_mut() {
            list.retain(|item| item.profile_id.as_deref() != Some(id));
        }
        self.sessions_scan_at.clear();
        if self.profile_draft.as_ref().and_then(|d| d.editing_id.as_deref()) == Some(id) {
            self.profile_draft = None;
        }
        self.settings_changed();
        self.recompute_usage_totals();
        self.force_usage_refresh_now(&self.ctx.clone(), false);
        self.push_companion_now();
        self.toast(tf("Removed account {}.", &[id]));
    }

    /// Centered Slate pop-up modal for adding or editing an account (rendered over Settings).
    pub(super) fn profile_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.profile_draft.clone() else { return };
        let dark = ctx.global_style().visuals.dark_mode;
        let p = style::palette(dark);
        let mut save = false;
        let mut cancel = false;
        let existing = self.effective_profiles();
        let sanitized_id = profiles::sanitize_id(draft.id.trim());
        let id_empty = draft.id.trim().is_empty();
        let id_dup = !id_empty && (existing.iter().any(|x| x.id == sanitized_id && draft.editing_id.as_deref() != Some(x.id.as_str()))
            || self.pending_agy_rename.as_ref().is_some_and(|pr| pr.id == sanitized_id));
        let single_folder = !profiles::supports_multi_profile(draft.agent);
        if single_folder {
            draft.use_default_auth = true;
            draft.config_dir.clear();
        }
        let title = match &draft.editing_id {
            Some(id) => tf("Edit {}", &[id]),
            None => t("New account").to_string(),
        };
        let sub = if draft.editing_id.is_some() {
            t("Update this account's name, limits, or credentials.")
        } else {
            t("Sign in and track usage separately for this agent.")
        };
        let ok = !id_empty && !id_dup;
        let body_h = (ctx.content_rect().height() - 190.0).clamp(260.0, 560.0);

        let modal_id = egui::Id::new("profile-editor-modal");
        if !egui::Popup::is_any_open(ctx) {
            ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, modal_id));
        }
        let modal = egui::Modal::new(modal_id)
            .frame(super::dialogs::frame(ctx))
            .backdrop_color(super::dialogs::scrim(dark))
            .show(ctx, |ui| {
                super::dialogs::begin(ui, 580.0);
                if super::dialogs::header(ui, icons::USER_CIRCLE, p.accent, &title, Some(sub)) {
                    cancel = true;
                }
                super::dialogs::body(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("profile-editor-scroll")
                        .max_height(body_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            card(ui, "", |c| {
                                let agent_picker = |ui: &mut Ui, draft: &mut ProfileDraft| {
                                    let providers = [
                                        (AgentKind::Claude, "Claude Code"),
                                        (AgentKind::Codex, "Codex"),
                                        (AgentKind::Devin, "Devin CLI"),
                                        (AgentKind::Antigravity, "Antigravity CLI"),
                                    ];
                                    let names: Vec<&str> = providers.iter().map(|(_, n)| *n).collect();
                                    let cur = providers.iter().find(|(k, _)| *k == draft.agent).map_or("Claude Code", |(_, n)| *n);
                                    if let Some(i) = kit::select(ui, "prof-agent", cur, &names, 165.0) {
                                        let new_agent = providers[i].0;
                                        if new_agent != draft.agent {
                                            // A new account's suggested id and name follow the agent (claude2 → chatgpt2 → agy1).
                                            if draft.editing_id.is_none() {
                                                let (old_id, old_name) = ProfileDraft::suggest_id_and_name(draft.agent, &existing);
                                                let (nid, nname) = ProfileDraft::suggest_id_and_name(new_agent, &existing);
                                                if draft.id == old_id || draft.id.trim().is_empty() {
                                                    draft.id = nid;
                                                }
                                                if draft.name == old_name || draft.name.trim().is_empty() {
                                                    draft.name = nname;
                                                }
                                                let has_default = existing
                                                    .iter()
                                                    .any(|p| p.agent == new_agent && p.use_default_auth);
                                                draft.use_default_auth =
                                                    !profiles::supports_multi_profile(new_agent) || !has_default;
                                                draft.config_dir.clear();
                                            }
                                            draft.api_key.clear();
                                            draft.reveal_key = false;
                                            draft.protect_key = true;
                                            draft.agent = new_agent;
                                            if !profiles::supports_multi_profile(new_agent) {
                                                draft.use_default_auth = true;
                                                draft.config_dir.clear();
                                            }
                                        }
                                    }
                                };
                                let agent_note = if draft.agent == AgentKind::Antigravity {
                                    t("1 active login in OS keyring; extra accounts stay in keyring vault until switched.")
                                } else if draft.agent == AgentKind::Devin {
                                    t("Uses the local Devin sign-in. Check session credits and ACUs with /usage in Devin.")
                                } else if draft.use_default_auth {
                                    t("Uses your default CLI sign-in folder automatically.")
                                } else {
                                    t("Uses an isolated profile folder automatically so accounts stay separate.")
                                };
                                c.row(t("Agent"), agent_note, |ui| {
                                    agent_picker(ui, &mut draft);
                                });
                                let edit_id = |ui: &mut Ui| {
                                    let field = mono_field(ui, egui::Id::new("prof-id"), &mut draft.id, "claude2", 140.0, false);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record("profile-id-field", field.rect);
                                    field.on_hover_text(t("A short name for panes and menus."));
                                };
                                if id_dup {
                                    c.row_note(t("Account id"), t("Another account has this id."), p.err, edit_id);
                                } else {
                                    c.row(t("Account id"), t("A short name for panes and menus."), edit_id);
                                }
                                c.row(t("Name"), "", |ui| {
                                    kit::field(ui, egui::Id::new("prof-name"), &mut draft.name, None, "Claude 2", 200.0, false);
                                });
                                if crate::profile_secrets::key_name(draft.agent).is_some() {
                                    let message = if draft.protect_key {
                                        t("Native chats only. Use the system keyring or enter op://vault/item/field for 1Password.")
                                    } else {
                                        t("A plain API key is saved in local settings. Enable to move it to the system keyring.")
                                    };
                                    c.row(t("Protect API key"), message, |ui| {
                                        kit::switch(ui, &mut draft.protect_key);
                                    });
                                }
                                c.row(t("API key"), t("Optional. Clear to use CLI sign-in."), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let field = key_field(ui, egui::Id::new("prof-key"), &mut draft.api_key, draft.reveal_key, 200.0);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record("profile-key", field.rect);
                                    field.on_hover_text(t("Replace this value to change the credential."));
                                    if kit::icon_button_ex(ui, icons::EYE, t("Show/Hide Key"), draft.reveal_key, 28.0).clicked() {
                                        draft.reveal_key = !draft.reveal_key;
                                    }
                                });
                                c.row(t("Extra environment"), t("KEY=value, one per line. Stored as plain text."), |ui| {
                                    mono_field(ui, egui::Id::new("prof-extra-env"), &mut draft.extra_env_text, "ANTHROPIC_BASE_URL=https://…", 236.0, true);
                                });
                                c.row(t("In the failover order"), t("Off: the account is kept but never picked."), |ui| {
                                    kit::switch(ui, &mut draft.enabled);
                                });
                            });
                        });
                });
                super::dialogs::footer_left(
                    ui,
                    super::dialogs::esc_hint,
                    |ui| {
                        let label = if draft.editing_id.is_some() { t("Save account") } else { t("Add account") };
                        let s = ui.add_enabled_ui(ok, |ui| kit::button_ex(ui, kit::Kind::Primary, None, label, false)).inner;
                        #[cfg(debug_assertions)]
                        crate::devtest::record("profile-save", s.rect);
                        if s.clicked() {
                            save = true;
                        }
                        if kit::secondary(ui, None, t("Cancel")).clicked() {
                            cancel = true;
                        }
                    },
                );
            });
        #[cfg(debug_assertions)]
        crate::devtest::record("profile-editor-modal", modal.response.rect);
        if modal.should_close() {
            cancel = true;
        }

        if cancel {
            self.profile_draft = None;
        } else if save && ok {
            if (self.agy_vault_busy || self.agy_login_pending.is_some())
                && (draft.agent == AgentKind::Antigravity || existing.iter().any(|p| {
                    p.agent == AgentKind::Antigravity && Some(&p.id) == draft.editing_id.as_ref()
                }))
            {
                self.toast(t("Wait for the device login change to finish.").into());
                return;
            }
            self.ensure_mutable_profiles();
            let saved_agent = draft.agent;
            let editing = draft.editing_id.clone();
            let previous = existing.iter().find(|p| Some(&p.id) == editing.as_ref()).and_then(|p| p.api_key.clone());
            let key = draft.api_key.trim();
            if !key.is_empty() {
                let protected = crate::profile_secrets::protected(key);
                if let Some(name) = crate::profile_secrets::key_name(draft.agent) {
                    if protected || draft.protect_key {
                        if draft.extra_env_text.lines().any(|s| s.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(name))) {
                            self.toast_err(t("Remove the duplicate API key from Extra environment.").into());
                            return;
                        }
                        match crate::profile_secrets::store(key) {
                            Ok(reference) => draft.api_key = reference,
                            Err(e) => { self.toast_err(e); return; }
                        }
                    }
                } else if protected {
                    self.toast_err(t("Protected keys require a Codex or Claude native chat.").into());
                    return;
                }
            }
            let in_use = editing.as_deref().is_some_and(|id| self.profile_has_session(id));
            let next_order = self.settings.profiles.iter().map(|x| x.fallback_order).max().unwrap_or(0).saturating_add(1);
            if let Some(old_id) = editing
                && let Some(slot) = self.settings.profiles.iter_mut().find(|x| x.id == old_id)
            {
                if slot.agent != draft.agent && [slot.agent, draft.agent].contains(&AgentKind::Antigravity) {
                    self.toast(t("Add a separate account to change providers. Antigravity uses the device login.").into());
                    return;
                }
                let order = slot.fallback_order;
                let mut updated = draft.into_profile(order);
                let is_agy = updated.agent == AgentKind::Antigravity;
                let new_id = updated.id.clone();
                // An isolated folder defaults to profiles/<id>. A rename must keep using the
                // same login and history rather than silently creating a new, empty directory.
                if old_id != new_id && slot.agent == updated.agent && !slot.use_default_auth && !updated.use_default_auth
                    && !profiles::has_custom_config_dir(slot) && !profiles::has_custom_config_dir(&updated)
                {
                    updated.config_dir = Some(profiles::resolved_config_dir(slot, &crate::paths::home_dir(), crate::paths::data_dir()));
                }
                let home = crate::paths::home_dir();
                let data = crate::paths::data_dir();
                let login_changed = slot.agent != updated.agent || slot.api_key != updated.api_key || slot.extra_env != updated.extra_env
                    || profiles::resolved_config_dir(slot, &home, data) != profiles::resolved_config_dir(&updated, &home, data);
                if login_changed {
                    if in_use {
                        self.toast(t("Switch or close the sessions using this account before changing its login.").into());
                        return;
                    }
                    updated.cached_email = None;
                    updated.cached_plan = None;
                }
                if old_id != new_id && is_agy {
                    self.profile_draft = None;
                    self.agy_rename_vault_entry(old_id, updated);
                    return;
                }
                if login_changed {
                    self.profiles_rt.remove(&old_id);
                }
                *slot = updated;
                if old_id != new_id {
                    self.rename_profile_refs(&old_id, &new_id);
                }
            } else {
                let mut new_prof = draft.into_profile(next_order);
                if !new_prof.use_default_auth && !profiles::has_custom_config_dir(&new_prof) {
                    let data = crate::paths::data_dir();
                    let home = crate::paths::home_dir();
                    let root = profiles::resolved_config_dir(&new_prof, &home, data);
                    if self.settings.profiles.iter().any(|p| profiles::resolved_config_dir(p, &home, data) == root) {
                        new_prof.config_dir = Some(data.join("profiles").join(crate::companion::random_token(24)));
                    }
                }
                if new_prof.agent == AgentKind::Antigravity && self.active_agy_profile_id().is_some() {
                    self.agy_unauthenticated.insert(new_prof.id.clone());
                    let rt = self.profiles_rt.entry(new_prof.id.clone()).or_default();
                    rt.usage.signed_in = Some(false);
                }
                self.settings.profiles.push(new_prof);
            }
            if let Some(value) = previous
                && !self.settings.profiles.iter().any(|q| q.api_key.as_ref() == Some(&value))
                && let Err(e) = crate::profile_secrets::remove(&value) {
                self.toast_err(e);
            }
            self.profile_draft = None;
            reset_view(ctx);
            select_provider(ctx, Some(saved_agent));
            self.finish_profile_save(ctx);
        } else {
            self.profile_draft = Some(draft);
        }
    }

    pub(crate) fn finish_profile_save(&mut self, ctx: &egui::Context) {
        self.settings_changed();
        self.recompute_usage_totals();
        self.force_usage_refresh_now(ctx, false);
        self.push_companion_now();
        self.toast_ok(t("Account saved.").into());
    }

    /// An account's id changed: every pane, project and session that pointed to the old one
    /// follows.
    pub(crate) fn rename_profile_refs(&mut self, old_id: &str, new_id: &str) {
        if let Some(p) = self.profile_by_id(new_id) {
            self.rename_profile_sdk_cache(p.agent, old_id, new_id);
        }
        self.team.rename_profile(old_id, new_id);
        if let Some(mut rt) = self.profiles_rt.remove(old_id) {
            if matches!(rt.connection, Some(crate::profiles::ConnectionTest::Testing(_))) {
                rt.connection = None;
            }
            self.profiles_rt.insert(new_id.to_string(), rt);
        }
        for pane in self.panes.values_mut() {
            if pane.active_profile.as_deref() == Some(old_id) {
                pane.active_profile = Some(new_id.to_string());
            }
            if let Some(b) = &mut pane.rate_limit {
                if b.from_profile == old_id { b.from_profile = new_id.to_string(); }
                if b.auto_switched_to.as_deref() == Some(old_id) { b.auto_switched_to = Some(new_id.to_string()); }
            }
        }
        for proj in &mut self.projects {
            if proj.active_profile.as_deref() == Some(old_id) {
                proj.active_profile = Some(new_id.to_string());
            }
            for entry in &mut proj.recent_chats {
                if entry.profile_id.as_deref() == Some(old_id) { entry.profile_id = Some(new_id.into()); }
            }
        }
        let mut renamed = false;
        for automation in &mut self.automations {
            if automation.profile_id.as_deref() == Some(old_id) {
                automation.profile_id = Some(new_id.to_string());
                renamed = true;
            }
        }
        if renamed {
            self.mark_automations_dirty();
        }
        for list in self.project_sessions.values_mut() {
            for item in list {
                if item.profile_id.as_deref() == Some(old_id) {
                    item.profile_id = Some(new_id.to_string());
                }
            }
        }
        self.sessions_scan_at.clear();
    }

    /// "Active sessions" (agents running now, with their account) and "Recent events" (the
    /// failover log).
    fn sessions_and_events(&mut self, ui: &mut Ui, search: &str) {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let provider = account_filter(ui.ctx()).filter(|_| search.trim().is_empty());
        let profiles = self.effective_profiles();
        let agent_for = |id: &str| profiles.iter().find(|pr| pr.id == id).map(|pr| pr.agent);
        let mut sessions: Vec<_> = self
            .panes
            .values()
            .filter(|x| x.is_live() && (x.tracker.agent.is_some() || x.active_profile.is_some()))
            .filter(|x| provider.is_none_or(|a| x.tracker.agent.or_else(|| x.active_profile.as_deref().and_then(agent_for)) == Some(a)))
            .map(|x| {
                let task = x.task.clone().or_else(|| x.tracker.message.clone());
                (x.id, self.project_label(x.project), x.label(), x.active_profile.clone(), x.tracker.status, status::age(x.tracker.since), task)
            })
            .collect();
        sessions.sort_by_key(|x| x.0);
        let labels: Vec<(String, String)> = sessions.iter().map(|s| (s.1.clone(), s.2.clone())).collect();
        let mut wanted: Vec<(&str, &str)> = labels.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        wanted.push((t("Active sessions"), ""));
        let mut focus = None;
        section(ui, search, Some(t("Active sessions")), None, &wanted, |c| {
            if sessions.is_empty() {
                c.block(&[], egui::Margin::symmetric(16, 12), |ui| {
                    text(ui, t("No agents are running now."), FontId::proportional(style::SMALL), p.text_faint, 16.0, false);
                });
            }
            for (pane, project, label, prof, st, age, task) in &sessions {
                let mut note = format!("{label} · {age}");
                if let Some(tk) = task {
                    note.push_str(&format!(" · {tk}"));
                }
                c.row(project, &note, |ui| {
                    if let Some(pr) = prof {
                        let g = ui.painter().layout_no_wrap(pr.to_uppercase(), style::mono(style::DATA), p.accent_text);
                        let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 18.0), Sense::hover());
                        paint_plan_badge(ui.painter(), r.left_center(), pr, 18.0, &p);
                    }
                    let st_text = status::text(*st);
                    let w = kit::state_pill_width(ui.painter(), *st, &st_text);
                    let (r, _) = ui.allocate_exact_size(vec2(w, kit::PILL_H), Sense::hover());
                    kit::paint_state_pill(ui.painter(), r.left_center(), *st, &st_text, &p, dark);
                    if kit::button_ex(ui, kit::Kind::Secondary, None, t("Open"), true).clicked() {
                        focus = Some(*pane);
                    }
                });
            }
        });
        if let Some(pane) = focus {
            self.dialog = None;
            self.actions.push(Action::FocusPane(pane));
        }

        let wanted = [(t("Recent events"), "")];
        section(ui, search, Some(t("Recent events")), None, &wanted, |c| {
            c.block(&[], egui::Margin::symmetric(16, 12), |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let mut events = self.agent_logs.iter().rev().filter(|entry| provider.is_none_or(|a| {
                    entry.profile.as_deref().and_then(agent_for)
                        .or_else(|| entry.pane.and_then(|id| self.panes.get(&id)?.tracker.agent)) == Some(a)
                })).take(20).peekable();
                if events.peek().is_none() {
                    text(ui, t("Nothing happened yet."), FontId::proportional(style::SMALL), p.text_faint, 16.0, false);
                }
                for entry in events {
                    let c = match entry.level {
                        LogLevel::Failover => p.ok,
                        LogLevel::Warn => p.warn,
                        LogLevel::Err => p.err,
                        LogLevel::Tool => p.info,
                        LogLevel::Info => p.text_muted,
                    };
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        text(ui, &entry.at.format("%H:%M:%S").to_string(), style::mono(style::DATA), p.text_faint, 16.0, false);
                        if let Some(pr) = &entry.profile {
                            text(ui, pr, style::mono_semibold(style::DATA), p.accent_text, 16.0, false);
                        }
                        text(ui, &entry.message, FontId::proportional(style::SMALL), c, 16.0, true);
                    });
                }
            });
        });
    }
}

/// A password field (the API key): dots unless shown.
fn key_field(ui: &mut Ui, id: egui::Id, key: &mut String, reveal: bool, width: f32) -> egui::Response {
    let p = style::pal(ui);
    let (rect, outer) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    if outer.clicked() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        ui.painter().rect_stroke(rect.expand(3.0), CornerRadius::same(10), Stroke::new(3.0, style::soft(p.accent, 0.25)), StrokeKind::Inside);
    }
    ui.painter().rect(rect, CornerRadius::same(7), p.inset, Stroke::new(1.0, if focused { p.accent } else { p.border_strong }), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(10.0, 1.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.add_sized(
        inner.size(),
        egui::TextEdit::singleline(key)
            .id(id)
            .char_limit(4_096)
            .password(!reveal)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(style::mono(12.0))
            .vertical_align(egui::Align::Center)
            .hint_text(RichText::new("sk-…").color(p.text_faint)),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn provider_reorder_preserves_interleaved_accounts() {
        let mut rows = ["a", "x", "b", "y", "c"];
        super::reorder(&mut rows, &[0, 2, 4], 0, 2);
        assert_eq!(rows, ["b", "x", "c", "y", "a"]);
        super::reorder(&mut rows, &[0, 2, 4], 2, 0);
        assert_eq!(rows, ["a", "x", "b", "y", "c"]);
    }
}
