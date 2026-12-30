//! Shared list and reading layout for pull requests, merge requests and issues.
use super::{Asks, icons, kit, markup, style, t, tf};
use eframe::egui::{self, Align2, Color32, RichText, Sense, Stroke, Ui, pos2, vec2};
use tc_git::ship::{Checks, Forge, IssueComment, IssueDetail, PrDetail, PrState, RemoteIssue, RemotePr};

fn status(checks: Checks, p: &style::Palette) -> Option<(&'static str, Color32, &'static str)> {
    match checks {
        Checks::Passed => Some((icons::CHECK_CIRCLE, p.ok, t("Checks passed"))),
        Checks::Failed => Some((icons::X_CIRCLE, p.err, t("Checks failed"))),
        Checks::Pending => Some((icons::CIRCLE_NOTCH, p.warn, t("Checks pending"))),
        Checks::None => None,
    }
}

pub(super) enum Entry<'a> {
    Pr(&'a RemotePr, &'a str),
    Issue(&'a RemoteIssue),
}

impl Entry<'_> {
    pub(super) fn row(&self, ui: &mut Ui, selected: bool) -> bool {
        let p = style::pal(ui);
        let (number, title, author, prefix, info, icon, color) = match self {
            Self::Pr(pr, prefix) => {
                let draft = pr.state == PrState::Draft;
                let (icon, col, _) = status(pr.checks, &p).unwrap_or((icons::GIT_PULL_REQUEST, p.text_muted, ""));
                (pr.number, &pr.title, &pr.author, *prefix, if draft { t("Draft") } else { "" }, icon, col)
            }
            Self::Issue(iss) => (iss.number, &iss.title, &iss.author, "#", iss.labels.first().map_or("", String::as_str), icons::RADIO_BUTTON, p.ok),
        };
        let width = ui.available_width();
        let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), style::medium(style::BODY), p.text);
        job.wrap.max_width = (width - 40.0).max(1.0);
        job.wrap.max_rows = 2;
        let g = ui.painter().layout_job(job);
        let (row, resp) = ui.allocate_exact_size(vec2(width, g.size().y + 36.0), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record(match self {
            Self::Pr(..) => format!("history-pr:{number}"),
            Self::Issue(..) => format!("history-issue:{number}"),
        }, row);
        if !ui.is_rect_visible(row) {
            return false;
        }
        let painter = ui.painter();
        if selected || resp.hovered() {
            painter.rect_filled(row, 6, if selected { p.accent_tint } else { p.hover });
        }
        let x = row.left() + 30.0;
        painter.text(pos2(row.left() + 15.0, row.top() + 16.0), Align2::CENTER_CENTER, icon, style::icon_font(15.0), color);
        painter.galley(pos2(x, row.top() + 8.0), g, p.text);
        let mut meta = egui::text::LayoutJob::simple_singleline(format!("{prefix}{number}"), style::mono(style::DATA),
            if selected { p.accent_text } else { p.text_muted });
        if !author.is_empty() {
            meta.append(&format!("@{author}"), 9.0, egui::TextFormat::simple(egui::FontId::proportional(style::SMALL), p.text_muted));
        }
        if !info.is_empty() {
            meta.append(info, 9.0, egui::TextFormat::simple(style::medium(style::DATA), p.text_muted));
        }
        meta.wrap = egui::text::TextWrapping::truncate_at_width((width - 40.0).max(1.0));
        let g = painter.layout_job(meta);
        painter.galley(pos2(x, row.bottom() - 8.0 - g.size().y), g, p.text_muted);
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.on_hover_ui(|ui| {
            ui.label(title);
            match self {
                Self::Pr(pr, _) => {
                    ui.monospace(&pr.branch);
                    if let Some((_, col, label)) = status(pr.checks, &p) {
                        ui.colored_label(col, label);
                    }
                }
                Self::Issue(iss) if !iss.labels.is_empty() => { ui.label(iss.labels.join(", ")); }
                _ => {}
            }
        }).clicked()
    }
}

pub(super) fn page(ui: &mut Ui, key: (&str, tc_core::ProjectId, u64), draw: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().id_salt(key).auto_shrink([false, false]).show(ui, |ui| {
        let width = ui.available_width();
        let gutter = if width < 480.0 { 14.0 } else { 28.0 };
        let column = (width - 2.0 * gutter).clamp(1.0, 800.0);
        ui.add_space(gutter);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(((width - column) * 0.5).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(column);
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                ui.push_id(key, draw);
            });
        });
        ui.add_space(32.0);
    });
}

