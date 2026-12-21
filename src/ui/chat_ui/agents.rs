//! Compact activity in the parent's feed. The inspector is deliberately non-interactive
//! except for scrolling, disclosure and navigation; it never renders another composer.
use super::*;
use crate::inline_agents::{AgentView, Task};
use crate::i18n::tf;
use crate::ui::kit;

fn color(task: &Task, p: &style::Palette) -> Color32 {
    if task.finished() { p.ok } else if task.failed() { p.warn }
    else if task.active() { p.accent_text } else { p.text_muted }
}

pub(super) fn group(ui: &mut Ui, view: &mut AgentView, tasks: &[Task], p: &style::Palette) {
    if tasks.is_empty() { return; }
    let done = tasks.iter().filter(|a| a.finished()).count();
    let w = ui.available_width();
    ui.add_space(12.0);
    if tasks.len() > 1 {
        let folded = view.folded.get(&tasks[0].anchor).copied().unwrap_or(done == tasks.len());
        let (r, click) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-agents", r);
        let paint = ui.painter_at(r);
        paint.text(r.left_center()+vec2(8.0,0.0), Align2::CENTER_CENTER,
            if folded { icons::CARET_RIGHT } else { icons::CARET_DOWN }, style::icon_font(13.0), p.text_muted);
        let label = tf("Delegated tasks · {} of {} completed", &[&done.to_string(), &tasks.len().to_string()]);
        let text = paint.text(r.left_center()+vec2(23.0,0.0), Align2::LEFT_CENTER, label, style::medium(12.5), p.text_muted);
        if text.right()+14.0 < r.right() {
            paint.hline(text.right()+14.0..=r.right(),r.center().y,Stroke::new(1.0,p.border));
        }
        if click.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            view.folded.insert(tasks[0].anchor, !folded);
            if !folded { view.selected = None; }
        }
        if folded { return; }
    }
    for (index,a) in tasks.iter().enumerate() {
        if index > 0 { ui.add_space(5.0); }
        let (r, response) = ui.allocate_exact_size(vec2(w, 55.0), Sense::click());
        if !ui.is_rect_visible(r) { continue; }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("chat-agent:{}", a.key), r);
        let paint = ui.painter_at(r);
        let active = view.selected.as_deref() == Some(a.key.as_str());
        let fill = if active { style::soft(p.accent_text, 0.08) } else if response.hovered() { p.hover } else { p.surface };
        paint.rect_filled(r, 10, fill);
        paint.rect_stroke(r.shrink(0.5), 10, Stroke::new(1.0, if active { p.accent_text } else { p.border }), StrokeKind::Inside);
        let pos = r.left_top();
        agent_logo::paint(&paint, Rect::from_min_size(pos+vec2(12.0,18.0),vec2(18.0,18.0)),a.agent,p.text,false);
        let kind = if a.native { t("Subagent") } else { t("Sub-session") };
        let provider = format!("{kind} · {}", a.agent.label());
        let compact = w < 480.0;
        let width = w - if compact { 80.0 } else { 204.0 };
        truncated_label(&paint, pos+vec2(41.0,18.0), width, &a.title, style::medium(13.5), p.text);
        let description = if compact { format!("{kind} · {}",a.label()) } else { provider };
        truncated_label(&paint, pos+vec2(41.0,38.0),width,&description,FontId::proportional(12.0),p.text_muted);
        if !compact {
            truncated_label(&paint, r.right_center()-vec2(142.0,0.0),117.0,a.label(),style::medium(12.0),p.text_muted);
        }
        let x = if compact { 32.0 } else { 155.0 };
        paint.circle_filled(r.right_center()-vec2(x,0.0),3.0,color(a,p));
        paint.text(r.right_center()-vec2(12.0,0.0),Align2::CENTER_CENTER,icons::CARET_RIGHT,style::icon_font(12.0),p.text_faint);
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&a.title).clicked() {
            view.selected = (!active).then(|| a.key.clone());
        }
    }
}

