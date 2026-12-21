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
        let label = tf("Agents · {} of {} completed", &[&done.to_string(), &tasks.len().to_string()]);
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
    for a in tasks {
        let (r, response) = ui.allocate_exact_size(vec2(w, 55.0), Sense::click());
        if !ui.is_rect_visible(r) { continue; }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("chat-agent:{}", a.key), r);
        let paint = ui.painter_at(r);
        let active = view.selected.as_deref() == Some(a.key.as_str());
        if response.hovered() || active { paint.rect_filled(r, 8, p.hover); }
        let pos = r.left_top();
        agent_logo::paint(&paint, Rect::from_min_size(pos+vec2(8.0,10.0),vec2(18.0,18.0)),a.agent,p.text,false);
        let provider = if a.native { tf("{} subagent", &[a.agent.label()]) } else { a.agent.label().to_owned() };
        let compact = w < 480.0;
        let width = w - if compact { 63.0 } else { 204.0 };
        truncated_label(&paint, pos+vec2(36.0,18.0), width, &a.title, style::medium(13.5), p.text);
        let description = if compact { format!("{provider} · {}",a.label()) } else {
            let last = a.activity.last().map_or("", |s| s.label.as_str());
            let info = if !a.report.is_empty() { &a.report } else { last };
            if info.is_empty() { provider } else { format!("{provider} · {info}") }
        };
        truncated_label(&paint, pos+vec2(36.0,38.0),width,&description,FontId::proportional(12.0),p.text_muted);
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

pub(super) fn inspector(ui: &mut Ui, rect: Rect, parent: AgentKind, tasks: &[Task], view: &mut AgentView, focused: bool) -> Rect {
    let Some(key) = &view.selected else { return rect };
    let Some(index) = tasks.iter().position(|a| &a.key == key) else { view.selected = None; return rect };
    let task = &tasks[index];
    let mut detail = rect;
    if rect.width() >= 780.0 { detail.min.x = rect.right() - (rect.width()*0.34).clamp(330.0,460.0); }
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
                ui.label(t("Read only"));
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
            ui.spacing_mut().item_spacing.y = 9.0;
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let logo = ui.allocate_exact_size(vec2(18.0,18.0),Sense::hover()).0;
                agent_logo::paint(ui.painter(),logo,task.agent,p.text,false);
                ui.label(task.agent.label());
                ui.colored_label(color(task,&p),task.label());
            });
            ui.label(RichText::new(&task.title).font(style::medium(18.0)));
            let duration = task.seconds.map(|s| format!("{}:{:02}", s/60, s%60));
            let meta = [Some(task.model.as_str()).filter(|s| !s.is_empty()), duration.as_deref()]
                .into_iter().flatten().collect::<Vec<_>>().join(" · ");
            if !meta.is_empty() { ui.weak(meta); }
            if !task.brief.is_empty() && task.brief != task.title { ui.label(&task.brief); }
            if !task.question.is_empty() {
                ui.separator();
                ui.strong(format!("{} → {}",task.agent.label(),parent.label()));
                ui.label(&task.question);
                if !task.answer.is_empty() {
                    ui.strong(parent.label());
                    ui.label(&task.answer);
                }
            }
            if !task.report.is_empty() {
                ui.separator();
                ui.strong(t("Last report"));
                ui.label(&task.report);
            }
            if !task.activity.is_empty() {
                ui.separator();
                ui.strong(t("Activity"));
                for step in &task.activity {
                    ui.horizontal_top(|ui| {
                        let (glyph,ink) = if step.failed { (icons::WARNING,p.warn) }
                            else if step.running { (icons::CLOCK,p.accent_text) } else { (icons::CHECK,p.text_muted) };
                        ui.label(RichText::new(glyph).font(style::icon_font(15.0)).color(ink));
                        ui.add(egui::Label::new(&step.label).wrap());
                    });
                }
            }
        });
    });
    if close { view.selected = None; }
    Rect::from_min_max(rect.min,pos2(detail.left(),rect.bottom()))
}
