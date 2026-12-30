//! Shared setup for repository features. Only a button click can start a command.
use super::*;
use crate::ui::dialogs;
use std::path::Path;
use tc_git::ship::Web;

enum Step {
    Install(String),
    Guide(&'static str),
    Login(String),
}

fn next_step(web: &Web, binary: Option<&Path>, brew: Option<&str>) -> Option<Step> {
    let cli = web.forge.cli_name();
    let Some(binary) = binary else {
        return Some(match brew {
            Some(path) => Step::Install(format!("{path} install {cli}")),
            None => Step::Guide(match web.forge {
                Forge::GitHub => "https://github.com/cli/cli#installation",
                Forge::GitLab => "https://gitlab.com/gitlab-org/cli#installation",
            }),
        });
    };
    login_command(web, binary).map(Step::Login)
}

pub(super) fn login_command(web: &Web, binary: &Path) -> Option<String> {
    // The host comes from a repository. Only pass DNS names with an optional port to the shell.
    let host = &web.host;
    if !host.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
    {
        return None;
    }
    let exe = binary.to_str()?;
    if exe.is_empty() || exe.chars().any(char::is_control) { return None; }
    let invoke = if cfg!(windows) { "& " } else { "" };
    let exe = crate::ship::quote(exe);
    let web_login = if matches!(host.as_str(), "github.com" | "gitlab.com") { " --web" } else { "" };
    Some(format!("{invoke}{exe} auth login --hostname {host}{web_login}"))
}

impl App {
    pub(super) fn history_setup(&self, ui: &mut Ui, list: Option<Rect>, detail: Option<Rect>, stage_open: bool, asks: &mut Asks) -> bool {
        let Some(h) = &self.history else { return false };
        let Some(ship) = self.ship.get(&h.project) else { return false };
        let Some(web) = ship.facts.as_ref().and_then(|f| f.remote.as_ref()?.web.as_ref()) else { return false };
        let (signed_out, loading) = match h.tab {
            HistoryTab::Commits => return false,
            HistoryTab::Ci => (h.ci.remote.as_ref() == Some(web) && h.ci.signed_out, h.ci.loading.is_some()),
            HistoryTab::PullRequests => (h.prs_signed_out, h.prs_loading),
            HistoryTab::Issues => (h.issues_signed_out, h.issues_loading),
        };
        let binary = crate::ship::cli_for(Some(web), &ship.gh, &ship.glab);
        let installed = binary.is_some();
        if installed && !signed_out { return false; }
        let cli = web.forge.cli_name();
        let step = next_step(web, binary.map(|p| p.as_path()), dialogs::homebrew(ui));
        let waiting = h.setup_terminal.is_some();
        let busy = ship.loading || loading;
        let p = style::pal(ui);
        for (r, compact) in [(list, true), (detail, false)] {
            let Some(area) = r.filter(|a| a.width() > 48.0 && a.height() > 8.0) else { continue };
            place(ui, area, |ui| {
                ui.set_clip_rect(area.intersect(ui.clip_rect()));
                if compact && (stage_open || detail.is_some()) {
                    // A single place to start installation or login, even with both panes visible.
                    #[cfg(debug_assertions)]
                    crate::devtest::record("forge-connection", area);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        kit::icon(ui, icons::TERMINAL, 15.0, p.text_muted);
                        let text = if installed { tf("{} installed", &[cli]) } else { tf("{} not found", &[cli]) };
                        ui.label(RichText::new(text).font(style::medium(13.0)));
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        kit::icon(ui, icons::GLOBE_SIMPLE, 15.0, p.text_muted);
                        ui.add(egui::Label::new(RichText::new(&web.host).color(p.text_muted)).truncate()).on_hover_text(&web.host);
                    });
                    return;
                }
                egui::ScrollArea::vertical().id_salt(("forge-setup", compact, h.project)).show(ui, |ui| {
                    let w = (ui.available_width() - 12.0).clamp(1.0, 370.0);
                    if !compact { ui.add_space(((area.height() - if installed { 128.0 } else { 200.0 }) / 2.0).max(0.0)); }
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            ui.add_space(8.0);
                            let heading = if installed { web.host.clone() }
                                else { tf("Set up {} CLI", &[web.forge.label()]) };
                            ui.horizontal(|ui| {
                                let glyph = match web.forge {
                                    Forge::GitHub => icons::GITHUB_LOGO,
                                    Forge::GitLab => icons::GITLAB_LOGO,
                                };
                                kit::icon(ui, glyph, if compact { 17.0 } else { 21.0 }, p.text);
                                ui.add_space(7.0);
                                ui.add(egui::Label::new(RichText::new(heading).font(style::semibold(if compact { 14.0 } else { 19.0 }))).wrap());
                            });
                            let (icon, label, target, _tag) = match &step {
                                Some(Step::Install(cmd)) => (icons::DOWNLOAD_SIMPLE, tf("Install {}", &[cli]), cmd.as_str(), "install"),
                                Some(Step::Guide(url)) => (icons::ARROW_SQUARE_OUT, t("Install guide").into(), *url, "guide"),
                                Some(Step::Login(cmd)) => (icons::KEY, tf("Sign in to {}", &[web.forge.label()]), cmd.as_str(), "login"),
                                None => {
                                    ui.colored_label(p.warn, t("Check the repository hostname before signing in."));
                                    return;
                                }
                            };
                            let guide = matches!(step, Some(Step::Guide(_)));
                            ui.add_space(4.0);
                            let help = if guide { tf("Install {} using the official guide, then check again.", &[cli]) }
                                else if installed { tf("Follow the prompts in the terminal to connect {}. History refreshes after sign-in.", &[cli]) }
                                else { tf("Install {} with Homebrew. History checks for it when the command finishes.", &[cli]) };
                            ui.add(egui::Label::new(RichText::new(help).size(13.0).color(p.text_muted)).wrap());
                            if !guide && !compact && !installed {
                                ui.add_space(10.0);
                                if dialogs::command_box(ui, target) {
                                    ui.ctx().copy_text(target.to_owned());
                                }
                            }
                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                let (icon, label) = if waiting { (icons::TERMINAL, t("Show terminal").to_string()) } else { (icon, label) };
                                let b = kit::button_ex(ui, if compact { kit::Kind::Secondary } else { kit::Kind::Primary },
                                    Some(icon), &label, compact).on_hover_text(target);
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("forge-{_tag}-{compact}"), b.rect);
                                if b.clicked() {
                                    if guide && !waiting { asks.open_url = Some(target.to_owned()); }
                                    else { asks.run_in_term = Some(target.to_owned()); }
                                }
                                if busy { ui.spinner(); }
                                else {
                                    let retry = kit::button_ex(ui, kit::Kind::Ghost, Some(icons::ARROWS_CLOCKWISE), t("Check again"), compact);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("forge-retry-{compact}"), retry.rect);
                                    if retry.clicked() {
                                        if installed && h.tab == HistoryTab::Ci { asks.ci_refresh = true; }
                                        else { asks.recheck_cli = true; }
                                    }
                                }
                            });
                        });
                    });
                });
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_uses_only_the_remote_cli_and_valid_host() {
        for (forge, host, cli) in [(Forge::GitLab, "gitlab.internal:8443", "glab"),
            (Forge::GitLab, "gitlab.com", "glab"), (Forge::GitHub, "github.com", "gh")] {
            let mut web = Web { forge, host: host.into(), repo: "group/app".into(), http: false };
            assert!(matches!(next_step(&web, None, Some("/opt/homebrew/bin/brew")), Some(Step::Install(c)) if c == format!("/opt/homebrew/bin/brew install {cli}")));
            assert!(matches!(next_step(&web, None, None), Some(Step::Guide(url)) if url.contains(forge.label().to_lowercase().as_str())));
            let suffix = if host.ends_with(".com") { " --web" } else { "" };
            assert!(matches!(next_step(&web, Some(Path::new(cli)), None), Some(Step::Login(c)) if c.ends_with(&format!("{cli} auth login --hostname {host}{suffix}"))));
            let exe = format!("/test path/bin/{cli}");
            assert!(login_command(&web, Path::new(&exe)).unwrap().contains(&format!("'/test path/bin/{cli}' auth login")));
            web.host = "gitlab.example\nexit".into();
            assert!(next_step(&web, Some(Path::new(cli)), None).is_none());
        }
    }
}