pub(super) fn inspector(ui: &mut Ui, rect: Rect, chat: &mut ChatSession, tasks: &[Task],
    focused: bool, font: f32, link: &mut Option<String>) -> Rect {
    let view = &mut chat.agents;
    let parent = chat.agent;
    let Some(key) = &view.selected else { return rect };
    let Some(index) = tasks.iter().position(|a| &a.key == key) else { view.selected = None; return rect };
    let task = &tasks[index];
    let mut detail = rect;
    if rect.width() >= 870.0 { detail.min.x = rect.right() - (rect.width()*0.40).clamp(390.0,560.0); }
    let p = style::pal(ui);
    ui.painter().rect_filled(detail,0,p.surface);
    ui.painter().vline(detail.left(),detail.y_range(),Stroke::new(1.0,p.border));
    let mut close = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
    let n = tasks.len();
    ui.scope_builder(UiBuilder::new().max_rect(detail.shrink2(vec2(14.0,6.0))).layout(Layout::top_down(Align::LEFT)), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(detail));
        ui.horizontal(|ui| {
            if detail.width() >= 270.0 {
                ui.label(RichText::new(icons::LOCK_SIMPLE).font(style::icon_font(15.0)).color(p.text_muted));
                ui.label(RichText::new(if task.native { t("Subagent") } else { t("Sub-session") }).font(style::medium(13.0)));
                if detail.width() > 390.0 { ui.weak(t("Read only")); }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let exit = kit::icon_button_ex(ui, icons::X, t("Close"), false, 28.0);
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-agent-close", exit.rect);
                close |= exit.clicked();
                if n > 1 {
                    for (icon, tip, next) in [(icons::ARROW_RIGHT,t("Next task"),(index+1)%n),
                        (icons::ARROW_LEFT,t("Previous task"),(index+n-1)%n)] {
                        if kit::icon_button_ex(ui,icon,tip,false,28.0).clicked() {
                            view.selected = Some(tasks[next].key.clone());
                        }
                    }
                    if detail.width() >= 305.0 { ui.weak(format!("{} / {n}",index+1)); }
                }
            });
        });
        ui.separator();
        ScrollArea::vertical().id_salt(("agent-detail",&task.key)).show(ui, |ui| {
            let width = ui.available_width().min(MAX_COL_W);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                ui.vertical(|ui| {
                    ui.set_width((width - 8.0).max(1.0));
                    ui.spacing_mut().item_spacing.y = 9.0;
                    ui.add(egui::Label::new(RichText::new(&task.title).font(style::medium(17.0))).wrap());
                    let duration = task.seconds.map(|s| format!("{}:{:02}", s/60, s%60));
                    let meta = [Some(task.model.as_str()).filter(|s| !s.is_empty()), duration.as_deref()]
                        .into_iter().flatten().collect::<Vec<_>>().join(" · ");
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(color(task,&p),task.label());
                        if !meta.is_empty() { ui.weak(meta); }
                    });
                    ui.add_space(5.0);
                    ui.separator();
                    let mut message = |ui: &mut Ui, from_parent: bool, text: &str, key: u64| {
                        if text.is_empty() { return; }
                        ui.add_space(7.0);
                        let agent = if from_parent { parent } else { task.agent };
                        let summary = key == 4 && !task.response.is_empty();
                        ui.with_layout(if from_parent { Layout::right_to_left(Align::Center) }
                            else { Layout::left_to_right(Align::Center) }, |ui| {
                            if summary {
                                ui.weak(t("Report"));
                                return;
                            }
                            let logo = ui.allocate_exact_size(vec2(17.0,17.0),Sense::hover()).0;
                            agent_logo::paint(ui.painter(),logo,agent,p.text,false);
                            ui.label(RichText::new(agent.label()).font(style::medium(13.0)));
                            if from_parent { ui.weak(t("Main session")); }
                        });
                        ui.push_id((&task.key, key), |ui| {
                            if from_parent && ui.available_width() >= 125.0 {
                                rich_text::user_bubble(ui, text, ui.available_width(), font, &p, link);
                            } else {
                                render_markdown_prose(ui, ui.id().value(), text, font, &p, &mut chat.copied_code_key, link);
                            }
                        });
                    };
                    for (i, (parent, text)) in task.history.iter().enumerate() {
                        message(ui, *parent, text, 10 + i as u64);
                    }
                    message(ui, true, &task.brief, 1);
                    if !task.activity.is_empty() {
                        let count = crate::i18n::count(task.activity.len(),t("1 step"),t("{} steps"));
                        egui::CollapsingHeader::new(RichText::new(count).color(p.text_muted))
                            .id_salt(("activity",&task.key)).default_open(task.active()).show(ui, |ui| {
                            for step in &task.activity {
                                ui.horizontal_top(|ui| {
                                    let (glyph,ink) = if step.failed { (icons::WARNING,p.warn) }
                                        else if step.running { (icons::CLOCK,p.accent_text) } else { (icons::CHECK,p.text_muted) };
                                    ui.label(RichText::new(glyph).font(style::icon_font(15.0)).color(ink));
                                    ui.add(egui::Label::new(RichText::new(&step.label).size(12.0).color(p.text_muted)).wrap());
                                });
                            }
                        });
                    }
                    message(ui, false, &task.question, 2);
                    message(ui, true, &task.answer, 3);
                    message(ui, false, &task.response, 5);
                    if task.report != task.question { message(ui, false, &task.report, 4); }
                    ui.add_space(20.0);
                });
            });
        });
    });
    if close { view.selected = None; }
    Rect::from_min_max(rect.min,pos2(detail.left(),rect.bottom()))
}