fn heading(ui: &mut Ui, forge: Forge, kind: &str, title: &str, url: &str, checks: Checks, asks: &mut Asks) {
    let p = style::pal(ui);
    let compact = ui.available_width() < 400.0;
    egui::Sides::new().shrink_left().height(24.0).show(ui, |ui| {
        ui.label(RichText::new(kind).font(style::medium(style::SMALL)).color(p.text_muted));
        if let Some((icon, color, label)) = status(checks, &p) {
            kit::icon(ui, icon, 15.0, color).on_hover_text(label);
            if !compact {
                ui.label(RichText::new(label).font(style::medium(style::SMALL)).color(color));
            }
        }
    }, |ui| {
        if !crate::platform::web_url(url) { return; }
        let open = tf("Open on {}", &[forge.label()]);
        let btn = if compact {
            kit::icon_button_ex(ui, icons::ARROW_SQUARE_OUT, &open, false, 24.0)
        } else {
            kit::button_ex(ui, kit::Kind::Ghost, Some(icons::ARROW_SQUARE_OUT), &open, true)
        };
        if btn.clicked() { asks.open_url = Some(url.to_string()); }
        if kit::icon_button_ex(ui, icons::LINK_SIMPLE, t("Copy link"), false, 24.0).clicked() {
            ui.ctx().copy_text(url.to_string());
        }
    });
    let size = if compact { style::TITLE } else { 21.0 };
    ui.add(egui::Label::new(RichText::new(title).font(style::semibold(size)).color(p.text)).wrap().selectable(true));
}

fn byline(ui: &mut Ui, author: &str, date: &str) {
    let p = style::pal(ui);
    if !author.is_empty() {
        ui.label(RichText::new(format!("@{author}")).font(style::medium(style::SMALL)).color(p.text_muted));
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(date) {
        ui.label(RichText::new(super::format_commit_time(dt.timestamp())).size(style::SMALL).color(p.text_faint));
    }
}

fn section(ui: &mut Ui, label: &str) {
    let p = style::pal(ui);
    ui.add_space(8.0);
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(line.x_range(), line.top(), Stroke::new(1.0, p.border));
    ui.add_space(2.0);
    ui.label(RichText::new(label).font(style::semibold(style::BODY)).color(p.text_muted));
}

fn description(ui: &mut Ui, text: &str, asks: &mut Asks) {
    section(ui, t("Description"));
    if text.trim().is_empty() {
        ui.label(RichText::new(t("No description provided.")).color(style::pal(ui).text_muted));
    } else {
        ui.push_id("description", |ui| markup::show(ui, text.trim(), asks));
    }
}

fn comment(ui: &mut Ui, author: &str, date: &str, path: Option<String>, text: &str, asks: &mut Asks) {
    let p = style::pal(ui);
    let top = ui.cursor().top();
    let x = ui.cursor().left() + 7.0;
    let frame = egui::Frame::NONE.inner_margin(egui::Margin { left: 24, bottom: 6, ..Default::default() }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            byline(ui, author, date);
            if let Some(path) = path {
                ui.label(RichText::new(path).font(style::mono(style::MONO)).color(p.accent_text));
            }
        });
        markup::show(ui, text, asks);
    });
    ui.painter().text(pos2(x, top + 9.0), Align2::CENTER_CENTER, icons::CHAT_CENTERED_TEXT, style::icon_font(15.0), p.text_muted);
    ui.painter().vline(x, top + 22.0..=frame.response.rect.bottom(), Stroke::new(1.0, p.border));
}

fn discussion(ui: &mut Ui, comments: &[IssueComment], asks: &mut Asks) {
    if !comments.is_empty() {
        section(ui, &tf("Discussion ({})", &[&comments.len().to_string()]));
        for (i, c) in comments.iter().enumerate() {
            ui.push_id(("discussion", i), |ui| comment(ui, &c.author, &c.created_at, None, &c.body, asks));
        }
    }
}

