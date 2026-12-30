//! Run selection lives in History. Both the sidebar and the expanded drawer
//! use the same data and refresh only while the monitor is visible.
use super::*;
use tc_git::ship::ci::{self, Run};

fn status(value: &str, p: &style::Palette) -> (&'static str, Color32, &'static str) {
    match value {
        "success" => (icons::CHECK_CIRCLE, p.ok, t("Passed")),
        "failed" | "failure" | "startup_failure" => (icons::X_CIRCLE, p.err, t("Failed")),
        "timed_out" => (icons::TIMER, p.err, t("Timed out")),
        "running" | "in_progress" => (icons::CIRCLE_NOTCH, p.accent_text, t("Running")),
        "manual" | "action_required" => (icons::WARNING_CIRCLE, p.warn, t("Action required")),
        "skipped" => (icons::SKIP_FORWARD, p.text_faint, t("Skipped")),
        "canceled" | "cancelled" => (icons::PROHIBIT, p.text_muted, t("Canceled")),
        "neutral" => (icons::MINUS_CIRCLE, p.text_muted, t("Neutral")),
        "scheduled" => (icons::CALENDAR, p.text_muted, t("Scheduled")),
        "completed" => (icons::CHECK, p.text_muted, t("Completed")),
        v if ci::active(v) => (icons::CLOCK, p.warn, t("Pending")),
        _ => (icons::QUESTION, p.text_muted, t("Unknown")),
    }
}

fn time(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|v| v.timestamp())
}

fn row(ui: &mut Ui, run: &Run, selected: bool) -> bool {
    let p = style::pal(ui);
    let (icon, color, label) = status(&run.status, &p);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(),71.0),Sense::click());
    if !ui.is_rect_visible(rect) { return false; }
    #[cfg(debug_assertions)]
    crate::devtest::record(format!("history-run:{}",run.id),rect);
    let pt = ui.painter_at(rect);
    if selected || resp.hovered() { pt.rect_filled(rect,6,if selected { p.accent_tint } else { p.hover }); }
    pt.text(rect.min+vec2(15.0,17.0),Align2::CENTER_CENTER,icon,style::icon_font(15.0),color);
    let x = rect.left()+30.0;
    let right = rect.right()-9.0;
    let line = |y, end:f32, text, font, ink| {
        let mut job = egui::text::LayoutJob::simple_singleline(text,font,ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width((end-x).max(1.0));
        pt.galley(pos2(x,rect.top()+y), pt.layout_job(job),ink);
    };
    let age = time(&run.created).map(short_age).unwrap_or_default();
    let end = pt.text(pos2(right,rect.top()+16.0),Align2::RIGHT_CENTER,age,style::mono(style::DATA),p.text_faint).left();
    let title = if run.title == run.branch || run.title.is_empty() {
        if run.event.is_empty() { format!("#{}",run.number) }
        else { format!("{}  #{}",run.event,run.number) }
    } else { run.title.clone() };
    line(7.0,end-7.0,title,style::semibold(style::BODY),p.text);
    let sha = run.sha.chars().take(8).collect::<String>();
    let end = pt.text(pos2(right,rect.top()+36.0),Align2::RIGHT_CENTER,sha,style::mono(style::DATA),p.text_muted).left();
    if !run.branch.is_empty() {
        pt.text(pos2(rect.left()+15.0,rect.top()+36.0),Align2::CENTER_CENTER,icons::GIT_BRANCH,style::icon_font(13.0),p.text_faint);
        line(28.0,end-6.0,run.branch.clone(),style::mono(11.5),if selected { p.accent_text } else { p.text_muted });
    }
    let mut meta = vec![label.to_owned()];
    if run.title != run.branch && !run.title.is_empty() { meta.push(format!("#{}",run.number)); }
    if !run.author.is_empty() { meta.push(run.author.clone()); }
    else if !run.workflow.is_empty() && run.title != run.workflow { meta.push(run.workflow.clone()); }
    else if run.title != run.branch && !run.event.is_empty() { meta.push(run.event.clone()); }
    line(47.0,right,meta.join(" · "),style::medium(style::SMALL),p.text_muted);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("#{}  {}\n{} · {}",run.id,run.title,run.branch,run.sha)).clicked()
}

