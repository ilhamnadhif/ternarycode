//! Local, provider-level totals for delegated turns. Includes closed children.
use std::collections::BTreeMap;
use eframe::egui::{self, Align2, Rect, RichText, Sense, Ui, pos2, vec2};
use tc_core::model::WorkerMetrics;
use super::{kit, settings, style};
use crate::{app::App, i18n::{t, tf}};

fn price(row: &WorkerMetrics) -> String {
    if row.tokens > 0 && row.unpriced == row.tokens && row.usd == 0.0 {
        return t("Unpriced").into();
    }
    format!("${:.4}{}", row.usd, if row.unpriced > 0 { "+" } else { "" })
}

fn rate(row: &WorkerMetrics) -> String {
    let n = row.passed.saturating_add(row.failed);
    if n == 0 { return "—".into(); }
    format!("{:.0}%", row.passed as f64 * 100.0 / n as f64)
}

impl App {
    pub(super) fn agent_analytics(&self, ui: &mut Ui) {
        let p = style::pal(ui);
        let today = chrono::Local::now().date_naive();
        let key = ui.id().with("period");
        let mut index = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or(1);
        let periods = [t("Today"), t("7 days"), t("30 days")].map(|s| kit::Seg::new(s, s));
        if let Some(i) = kit::segmented(ui, &periods, index) {
            index = i;
            ui.data_mut(|d| d.insert_temp(key, i));
        }
        let days = [1, 7, 30][index];
        let mut summary = WorkerMetrics::default();
        let mut totals = BTreeMap::<_, WorkerMetrics>::new();
        let mut series = Vec::new();
        for ago in (0..days).rev() {
            let day = today - chrono::Days::new(ago);
            let mut daily = WorkerMetrics::default();
            if let Some(entries) = self.team.history.get(&day.to_string()) {
                for (provider, row) in entries {
                    totals.entry(*provider).or_default().add(row);
                    daily.add(row);
                }
            }
            summary.add(&daily);
            series.push((day, daily));
        }
        if totals.is_empty() {
            settings::raised(ui, 18, |ui| {
                ui.label(RichText::new(t("No delegated activity in this period")).font(style::semibold(15.0)));
                ui.add_space(6.0);
                ui.label(RichText::new(t("Ask a main chat to delegate a review. Completed reports and reported usage appear here, even after you close the child chats.")).color(p.text_muted));
            });
            return;
        }
        let stats = [
            (t("Tokens"), summary.tokens.to_string()),
            (t("Reported or estimated"), price(&summary)),
            (t("Completed turns"), summary.passed.to_string()),
            (t("Success rate"), rate(&summary)),
        ];
        let cols = if ui.available_width() >= 680.0 { 4 } else if ui.available_width() >= 340.0 { 2 } else { 1 };
        ui.add_space(10.0);
        for chunk in stats.chunks(cols) {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.columns(cols, |columns| {
                for (col, (label, value)) in columns.iter_mut().zip(chunk) {
                    settings::raised(col, 12, |ui| {
                        ui.label(RichText::new(*label).size(12.0).color(p.text_muted));
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(value).font(style::semibold(20.0))).truncate()).on_hover_text(value);
                    });
                }
            });
            ui.add_space(6.0);
        }
        if summary.unpriced > 0 {
            ui.add_space(8.0);
            ui.colored_label(p.warn, tf("{} tokens could not be priced. Set a rate for future tasks in General.", &[&summary.unpriced.to_string()]));
        }
        settings::gap(ui);
        if days > 1 {
            settings::raised(ui, 16, |ui| {
                settings::group_head(ui, t("Daily tokens"), Some(t("Local time")));
                ui.add_space(14.0);
                let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 126.0), Sense::hover());
                let step = area.width() / days as f32;
                let width = (step * 0.65).clamp(2.0, 42.0);
                let max = series.iter().map(|(_, r)| r.tokens).max().unwrap_or(0).max(1);
                for (i, (day, row)) in series.iter().enumerate() {
                    let cx = area.left() + step * (i as f32 + 0.5);
                    let hit = Rect::from_center_size(pos2(cx, area.center().y), vec2(step, area.height()));
                    let resp = ui.interact(hit, ui.id().with(("day", day)), Sense::hover());
                    let h = (96.0 * row.tokens as f32 / max as f32).max(2.0);
                    let ink = if resp.hovered() { p.accent_text } else if row.tokens == 0 { p.border_strong } else { p.accent };
                    ui.painter().rect_filled(Rect::from_min_size(pos2(cx-width/2.0, area.top()+96.0-h), vec2(width, h)), 3, ink);
                    if step >= 40.0 || (i+1) % (42.0/step).ceil() as usize == 0 {
                        let label = if step >= 40.0 { day.format("%d/%m") } else { day.format("%d") };
                        ui.painter().text(pos2(cx, area.bottom()-9.0), Align2::CENTER_CENTER, label.to_string(), style::medium(11.0), p.text_muted);
                    }
                    resp.on_hover_text(tf("{} · {} tokens · {}", &[&day.to_string(), &row.tokens.to_string(), &price(row)]));
                }
            });
        }
        settings::gap(ui);
        settings::group_head(ui, t("By provider"), None);
        settings::card(ui, "", |c| {
            for (agent, row) in totals {
                let label = tf("{} tokens · {} completed · {} unsuccessful", &[&row.tokens.to_string(), &row.passed.to_string(), &row.failed.to_string()]);
                c.row(agent.label(), &label, |ui| { ui.label(RichText::new(price(&row)).font(style::mono(13.0))); });
            }
        });
        ui.add_space(10.0);
        ui.label(RichText::new(t("Success counts completed reports among settled turns. Blocked, interrupted and unreported turns count as unsuccessful. Usage may arrive late.")).size(12.0).color(p.text_muted));
        #[cfg(debug_assertions)]
        crate::devtest::record("analytics-summary", ui.min_rect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_prices_and_no_results_are_not_zeroes() {
        let mut row = WorkerMetrics { tokens: 120, unpriced: 120, ..Default::default() };
        assert_eq!(price(&row), t("Unpriced"));
        assert_eq!(rate(&row), "—");
        row.add(&WorkerMetrics { tokens: 100, usd: 0.1, passed: 3, failed: 1, ..Default::default() });
        assert_eq!(price(&row), "$0.1000+");
        assert_eq!(rate(&row), "75%");
    }
}