pub(super) fn pull_request(ui: &mut Ui, pr: &PrDetail, item: Option<&RemotePr>, forge: Forge, has_cli: bool, asks: &mut Asks) {
    let p = style::pal(ui);
    let checks = item.map_or(Checks::None, |pr| pr.checks);
    let kind = if forge == Forge::GitLab { t("Merge request") } else { t("Pull request") };
    let label = format!("{kind} {}{}", forge.request_prefix(), pr.number);
    heading(ui, forge, &label, &pr.title, &pr.url, checks, asks);
    ui.horizontal_wrapped(|ui| {
        if item.is_some_and(|pr| pr.state == PrState::Draft) {
            kit::pill(ui, None, t("Draft"), p.text_muted, p.subtle);
        }
        byline(ui, &pr.author, "");
        if !pr.branch.is_empty() {
            kit::icon(ui, icons::GIT_BRANCH, 14.0, p.text_muted);
            ui.label(RichText::new(&pr.branch).font(style::mono(style::MONO)).color(p.text_muted));
            if !pr.base.is_empty() {
                kit::icon(ui, icons::ARROW_RIGHT, 14.0, p.text_faint);
                ui.label(RichText::new(&pr.base).font(style::mono_semibold(style::MONO)).color(p.text));
            }
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let review = !pr.review_comments.is_empty() || !pr.comments.is_empty();
        let cta = if review { t("Fix comments in worktree") } else { t("Start task in worktree") };
        let fix = kit::button_ex(ui, kit::Kind::Primary, Some(icons::GIT_FORK), cta, false);
        #[cfg(debug_assertions)]
        crate::devtest::record("history-pr-fix-wt", fix.rect);
        if fix.clicked() {
            let slug = crate::history::slugify_worktree_topic("pr", pr.number, &pr.title);
            asks.fix_in_worktree = Some((slug, Some(pr.head_oid.clone()), crate::history::format_pr_comments_worktree_prompt(pr)));
        }
        if checks == Checks::Failed && has_cli && !pr.branch.is_empty() {
            let ci = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::WRENCH), t("Fix failing CI"), false)
                .on_hover_text(t("Fix failing CI in worktree"));
            #[cfg(debug_assertions)]
            crate::devtest::record("history-pr-fix-ci", ci.rect);
            if ci.clicked() {
                asks.fix_pr_ci = Some((pr.number, pr.title.clone(), pr.branch.clone(), pr.head_oid.clone()));
            }
        }
        if review && kit::button_ex(ui, kit::Kind::Ghost, Some(icons::COPY), t("Copy review prompt"), false).clicked() {
            ui.ctx().copy_text(crate::history::format_pr_comments_worktree_prompt(pr));
        }
    });
    description(ui, &pr.body, asks);
    if !pr.review_comments.is_empty() {
        section(ui, &tf("Inline review comments ({})", &[&pr.review_comments.len().to_string()]));
        for (i, c) in pr.review_comments.iter().enumerate() {
            let loc = c.line.map_or_else(|| c.path.clone(), |n| format!("{}:{n}", c.path));
            ui.push_id(("review", i), |ui| comment(ui, &c.author, &c.created_at, Some(loc), &c.body, asks));
        }
    }
    discussion(ui, &pr.comments, asks);
}

pub(super) fn issue(ui: &mut Ui, iss: &IssueDetail, forge: Forge, asks: &mut Asks) {
    let p = style::pal(ui);
    heading(ui, forge, &tf("Issue #{}", &[&iss.number.to_string()]), &iss.title, &iss.url, Checks::None, asks);
    ui.horizontal_wrapped(|ui| {
        byline(ui, &iss.author, "");
        for label in &iss.labels {
            kit::pill(ui, None, label, p.text_muted, p.hover);
        }
    });
    ui.add_space(4.0);
    let fix = kit::button_ex(ui, kit::Kind::Primary, Some(icons::GIT_FORK), t("Fix in worktree"), false);
    #[cfg(debug_assertions)]
    crate::devtest::record("history-issue-fix-wt", fix.rect);
    if fix.clicked() {
        let slug = crate::history::slugify_worktree_topic("issue", iss.number, &iss.title);
        asks.fix_in_worktree = Some((slug, None, crate::history::format_issue_worktree_prompt(iss)));
    }
    description(ui, &iss.body, asks);
    discussion(ui, &iss.comments, asks);
}