impl App {
    pub(super) fn history_ci_ui(&self, ui: &mut Ui, list: Option<Rect>, detail: Option<Rect>, q: &str, asks: &mut Asks) {
        let Some(h) = self.history.as_ref() else { return };
        let monitor = &h.ci;
        let ship = self.ship.get(&h.project);
        let web = ship.and_then(|s| s.facts.as_ref()?.remote.as_ref()?.web.as_ref());
        let p = style::pal(ui);
        let Some(web) = web else {
            for r in [list,detail].into_iter().flatten() {
                kit::empty_state_at(ui,r,icons::FLOW_ARROW,t("CI/CD"),t("Connect a GitHub or GitLab remote to see runs."),None);
            }
            return;
        };
        if Some(web) != monitor.remote.as_ref() { return; }
        let forge = web.forge;
        if let Some(area) = list {
            place(ui,area,|ui| {
                ui.set_clip_rect(area.intersect(ui.clip_rect()));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if forge == Forge::GitHub { t("Actions") } else { t("Pipelines") }).font(style::semibold(13.0)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if monitor.loading.is_some() { ui.spinner(); }
                        else {
                            let b = kit::icon_button_ex(ui,icons::ARROWS_CLOCKWISE,t("Refresh CI"),false,24.0);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("ci-refresh", b.rect);
                            asks.ci_refresh |= b.clicked();
                        }
                        if area.width() > 186.0 && let Some(at) = monitor.updated {
                            let secs = at.elapsed().as_secs();
                            ui.weak(if secs < 5 { t("Just now").into() } else { tf("{}s ago", &[&secs.to_string()]) });
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
                        }
                    });
                });
                if let Some(error) = &monitor.error { ui.colored_label(p.warn,error); }
                // Oldest on the left. The same run selection drives the list and detail.
                if monitor.runs.len() > 1 && q.is_empty() {
                    let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(),18.0),Sense::hover());
                    let step = strip.width() / monitor.runs.len() as f32;
                    for (i,run) in monitor.runs.iter().rev().enumerate() {
                        let (.., color, label) = status(&run.status,&p);
                        let cell = Rect::from_min_size(strip.min+vec2(step*i as f32,0.0), vec2(step,strip.height()));
                        let hit = ui.interact(cell,ui.id().with(("ci-tick",run.id)),Sense::click());
                        let active = monitor.selected == Some(run.id) || hit.hovered();
                        let size = vec2((step-2.0).clamp(1.0,24.0),if active {14.0} else {8.0});
                        ui.painter().rect_filled(Rect::from_center_size(cell.center(),size),2,color.gamma_multiply(if active {1.0} else {0.65}));
                        if hit.on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(format!("#{} · {}\n{}", run.number, label, run.title)).clicked() {
                            asks.ci_select = Some(run.id);
                        }
                    }
                }
                let mut any = false;
                egui::ScrollArea::vertical().id_salt(("ci-runs",h.project)).auto_shrink([false,false]).show(ui,|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for run in &monitor.runs {
                        if !q.is_empty() && !format!("#{} #{} {} {} {} {} {} {} {} {}",run.number,run.id,run.author,run.event,run.title,run.workflow,run.branch,run.sha,run.status,status(&run.status,&p).2).to_lowercase().contains(q) { continue; }
                        any = true;
                        if row(ui,run,monitor.selected == Some(run.id)) { asks.ci_select = Some(run.id); }
                    }
                    if !any && monitor.error.is_none() {
                        ui.weak(if monitor.loading.is_some() { t("Loading runs…") }
                            else if q.is_empty() { t("No runs yet") } else { t("No matching runs") });
                    }
                });
            });
        }
        let Some(area) = detail else { return };
        let Some(run) = monitor.current() else {
            centered(ui.painter(),area,if monitor.selection_expired { t("Selected run left the latest 30. Select another run.") }
                else { t("Select a run to inspect its jobs") },p.text_muted);
            return;
        };
        place(ui,area,|ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            remote::page(ui,("ci-jobs",h.project,run.id),|ui| {
                let (icon,color,label) = status(&run.status,&p);
                ui.horizontal_wrapped(|ui| {
                    kit::icon(ui,icon,16.0,color);
                    ui.colored_label(color,label);
                    ui.weak(format!("#{}",run.number)).on_hover_text(format!("ID {}",run.id));
                    if !run.workflow.is_empty() && run.workflow != run.title { ui.label(&run.workflow); }
                    if kit::button_ex(ui,kit::Kind::Ghost,Some(icons::ARROW_SQUARE_OUT),forge.label(),true).clicked() {
                        asks.open_url = Some(run.url.clone());
                    }
                });
                ui.add(egui::Label::new(RichText::new(&run.title).font(style::semibold(19.0))).wrap());
                ui.horizontal_wrapped(|ui| {
                    if !run.author.is_empty() { ui.label(&run.author); }
                    if !run.branch.is_empty() && run.title != run.branch { kit::icon(ui,icons::GIT_BRANCH,14.0,p.text_muted); ui.monospace(&run.branch); }
                    if !run.sha.is_empty() { ui.monospace(run.sha.chars().take(8).collect::<String>()).on_hover_text(&run.sha); }
                    if !run.event.is_empty() { ui.weak(&run.event); }
                    if let Some(ts) = time(&run.created) { ui.weak(format_commit_time(ts)); }
                });
                if let Some(error) = &monitor.error { ui.colored_label(p.warn,error); }
                if let Some(attempt) = run.attempt.filter(|n| *n > 1) {
                    ui.weak(tf("Attempt {}", &[&attempt.to_string()]));
                }
                ui.add_space(10.0);
                let jobs = &monitor.jobs.rows;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Jobs")).font(style::semibold(14.0)));
                    ui.weak(jobs.len().to_string());
                    if !jobs.is_empty() {
                        let passed = jobs.iter().filter(|j| j.status == "success").count();
                        let failed = jobs.iter().filter(|j| matches!(j.status.as_str(),"failure"|"failed"|"timed_out")).count();
                        if passed > 0 { ui.colored_label(p.ok,tf("{} passed", &[&passed.to_string()])); }
                        if failed > 0 { ui.colored_label(p.err,tf("{} failed", &[&failed.to_string()])); }
                    }
                    if monitor.loading.is_some() { ui.spinner(); }
                });
                ui.separator();
                if jobs.is_empty() && monitor.loading.is_none() && monitor.error.is_none() { ui.weak(t("No jobs reported yet")); }
                for job in jobs {
                    let (icon,color,label) = status(&job.status,&p);
                    ui.push_id((job.id,run.attempt),|ui| {
                        let result = ui.horizontal(|ui| {
                            kit::icon(ui,icon,16.0,color);
                            let width = (ui.available_width()-38.0).max(32.0);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.add(egui::Label::new(RichText::new(&job.name).font(style::medium(14.0))).wrap());
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(color,label);
                                    if job.allow_failure { ui.weak(t("Allowed to fail")); }
                                    if !job.stage.is_empty() { ui.weak(&job.stage); }
                                    if let Some(start) = time(&job.started)
                                        && let Some(end) = time(&job.ended).or_else(|| ci::active(&job.status).then(|| chrono::Utc::now().timestamp())) {
                                        let seconds = (end-start).max(0);
                                        ui.weak(format!("{}:{:02}",seconds/60,seconds%60));
                                    }
                                });
                            });
                            if kit::icon_button_ex(ui,icons::ARROW_SQUARE_OUT,t("Open job logs"),false,26.0).clicked() {
                                asks.open_url = Some(job.url.clone());
                            }
                        });
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("ci-job:{}",job.id),result.response.rect);
                        #[cfg(not(debug_assertions))]
                        let _ = result;
                        if !job.steps.is_empty() {
                            egui::CollapsingHeader::new(tf("Steps · {}", &[&job.steps.len().to_string()]))
                                .default_open(job.status=="failure").show(ui,|ui| {
                                for (name,value) in &job.steps {
                                    let (icon,color,label) = status(value,&p);
                                    ui.horizontal_wrapped(|ui| {
                                        kit::icon(ui,icon,13.0,color);
                                        ui.label(name);
                                        ui.colored_label(color,label);
                                    });
                                }
                            });
                        }
                        ui.separator();
                    });
                }
                if monitor.jobs.truncated { ui.weak(t("Showing the first 500 jobs. Open the run for the full list.")); }
            });
        });
    }
}
