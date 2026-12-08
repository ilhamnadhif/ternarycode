//! The Services right panel (`PanelTab::Services`): manages `.ternarycode.toml` dev services
//! with SHA-256 trust gating, deterministic per-worktree port isolation, live stdout/stderr logs,
//! 1-click Open in Browser, and "Send error logs to Agent". Resizable and collapsible in both wide
//! and stacked layouts.

use eframe::egui::{self, Align2, Color32, CornerRadius, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use tc_core::ProjectId;

use super::{icons, kit, review, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::services::{PORT_OFFSET_STEP, ServiceStatus};

const DEFAULT_LIST_W: f32 = 320.0;
const COLLAPSED_BAR_H: f32 = 30.0;
const SERVICE_ROW_H: f32 = 58.0;

struct ServiceRowData {
    name: String,
    command: String,
    base_port: Option<u16>,
    assigned_port: Option<u16>,
    url: Option<String>,
    status: ServiceStatus,
}

#[derive(Default)]
struct Asks {
    reload: bool,
    trust: bool,
    create_starter: bool,
    start_all: bool,
    stop_all: bool,
    start: Option<String>,
    stop: Option<String>,
    restart: Option<String>,
    open_url: Option<String>,
    send_logs: Option<String>,
    clear_logs: Option<String>,
    copy_logs: Option<String>,
    select: Option<usize>,
    toggle_list_collapsed: bool,
    set_list_width: Option<f32>,
    set_list_ratio: Option<f32>,
}

impl App {
    /// Slim Dev Services navigator inside the far-right rail: slot badge + Start/Stop all,
    /// SHA-256 trust gate banner, and clickable service cards. Clicking a service opens/focuses
    /// its full-width live logs tab in the unified Center Stage.
    pub fn services_navigator(&mut self, ui: &mut Ui, project: ProjectId) {
        self.ensure_project_services(project, false);
        let body = ui.max_rect();
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let slot = self.project_worktree_slot(project);
        let trusted = self.is_services_trusted(project);

        let Some(ps) = self.services.get(&project) else { return };
        let parse_error = ps.parse_error.clone();
        let has_services = !ps.runtimes.is_empty();
        let running_n = ps.runtimes.iter().filter(|r| r.status == ServiceStatus::Running).count();
        let active_log_name = match self.project(project).map(|x| &x.stage_view) {
            Some(crate::project::StageView::ServiceLogs(n)) => Some(n.clone()),
            _ => None,
        };
        let selected = active_log_name
            .as_deref()
            .and_then(|name| ps.runtimes.iter().position(|r| r.spec.name == name))
            .unwrap_or_else(|| ps.selected.min(ps.runtimes.len().saturating_sub(1)));

        let items: Vec<ServiceRowData> = ps
            .runtimes
            .iter()
            .map(|r| ServiceRowData {
                name: r.spec.name.clone(),
                command: r.spec.command.clone(),
                base_port: r.spec.port,
                assigned_port: r.assigned_port,
                url: r.active_url(slot),
                status: r.status,
            })
            .collect();

        let mut asks = Asks::default();
        let mut focus_service: Option<String> = None;

        if let Some(err) = parse_error {
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                if kit::empty_state_at(
                    ui,
                    body,
                    icons::WARNING,
                    t("Could not parse .ternarycode.toml"),
                    &err,
                    Some((Some(icons::ARROWS_CLOCKWISE), t("Reload"), None)),
                )
                .is_some_and(|r| r.clicked())
                {
                    asks.reload = true;
                }
            });
            self.apply_services_asks(ui.ctx(), project, asks);
            return;
        }
        if !has_services {
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                let btn = kit::empty_state_at(
                    ui,
                    body,
                    icons::LIGHTNING,
                    t("No dev services configured"),
                    t("Declare [services.<name>] in .ternarycode.toml to run dev servers with automatic per-worktree port isolation."),
                    Some((Some(icons::PLUS), t("Create .ternarycode.toml"), None)),
                );
                if btn.is_some_and(|r| r.clicked()) {
                    asks.create_starter = true;
                }
            });
            self.apply_services_asks(ui.ctx(), project, asks);
            return;
        }

        // Top bar: compact slot pill + Start all / Stop all / Reload.
        let bar = Rect::from_min_size(body.min, vec2(body.width(), 40.0));
        ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.border));
        let bar_inner = Rect::from_min_max(pos2(bar.left() + 10.0, bar.top()), pos2(bar.right() - 8.0, bar.bottom()));
        let slim = bar.width() < 340.0;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(bar_inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.set_clip_rect(bar_inner.intersect(ui.clip_rect()));
                ui.spacing_mut().item_spacing.x = 6.0;
                let slot_txt = if slot == 0 {
                    if slim { t("Primary").to_string() } else { t("Primary · +0 ports").to_string() }
                } else if slim {
                    format!("WT #{slot} +{}", slot.saturating_mul(PORT_OFFSET_STEP))
                } else {
                    tf("Worktree #{} · +{} ports", &[&slot.to_string(), &(slot.saturating_mul(PORT_OFFSET_STEP)).to_string()])
                };
                let pill_col = if slot > 0 { p.accent_text } else { p.text_muted };
                let pill_bg = if slot > 0 { p.accent_tint } else { p.subtle };
                let pw = kit::pill_width(ui.painter(), Some(icons::LIGHTNING), &slot_txt);
                let (pr, _) = ui.allocate_exact_size(vec2(pw, kit::PILL_H), Sense::hover());
                kit::paint_pill(ui.painter(), pr.left_center(), Some(icons::LIGHTNING), &slot_txt, pill_col, pill_bg);
                #[cfg(debug_assertions)]
                crate::devtest::record("services-slot", pr);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Reload .ternarycode.toml"), false, 24.0).clicked() {
                        asks.reload = true;
                    }
                    if items.len() > 1 && running_n > 0 {
                        let sb = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::STOP), if slim { t("Stop") } else { t("Stop all") }, true);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("services-stop-all", sb.rect);
                        if sb.clicked() {
                            asks.stop_all = true;
                        }
                    }
                    if items.len() > 1 && trusted && running_n < items.len() {
                        let sb = kit::button_ex(ui, kit::Kind::Primary, Some(icons::PLAY), if slim { t("Start") } else { t("Start all") }, true);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("services-start-all", sb.rect);
                        if sb.clicked() {
                            asks.start_all = true;
                        }
                    }
                });
            },
        );

        let mut content = Rect::from_min_max(pos2(body.left(), bar.bottom()), body.max);

        // Strict SHA-256 trust gate banner before allowing execution.
        if !trusted {
            let banner_area = Rect::from_min_max(
                pos2(content.left() + 10.0, content.top() + 8.0),
                pos2(content.right() - 10.0, content.bottom()),
            );
            let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(banner_area), |ui| {
                egui::Frame::new()
                    .fill(style::tint(p.warn, dark))
                    .stroke(Stroke::new(1.0, p.warn))
                    .corner_radius(CornerRadius::same(style::RADIUS_CARD))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((banner_area.width() - 20.0).max(120.0));
                            ui.spacing_mut().item_spacing.y = 5.0;
                            ui.horizontal_wrapped(|ui| {
                                kit::icon(ui, icons::SHIELD_WARNING, 14.0, p.warn);
                                ui.label(
                                    RichText::new(t("Untrusted services"))
                                        .font(style::semibold(style::SMALL))
                                        .color(p.text),
                                );
                            });
                            ui.add(
                                egui::Label::new(
                                    RichText::new(t("Review .ternarycode.toml commands before enabling."))
                                        .size(style::SMALL)
                                        .color(p.text_muted),
                                )
                                .wrap(),
                            );
                            for item in &items {
                                let port_s = item.base_port.map(|x| format!(" (:{x})")).unwrap_or_default();
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("• {}{port_s}: {}", item.name, item.command))
                                            .font(style::mono(style::DATA))
                                            .color(p.text),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(2.0);
                            let trust_btn = kit::button_ex(
                                ui,
                                kit::Kind::Primary,
                                Some(icons::SHIELD_CHECK),
                                t("Trust & enable"),
                                true,
                            );
                            #[cfg(debug_assertions)]
                            crate::devtest::record("services-trust", trust_btn.rect);
                            if trust_btn.clicked() {
                                asks.trust = true;
                            }
                        });
                    });
            });
            content = Rect::from_min_max(pos2(content.left(), resp.response.rect.bottom() + 6.0), content.max);
        }

        // Full-height scrollable service cards list.
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            ui.set_clip_rect(content.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical()
                .id_salt(("services-list", project))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for (idx, item) in items.iter().enumerate() {
                            let name = &item.name;
                            let cmd = &item.command;
                            let base_port = &item.base_port;
                            let assigned_port = &item.assigned_port;
                            let url = &item.url;
                            let status = &item.status;
                            let sel = idx == selected;
                            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), SERVICE_ROW_H), Sense::click());
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("service-row:{name}"), row);
                            let bg = if sel { p.accent_tint } else if resp.hovered() { p.hover } else { p.surface };
                            let border = if sel { p.accent } else { p.border };
                            ui.painter().rect(row, CornerRadius::same(8), bg, Stroke::new(1.0, border), StrokeKind::Inside);

                            let running = *status == ServiceStatus::Running;
                            let mut rx = row.right() - 8.0;
                            let cy = row.center().y;
                            let mut act_clicked = false;
                            if running {
                                let stop_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                rx = stop_r.left() - 2.0;
                                let sb = ui
                                    .scope_builder(egui::UiBuilder::new().max_rect(stop_r), |ui| {
                                        kit::icon_button_ex(ui, icons::STOP, t("Stop service"), false, 24.0)
                                    })
                                    .inner;
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("service-stop:{name}"), sb.rect);
                                if sb.clicked() {
                                    asks.stop = Some(name.clone());
                                    act_clicked = true;
                                }
                                let rest_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                rx = rest_r.left() - 2.0;
                                let rb = ui
                                    .scope_builder(egui::UiBuilder::new().max_rect(rest_r), |ui| {
                                        kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Restart service"), false, 24.0)
                                    })
                                    .inner;
                                if rb.clicked() {
                                    asks.restart = Some(name.clone());
                                    asks.select = Some(idx);
                                    focus_service = Some(name.clone());
                                    act_clicked = true;
                                }
                                if let Some(u) = url {
                                    let open_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                    rx = open_r.left() - 2.0;
                                    let ob = ui
                                        .scope_builder(egui::UiBuilder::new().max_rect(open_r), |ui| {
                                            kit::icon_button_ex(ui, icons::GLOBE_SIMPLE, &tf("Open {} in Browser", &[u]), false, 24.0)
                                        })
                                        .inner;
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("service-open:{name}"), ob.rect);
                                    if ob.clicked() {
                                        asks.open_url = Some(u.clone());
                                        act_clicked = true;
                                    }
                                }
                            } else {
                                let play_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                rx = play_r.left() - 2.0;
                                let pb = ui
                                    .scope_builder(egui::UiBuilder::new().max_rect(play_r), |ui| {
                                        ui.add_enabled_ui(trusted, |ui| {
                                            kit::icon_button_ex(
                                                ui,
                                                icons::PLAY,
                                                if trusted { t("Start service") } else { t("Trust services first") },
                                                false,
                                                24.0,
                                            )
                                        })
                                        .inner
                                    })
                                    .inner;
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("service-start:{name}"), pb.rect);
                                if pb.clicked() && trusted {
                                    asks.start = Some(name.clone());
                                    asks.select = Some(idx);
                                    focus_service = Some(name.clone());
                                    act_clicked = true;
                                }
                            }

                            let dot_col = match status {
                                ServiceStatus::Running => p.ok,
                                ServiceStatus::Failed(_) => p.err,
                                ServiceStatus::Stopped => p.text_ghost,
                            };
                            ui.painter().circle_filled(pos2(row.left() + 14.0, row.top() + 20.0), 4.0, dot_col);
                            let mut tx = row.left() + 26.0;
                            let mut nj = egui::text::LayoutJob::simple_singleline(name.clone(), style::semibold(style::BODY), p.text);
                            nj.wrap = egui::text::TextWrapping::truncate_at_width((rx - tx - 4.0).max(20.0));
                            let ng = ui.painter().layout_job(nj);
                            let nw = ng.size().x;
                            ui.painter().galley(pos2(tx, row.top() + 20.0 - ng.size().y / 2.0), ng, p.text);
                            tx += nw + 6.0;

                            let port_shown = assigned_port.or(*base_port);
                            if let Some(pt) = port_shown {
                                let label = if assigned_port.is_some() && running {
                                    format!(":{pt}")
                                } else {
                                    let preview = pt.saturating_add(slot.saturating_mul(PORT_OFFSET_STEP));
                                    format!("~:{preview}")
                                };
                                let pw = kit::pill_width(ui.painter(), None, &label);
                                if tx + pw < rx {
                                    let col = if running { p.ok } else { p.text_faint };
                                    let fill = if running { style::tint(p.ok, dark) } else { p.subtle };
                                    kit::paint_pill(ui.painter(), pos2(tx, row.top() + 20.0), None, &label, col, fill);
                                }
                            }
                            let mut cj = egui::text::LayoutJob::simple_singleline(cmd.clone(), style::mono(style::DATA), p.text_faint);
                            cj.wrap = egui::text::TextWrapping::truncate_at_width((rx - (row.left() + 26.0) - 4.0).max(20.0));
                            let cg = ui.painter().layout_job(cj);
                            ui.painter().galley(pos2(row.left() + 26.0, row.bottom() - 16.0 - cg.size().y / 2.0), cg, p.text_faint);

                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() && !act_clicked {
                                asks.select = Some(idx);
                                focus_service = Some(name.clone());
                            }
                        }
                    });
                });
        });

        self.apply_services_asks(ui.ctx(), project, asks);
        if let Some(name) = focus_service
            && let Some(proj) = self.project_mut(project)
        {
            proj.open_stage_tool(crate::project::StageTool::ServiceLogs(name));
        }
    }

    /// Full-width live stdout/stderr log viewer rendered directly inside the unified Center Stage.
    pub fn services_stage_logs(&mut self, ui: &mut Ui, project: ProjectId, service_name: &str) {
        self.ensure_project_services(project, false);
        let body = ui.max_rect();
        let p = style::pal(ui);
        let slot = self.project_worktree_slot(project);
        let trusted = self.is_services_trusted(project);

        let Some(ps) = self.services.get(&project) else {
            kit::empty_state_at(ui, body, icons::LIGHTNING, t("No dev services configured"), t("Declare [services.<name>] in .ternarycode.toml."), None);
            return;
        };
        let Some(rt) = ps
            .runtimes
            .iter()
            .find(|r| r.spec.name == service_name)
            .or_else(|| ps.runtimes.get(ps.selected))
            .or_else(|| ps.runtimes.first())
        else {
            kit::empty_state_at(ui, body, icons::LIGHTNING, t("No dev services configured"), t("Declare [services.<name>] in .ternarycode.toml."), None);
            return;
        };

        let sel_name = rt.spec.name.clone();
        let sel_port = rt.assigned_port;
        let sel_url = rt.active_url(slot);
        let sel_status = rt.status;
        let selected_logs: Vec<String> = rt.logs.iter().cloned().collect();
        let running = sel_status == ServiceStatus::Running;
        let services_rail_open = self
            .panel_of(project)
            .is_some_and(|panel| panel.rail == Some(crate::project::RightRail::Services));
        let mut asks = Asks::default();

        let log_head = Rect::from_min_size(body.min, vec2(body.width(), 40.0_f32.min(body.height())));
        ui.painter().hline(log_head.x_range(), log_head.bottom() - 0.5, Stroke::new(1.0, p.border));
        let lh_inner = Rect::from_min_max(pos2(log_head.left() + 14.0, log_head.top()), pos2(log_head.right() - 12.0, log_head.bottom()));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(lh_inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let st_col = match sel_status {
                    ServiceStatus::Running => p.ok,
                    ServiceStatus::Failed(_) => p.err,
                    ServiceStatus::Stopped => p.text_faint,
                };
                kit::icon(ui, icons::LIGHTNING, 14.0, st_col);
                ui.label(RichText::new(&sel_name).font(style::semibold(style::BODY)).color(p.text));
                let st_txt = match sel_status {
                    ServiceStatus::Running => match sel_port {
                        Some(pt) => tf("running · :{}", &[&pt.to_string()]),
                        None => t("running").to_string(),
                    },
                    ServiceStatus::Failed(code) => tf("exited ({})", &[&code.to_string()]),
                    ServiceStatus::Stopped => t("stopped").to_string(),
                };
                ui.label(RichText::new(st_txt).font(style::mono(style::DATA)).color(st_col));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if kit::icon_button_ex(ui, icons::TRASH, t("Clear logs"), false, 24.0).clicked() {
                        asks.clear_logs = Some(sel_name.clone());
                    }
                    if kit::icon_button_ex(ui, icons::COPY, t("Copy logs"), false, 24.0).clicked() {
                        asks.copy_logs = Some(sel_name.clone());
                    }
                    if !services_rail_open {
                        if running {
                            if kit::icon_button_ex(ui, icons::STOP, t("Stop service"), false, 24.0).clicked() {
                                asks.stop = Some(sel_name.clone());
                            }
                            if kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Restart service"), false, 24.0).clicked() {
                                asks.restart = Some(sel_name.clone());
                            }
                        } else if trusted
                            && kit::icon_button_ex(ui, icons::PLAY, t("Start service"), false, 24.0).clicked()
                        {
                            asks.start = Some(sel_name.clone());
                        }
                        if let Some(u) = &sel_url {
                            let ob = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::GLOBE_SIMPLE), t("Open in Browser"), true);
                            if ob.on_hover_text(u).clicked() {
                                asks.open_url = Some(u.clone());
                            }
                        }
                    }
                    if !selected_logs.is_empty() {
                        let send_btn = kit::button_ex(
                            ui,
                            if matches!(sel_status, ServiceStatus::Failed(_)) { kit::Kind::Primary } else { kit::Kind::Secondary },
                            Some(icons::SPARKLE),
                            t("Send logs to Agent"),
                            true,
                        );
                        #[cfg(debug_assertions)]
                        crate::devtest::record("service-send-logs", send_btn.rect);
                        if send_btn.on_hover_text(t("Send recent service logs to the active agent to diagnose errors")).clicked() {
                            asks.send_logs = Some(sel_name.clone());
                        }
                    }
                });
            },
        );

        let log_body = Rect::from_min_max(pos2(body.left(), log_head.bottom()), body.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(log_body), |ui| {
            ui.set_clip_rect(log_body.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical()
                .id_salt(("service-logs-scroll", project, &sel_name))
                .stick_to_bottom(running)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                        ui.set_width((log_body.width() - 28.0).max(120.0));
                        if selected_logs.is_empty() {
                            ui.label(
                                RichText::new(t("No output yet. Start the service to stream logs here."))
                                    .size(style::BODY)
                                    .color(p.text_faint),
                            );
                        } else {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            for line in &selected_logs {
                                let low = line.to_ascii_lowercase();
                                let col: Color32 = if line.starts_with("[ternarycode]") {
                                    p.info
                                } else if low.contains("error") || low.contains("panic") || low.contains("failed") || low.contains("eaddrinuse") {
                                    p.err
                                } else if low.contains("warn") {
                                    p.warn
                                } else {
                                    p.text_muted
                                };
                                ui.add(egui::Label::new(RichText::new(line).font(style::mono(style::MONO)).color(col)).wrap());
                            }
                        }
                    });
                });
        });

        self.apply_services_asks(ui.ctx(), project, asks);
    }

    /// Expanded two-column Dev Services panel (`⇧⌘E`) inside `ui.max_rect()`.
    pub fn services_drawer(&mut self, ui: &mut Ui, project: ProjectId) {
        self.ensure_project_services(project, false);
        let body = ui.max_rect();
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let slot = self.project_worktree_slot(project);
        let trusted = self.is_services_trusted(project);

        let Some(ps) = self.services.get(&project) else { return };
        let parse_error = ps.parse_error.clone();
        let has_services = !ps.runtimes.is_empty();
        let running_n = ps.runtimes.iter().filter(|r| r.status == ServiceStatus::Running).count();
        let selected = ps.selected.min(ps.runtimes.len().saturating_sub(1));
        let mut list_width = ps.list_width;
        let mut list_ratio = ps.list_ratio;
        let list_collapsed = ps.list_collapsed;

        // Snapshot compact display metadata so we can render cleanly without borrow conflicts.
        let items: Vec<ServiceRowData> = ps
            .runtimes
            .iter()
            .map(|r| ServiceRowData {
                name: r.spec.name.clone(),
                command: r.spec.command.clone(),
                base_port: r.spec.port,
                assigned_port: r.assigned_port,
                url: r.active_url(slot),
                status: r.status,
            })
            .collect();
        let selected_logs: Vec<String> = ps
            .runtimes
            .get(selected)
            .map(|r| r.logs.iter().cloned().collect())
            .unwrap_or_default();

        let mut asks = Asks::default();

        // Empty state or parse error.
        if let Some(err) = parse_error {
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                if kit::empty_state_at(
                    ui,
                    body,
                    icons::WARNING,
                    t("Could not parse .ternarycode.toml"),
                    &err,
                    Some((Some(icons::ARROWS_CLOCKWISE), t("Reload"), None)),
                )
                .is_some_and(|r| r.clicked())
                {
                    asks.reload = true;
                }
            });
            self.apply_services_asks(ui.ctx(), project, asks);
            return;
        }
        if !has_services {
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                let btn = kit::empty_state_at(
                    ui,
                    body,
                    icons::LIGHTNING,
                    t("No dev services configured"),
                    t("Declare [services.<name>] in .ternarycode.toml to run dev servers with automatic per-worktree port isolation."),
                    Some((Some(icons::PLUS), t("Create .ternarycode.toml"), None)),
                );
                if btn.is_some_and(|r| r.clicked()) {
                    asks.create_starter = true;
                }
            });
            self.apply_services_asks(ui.ctx(), project, asks);
            return;
        }

        // Top toolbar: worktree slot badge + Start all / Stop all / Reload.
        let bar = Rect::from_min_size(body.min, vec2(body.width(), 42.0));
        ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.border));
        let bar_inner = Rect::from_min_max(pos2(bar.left() + 12.0, bar.top()), pos2(bar.right() - 10.0, bar.bottom()));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(bar_inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let slot_txt = if slot == 0 {
                    t("Primary · +0 ports").to_string()
                } else {
                    tf("Worktree #{} · +{} ports", &[&slot.to_string(), &(slot.saturating_mul(PORT_OFFSET_STEP)).to_string()])
                };
                let pill_col = if slot > 0 { p.accent_text } else { p.text_muted };
                let pill_bg = if slot > 0 { p.accent_tint } else { p.subtle };
                let pw = kit::pill_width(ui.painter(), Some(icons::PLUGS_CONNECTED), &slot_txt);
                let (pr, _) = ui.allocate_exact_size(vec2(pw, kit::PILL_H), Sense::hover());
                kit::paint_pill(ui.painter(), pr.left_center(), Some(icons::PLUGS_CONNECTED), &slot_txt, pill_col, pill_bg);
                #[cfg(debug_assertions)]
                crate::devtest::record("services-slot", pr);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Reload .ternarycode.toml"), false, 24.0).clicked() {
                        asks.reload = true;
                    }
                    if items.len() > 1 && running_n > 0 {
                        let sb = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::STOP), t("Stop all"), true);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("services-stop-all", sb.rect);
                        if sb.clicked() {
                            asks.stop_all = true;
                        }
                    }
                    if items.len() > 1 && trusted && running_n < items.len() {
                        let sb = kit::button_ex(ui, kit::Kind::Primary, Some(icons::PLAY), t("Start all"), true);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("services-start-all", sb.rect);
                        if sb.clicked() {
                            asks.start_all = true;
                        }
                    }
                });
            },
        );

        let mut content = Rect::from_min_max(pos2(body.left(), bar.bottom()), body.max);

        // Strict SHA-256 trust gate banner before allowing execution.
        if !trusted {
            let banner_area = Rect::from_min_max(
                pos2(content.left() + 12.0, content.top() + 10.0),
                pos2(content.right() - 12.0, content.bottom()),
            );
            let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(banner_area), |ui| {
                egui::Frame::new()
                    .fill(style::tint(p.warn, dark))
                    .stroke(Stroke::new(1.0, p.warn))
                    .corner_radius(CornerRadius::same(style::RADIUS_CARD))
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((banner_area.width() - 24.0).max(140.0));
                            ui.spacing_mut().item_spacing.y = 6.0;
                            ui.horizontal(|ui| {
                                kit::icon(ui, icons::SHIELD_WARNING, 15.0, p.warn);
                                ui.label(
                                    RichText::new(t("Untrusted .ternarycode.toml services"))
                                        .font(style::semibold(style::BODY))
                                        .color(p.text),
                                );
                            });
                            ui.label(
                                RichText::new(t("Review the commands below before enabling. Changing .ternarycode.toml automatically requires re-approval."))
                                    .size(style::SMALL)
                                    .color(p.text_muted),
                            );
                            for item in &items {
                                let port_s = item.base_port.map(|x| format!(" (port {x})")).unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("• {}{port_s}: {}", item.name, item.command))
                                        .font(style::mono(style::DATA))
                                        .color(p.text),
                                );
                            }
                            ui.add_space(2.0);
                            let trust_btn = kit::button_ex(
                                ui,
                                kit::Kind::Primary,
                                Some(icons::SHIELD_CHECK),
                                t("Trust & enable services"),
                                true,
                            );
                            #[cfg(debug_assertions)]
                            crate::devtest::record("services-trust", trust_btn.rect);
                            if trust_btn.clicked() {
                                asks.trust = true;
                            }
                        });
                    });
            });
            content = Rect::from_min_max(pos2(content.left(), resp.response.rect.bottom() + 8.0), content.max);
        }

        // Resizable & collapsible split between service list and selected service's live logs.
        let wide = content.width() >= review::WIDE_W;
        let list_lo = 200.0_f32.min(content.width() * 0.45);
        let list_hi = (content.width() - 240.0).max(list_lo);
        let (list_rect, logs_rect, split_pos) = if list_collapsed {
            let cbar = Rect::from_min_size(content.min, vec2(content.width(), COLLAPSED_BAR_H.min(content.height())));
            ui.painter().rect_filled(cbar, CornerRadius::ZERO, p.hover);
            ui.painter().hline(cbar.x_range(), cbar.bottom() - 0.5, Stroke::new(1.0, p.border));
            let inner = Rect::from_min_max(pos2(cbar.left() + 10.0, cbar.top()), pos2(cbar.right() - 8.0, cbar.bottom()));
            let resp = ui.interact(cbar, egui::Id::new(("services-restore-list", project)), Sense::click());
            let mut restore = resp.clicked();
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                kit::icon(ui, icons::PLUGS, 13.0, p.text_muted);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tf("{} services · {} running", &[&items.len().to_string(), &running_n.to_string()]))
                        .font(style::medium(style::SMALL))
                        .color(p.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = kit::button_ex(
                        ui,
                        kit::Kind::Ghost,
                        Some(if wide { icons::SIDEBAR_SIMPLE } else { icons::CARET_DOWN }),
                        t("Show services"),
                        true,
                    );
                    #[cfg(debug_assertions)]
                    crate::devtest::record("services-toggle-list", btn.rect);
                    if btn.clicked() {
                        restore = true;
                    }
                });
            });
            if restore {
                asks.toggle_list_collapsed = true;
            }
            (None, Rect::from_min_max(pos2(content.left(), cbar.bottom()), content.max), None)
        } else if wide {
            let lw = list_width.clamp(list_lo, list_hi).round();
            let lr = Rect::from_min_max(content.min, pos2(content.left() + lw, content.bottom()));
            let dr = Rect::from_min_max(pos2(lr.right() + 1.0, content.top()), content.max);
            (Some(lr), dr, Some(lr.right()))
        } else {
            let avail = content.height().max(0.0);
            let lh = (avail * list_ratio.clamp(0.16, 0.80))
                .clamp(90.0_f32.min(avail * 0.5), (avail - 90.0).max(90.0_f32.min(avail * 0.5)));
            let y = content.top() + lh;
            (
                Some(Rect::from_min_max(content.min, pos2(content.right(), y))),
                Rect::from_min_max(pos2(content.left(), y + 1.0), content.max),
                Some(y),
            )
        };

        // Service list rows.
        if let Some(lr) = list_rect {
            ui.scope_builder(egui::UiBuilder::new().max_rect(lr), |ui| {
                ui.set_clip_rect(lr.intersect(ui.clip_rect()));
                egui::ScrollArea::vertical()
                    .id_salt(("services-list", project))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE.inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for (idx, item) in items.iter().enumerate() {
                                let name = &item.name;
                                let cmd = &item.command;
                                let base_port = &item.base_port;
                                let assigned_port = &item.assigned_port;
                                let url = &item.url;
                                let status = &item.status;
                                let sel = idx == selected;
                                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), SERVICE_ROW_H), Sense::click());
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("service-row:{name}"), row);
                                let bg = if sel { p.accent_tint } else if resp.hovered() { p.hover } else { p.surface };
                                let border = if sel { p.accent } else { p.border };
                                ui.painter().rect(row, CornerRadius::same(8), bg, Stroke::new(1.0, border), StrokeKind::Inside);

                                // Action buttons on the right of each row.
                                let running = *status == ServiceStatus::Running;
                                let mut rx = row.right() - 8.0;
                                let cy = row.center().y;
                                let mut act_clicked = false;
                                if running {
                                    let stop_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                    rx = stop_r.left() - 4.0;
                                    let sb = ui
                                        .scope_builder(egui::UiBuilder::new().max_rect(stop_r), |ui| {
                                            kit::icon_button_ex(ui, icons::STOP, t("Stop service"), false, 24.0)
                                        })
                                        .inner;
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("service-stop:{name}"), sb.rect);
                                    if sb.clicked() {
                                        asks.stop = Some(name.clone());
                                        act_clicked = true;
                                    }
                                    let rest_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                    rx = rest_r.left() - 4.0;
                                    let rb = ui
                                        .scope_builder(egui::UiBuilder::new().max_rect(rest_r), |ui| {
                                            kit::icon_button_ex(ui, icons::ARROWS_CLOCKWISE, t("Restart service"), false, 24.0)
                                        })
                                        .inner;
                                    if rb.clicked() {
                                        asks.restart = Some(name.clone());
                                        act_clicked = true;
                                    }
                                    if let Some(u) = url {
                                        let open_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                        rx = open_r.left() - 4.0;
                                        let ob = ui
                                            .scope_builder(egui::UiBuilder::new().max_rect(open_r), |ui| {
                                                kit::icon_button_ex(ui, icons::GLOBE_SIMPLE, &tf("Open {} in Browser", &[u]), false, 24.0)
                                            })
                                            .inner;
                                        #[cfg(debug_assertions)]
                                        crate::devtest::record(format!("service-open:{name}"), ob.rect);
                                        if ob.clicked() {
                                            asks.open_url = Some(u.clone());
                                            act_clicked = true;
                                        }
                                    }
                                } else {
                                    let play_r = Rect::from_center_size(pos2(rx - 12.0, cy), vec2(24.0, 24.0));
                                    rx = play_r.left() - 4.0;
                                    let pb = ui
                                        .scope_builder(egui::UiBuilder::new().max_rect(play_r), |ui| {
                                            ui.add_enabled_ui(trusted, |ui| {
                                                kit::icon_button_ex(
                                                    ui,
                                                    icons::PLAY,
                                                    if trusted { t("Start service") } else { t("Trust services first") },
                                                    false,
                                                    24.0,
                                                )
                                            })
                                            .inner
                                        })
                                        .inner;
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("service-start:{name}"), pb.rect);
                                    if pb.clicked() && trusted {
                                        asks.start = Some(name.clone());
                                        act_clicked = true;
                                    }
                                }

                                // Left: status dot, name, port pill, command.
                                let dot_col = match status {
                                    ServiceStatus::Running => p.ok,
                                    ServiceStatus::Failed(_) => p.err,
                                    ServiceStatus::Stopped => p.text_ghost,
                                };
                                ui.painter().circle_filled(pos2(row.left() + 14.0, row.top() + 20.0), 4.0, dot_col);
                                let mut tx = row.left() + 26.0;
                                let mut nj = egui::text::LayoutJob::simple_singleline(name.clone(), style::semibold(style::BODY), p.text);
                                nj.wrap = egui::text::TextWrapping::truncate_at_width((rx - tx - 8.0).max(24.0));
                                let ng = ui.painter().layout_job(nj);
                                let nw = ng.size().x;
                                ui.painter().galley(pos2(tx, row.top() + 20.0 - ng.size().y / 2.0), ng, p.text);
                                tx += nw + 8.0;

                                let port_shown = assigned_port.or(*base_port);
                                if let Some(pt) = port_shown {
                                    let label = if assigned_port.is_some() && running {
                                        format!(":{pt}")
                                    } else {
                                        let preview = pt.saturating_add(slot.saturating_mul(PORT_OFFSET_STEP));
                                        format!("~:{preview}")
                                    };
                                    let pw = kit::pill_width(ui.painter(), None, &label);
                                    if tx + pw < rx {
                                        let col = if running { p.ok } else { p.text_faint };
                                        let fill = if running { style::tint(p.ok, dark) } else { p.subtle };
                                        kit::paint_pill(ui.painter(), pos2(tx, row.top() + 20.0), None, &label, col, fill);
                                    }
                                }
                                let mut cj = egui::text::LayoutJob::simple_singleline(cmd.clone(), style::mono(style::DATA), p.text_faint);
                                cj.wrap = egui::text::TextWrapping::truncate_at_width((rx - (row.left() + 26.0) - 4.0).max(20.0));
                                let cg = ui.painter().layout_job(cj);
                                ui.painter().galley(pos2(row.left() + 26.0, row.bottom() - 16.0 - cg.size().y / 2.0), cg, p.text_faint);

                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() && !act_clicked {
                                    asks.select = Some(idx);
                                }
                            }
                        });
                    });
            });
        }

        // Selected service logs pane.
        let sel_item = &items[selected];
        let sel_name = &sel_item.name;
        let sel_port = &sel_item.assigned_port;
        let sel_url = &sel_item.url;
        let sel_status = &sel_item.status;
        let log_head = Rect::from_min_size(logs_rect.min, vec2(logs_rect.width(), 36.0_f32.min(logs_rect.height())));
        ui.painter().hline(log_head.x_range(), log_head.bottom() - 0.5, Stroke::new(1.0, p.border));
        let lh_inner = Rect::from_min_max(pos2(log_head.left() + 12.0, log_head.top()), pos2(log_head.right() - 10.0, log_head.bottom()));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(lh_inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(sel_name).font(style::semibold(style::SMALL)).color(p.text));
                let st_txt = match sel_status {
                    ServiceStatus::Running => match sel_port {
                        Some(pt) => tf("running · :{}", &[&pt.to_string()]),
                        None => t("running").to_string(),
                    },
                    ServiceStatus::Failed(code) => tf("exited ({})", &[&code.to_string()]),
                    ServiceStatus::Stopped => t("stopped").to_string(),
                };
                let st_col = match sel_status {
                    ServiceStatus::Running => p.ok,
                    ServiceStatus::Failed(_) => p.err,
                    ServiceStatus::Stopped => p.text_faint,
                };
                ui.label(RichText::new(st_txt).font(style::mono(style::DATA)).color(st_col));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if !list_collapsed {
                        let max_btn = kit::icon_button_ex(
                            ui,
                            icons::ARROWS_OUT_SIMPLE,
                            t("Maximize logs"),
                            false,
                            22.0,
                        );
                        #[cfg(debug_assertions)]
                        crate::devtest::record("services-max-logs", max_btn.rect);
                        if max_btn.clicked() {
                            asks.toggle_list_collapsed = true;
                        }
                    }
                    if kit::icon_button_ex(ui, icons::TRASH, t("Clear logs"), false, 22.0).clicked() {
                        asks.clear_logs = Some(sel_name.clone());
                    }
                    if kit::icon_button_ex(ui, icons::COPY, t("Copy logs"), false, 22.0).clicked() {
                        asks.copy_logs = Some(sel_name.clone());
                    }
                    if list_collapsed
                        && let Some(u) = sel_url
                    {
                        let ob = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::GLOBE_SIMPLE), t("Open"), true);
                        if ob.on_hover_text(u).clicked() {
                            asks.open_url = Some(u.clone());
                        }
                    }
                    if !selected_logs.is_empty() {
                        let send_btn = kit::button_ex(
                            ui,
                            if matches!(sel_status, ServiceStatus::Failed(_)) { kit::Kind::Primary } else { kit::Kind::Secondary },
                            Some(icons::SPARKLE),
                            t("Send logs to Agent"),
                            true,
                        );
                        #[cfg(debug_assertions)]
                        crate::devtest::record("service-send-logs", send_btn.rect);
                        if send_btn.on_hover_text(t("Send recent service logs to the active agent to diagnose errors")).clicked() {
                            asks.send_logs = Some(sel_name.clone());
                        }
                    }
                });
            },
        );

        let log_body = Rect::from_min_max(pos2(logs_rect.left(), log_head.bottom()), logs_rect.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(log_body), |ui| {
            ui.set_clip_rect(log_body.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical()
                .id_salt(("service-logs-scroll", project, sel_name))
                .stick_to_bottom(*sel_status == ServiceStatus::Running)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width((log_body.width() - 20.0).max(120.0));
                        if selected_logs.is_empty() {
                            ui.label(
                                RichText::new(t("No output yet. Start the service to stream logs here."))
                                    .size(style::SMALL)
                                    .color(p.text_faint),
                            );
                        } else {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for line in &selected_logs {
                                let low = line.to_ascii_lowercase();
                                let col: Color32 = if line.starts_with("[ternarycode]") {
                                    p.info
                                } else if low.contains("error") || low.contains("panic") || low.contains("failed") || low.contains("eaddrinuse") {
                                    p.err
                                } else if low.contains("warn") {
                                    p.warn
                                } else {
                                    p.text_muted
                                };
                                ui.add(egui::Label::new(RichText::new(line).font(style::mono(style::DATA)).color(col)).wrap());
                            }
                        }
                    });
                });
        });

        // Draggable splitter between service list and logs.
        if let Some(pos) = split_pos {
            if wide {
                let (changed, _) = kit::vsplit_px(
                    ui,
                    ("services-vsplit", project),
                    pos,
                    content.y_range(),
                    content.left(),
                    &mut list_width,
                    list_lo,
                    list_hi,
                    DEFAULT_LIST_W,
                    false,
                );
                if changed {
                    asks.set_list_width = Some(list_width);
                }
            } else {
                let (changed, _) = kit::hsplit_ratio(
                    ui,
                    ("services-hsplit", project),
                    content.x_range(),
                    pos,
                    content.top(),
                    content.bottom(),
                    &mut list_ratio,
                    0.16,
                    0.80,
                    0.40,
                );
                if changed {
                    asks.set_list_ratio = Some(list_ratio);
                }
            }
        }

        // Paint subtle header shadow when logs exist? Not needed; keep Slate flat hairline aesthetic.
        let _ = Align2::CENTER_CENTER;

        self.apply_services_asks(ui.ctx(), project, asks);
    }

    fn apply_services_asks(&mut self, ctx: &egui::Context, project: ProjectId, a: Asks) {
        if let Some(ps) = self.services.get_mut(&project) {
            if let Some(idx) = a.select {
                ps.selected = idx.min(ps.runtimes.len().saturating_sub(1));
            }
            if a.toggle_list_collapsed {
                ps.list_collapsed = !ps.list_collapsed;
            }
            if let Some(w) = a.set_list_width {
                ps.list_width = w;
            }
            if let Some(r) = a.set_list_ratio {
                ps.list_ratio = r;
            }
        }
        if a.reload {
            self.ensure_project_services(project, true);
        }
        if a.trust {
            self.trust_project_services(project);
        }
        if a.create_starter {
            self.create_starter_services_toml(project);
        }
        if a.start_all {
            self.start_all_services(project);
        }
        if a.stop_all {
            self.stop_project_services(project);
        }
        if let Some(name) = a.start {
            self.start_service(project, &name);
        }
        if let Some(name) = a.stop {
            self.stop_service(project, &name);
        }
        if let Some(name) = a.restart {
            self.restart_service(project, &name);
        }
        if let Some(url) = a.open_url {
            self.actions.push(Action::OpenWeb(url));
        }
        if let Some(name) = a.send_logs {
            self.send_service_logs_to_agent(ctx, project, &name);
        }
        if let Some(name) = a.clear_logs
            && let Some(rt) = self
                .services
                .get_mut(&project)
                .and_then(|ps| ps.runtimes.iter_mut().find(|r| r.spec.name == name))
        {
            rt.logs.clear();
        }
        if let Some(name) = a.copy_logs
            && let Some(rt) = self
                .services
                .get(&project)
                .and_then(|ps| ps.runtimes.iter().find(|r| r.spec.name == name))
        {
            let text = rt.logs.iter().cloned().collect::<Vec<_>>().join("\n");
            ctx.copy_text(text);
            self.toast(t("Copied logs.").to_string());
        }
    }
}
