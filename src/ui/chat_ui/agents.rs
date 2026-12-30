//! Parent feed, live dependency map and task inspector.
use super::*;
use crate::inline_agents::{AgentView, Task};
use crate::i18n::tf;
use crate::ui::kit;

/// Count the same rows as the menu. Waiting, paused and queued tasks must
/// never inflate the number of agents executing work.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Counts {
    pub running: usize,
    pub waiting: usize,
    pub history: usize,
}

impl Counts {
    pub fn of(tasks: &[Task]) -> Self {
        let mut result = Self::default();
        for task in tasks {
            if task.active() {
                result.running += 1;
            } else if task.in_progress() {
                result.waiting += 1;
            } else {
                result.history += 1;
            }
        }
        result
    }

    pub fn badge(&self, p: &style::Palette) -> (String, Color32) {
        if self.running > 0 {
            (tf("{} running", &[&self.running.to_string()]), p.accent_text)
        } else if self.waiting > 0 {
            (tf("{} waiting", &[&self.waiting.to_string()]), p.warn)
        } else {
            (tf("{} total", &[&self.history.to_string()]), p.text_muted)
        }
    }

    pub fn summary(&self) -> String {
        tf("{} running · {} waiting · {} in history", &[
            &self.running.to_string(), &self.waiting.to_string(), &self.history.to_string(),
        ])
    }
}

fn color(task: &Task, p: &style::Palette) -> Color32 {
    if task.finished() { p.ok } else if task.failed() { p.warn }
    else if task.active() { p.accent_text } else { p.text_muted }
}

/// Two silhouettes at the same stroke weight as the chat history and search glyphs.
pub(super) fn icon(paint: &egui::Painter, center: egui::Pos2, ink: Color32) {
    let stroke = Stroke::new(1.35, ink);
    paint.circle_stroke(center + vec2(-2.5, -2.8), 2.9, stroke);
    let curve = |points: [(f32, f32); 4]| {
        paint.add(egui::epaint::CubicBezierShape::from_points_stroke(
            points.map(|(x,y)| center+vec2(x,y)), false, Color32::TRANSPARENT, stroke));
    };
    curve([(-7.8,5.7),(-7.4,0.4),(2.4,0.4),(2.8,5.7)]);
    curve([(2.5,-5.6),(6.3,-5.2),(6.3,-0.6),(2.5,0.0)]);
    curve([(4.4,1.8),(6.5,2.3),(7.4,3.6),(7.7,5.3)]);
}

fn status_icon(task: &Task) -> &'static str {
    if task.finished() { icons::CHECK_CIRCLE }
    else if task.failed() { icons::WARNING_CIRCLE }
    else if task.active() { icons::CIRCLE_NOTCH }
    else { icons::CLOCK }
}

// Preserve the Active / History split. A malformed provider cycle must
// never recurse forever or cause a task to vanish from the inspector.
fn grouped_rows(tasks: &[Task], active: bool) -> Vec<&Task> {
    let mut children = std::collections::HashMap::<&str, Vec<&Task>>::new();
    let mut roots = Vec::new();
    for task in tasks.iter().filter(|t| t.in_progress() == active) {
        if let Some(key) = task.parent_key.as_deref() { children.entry(key).or_default().push(task); }
        else { roots.push(task); }
    }
    if children.is_empty() { roots.reverse(); return roots; }
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut stack = tasks.iter().filter(|t| t.in_progress() == active).collect::<Vec<_>>();
    stack.extend(roots);
    while let Some(task) = stack.pop() {
        if !seen.insert(&task.key) { continue; }
        rows.push(task);
        if let Some(group) = children.remove(task.key.as_str()) { stack.extend(group); }
    }
    rows
}

fn row(paint: &egui::Painter, r: Rect, task: &Task, selected: bool, hovered: bool, p: &style::Palette) {
    if selected || hovered { paint.rect_filled(r, 8, if selected { p.accent_tint } else { p.hover }); }
    let y = r.center().y;
    let indent = if task.parent_key.is_some() || task.depth.is_some_and(|d| d > 1) {
        14.0 * task.depth.unwrap_or(2).saturating_sub(1).clamp(1, 3) as f32
    } else { 0.0 };
    if indent > 0.0 {
        let corner = pos2(r.left()+indent-4.0, y);
        paint.line_segment([corner-vec2(0.0,12.0),corner], Stroke::new(1.0,p.border));
        paint.line_segment([corner,corner+vec2(6.0,0.0)], Stroke::new(1.0,p.border));
    }
    let x = r.left()+indent+41.0;
    agent_logo::paint(paint, Rect::from_center_size(pos2(r.left()+indent+20.0,y),vec2(18.0,18.0)),task.agent,p.text,false);
    let mut end = r.right()-11.0;
    if r.width() > 250.0 {
        paint.text(pos2(end-4.0,y),Align2::CENTER_CENTER,icons::CARET_RIGHT,style::icon_font(12.0),if hovered { p.text } else { p.text_faint });
        end -= 16.0;
    }
    let label = paint.layout_no_wrap(task.label().into(),style::medium(11.5),p.text_muted);
    let show_status = end-x > label.size().x+142.0;
    if show_status {
        end -= label.size().x;
        paint.galley(pos2(end,y-label.size().y/2.0),label,p.text_muted);
        end -= 6.0;
    }
    paint.text(pos2(end-7.0,y),Align2::CENTER_CENTER,status_icon(task),style::icon_font(14.0),color(task,p));
    let width = end-x-25.0;
    let mut meta = task.child.map_or_else(|| task.agent.label().to_owned(), |id| {
        let edge = task.details.first().filter(|s| s.contains('→')).cloned().unwrap_or_else(|| format!("#{id}"));
        if let Some(ws) = &task.workspace {
            let name = ws.branch.as_deref().filter(|_| width >= 320.0).unwrap_or(ws.label);
            if width < 185.0 { format!("{edge} · {name}") }
            else { format!("{edge} · {} · {name}", task.agent.label()) }
        } else { format!("{edge} · {}", task.agent.label()) }
    });
    if !show_status { meta.push_str(&format!(" · {}",task.label())); }
    else if task.native { meta.push_str(&format!(" · {}",task.kind())); }
    else if let Some(s) = task.seconds { meta.push_str(&format!(" · {}:{:02}",s/60,s%60)); }
    truncated_label(paint,pos2(x,y-9.5),width,&task.title,style::medium(13.0),p.text);
    truncated_label(paint,pos2(x,y+10.0),width,&meta,FontId::proportional(11.5),p.text_muted);
}

fn workspace_info(ui: &mut Ui, task: &Task, p: &style::Palette) {
    let Some(ws) = &task.workspace else { return };
    let (icon, label) = match &ws.branch {
        Some(branch) => (icons::GIT_FORK, format!("{} · {branch}", ws.label)),
        None => (icons::FOLDER, ws.label.to_owned()),
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).font(style::icon_font(14.0)).color(p.accent_text));
        ui.add(egui::Label::new(RichText::new(&label).font(style::medium(12.0))).wrap());
    });
    ui.label(RichText::new(&ws.context).size(11.5).color(p.text_muted));
    ui.horizontal(|ui| {
        let path = ws.path.to_string_lossy();
        let copy = kit::icon_button_ex(ui, icons::LINK_SIMPLE, t("Copy Path"), false, 22.0);
        #[cfg(debug_assertions)]
        if let Some(id) = task.child { crate::devtest::record(format!("workspace-path:{id}"),copy.rect); }
        if copy.clicked() { ui.ctx().copy_text(path.to_string()); }
        let full = crate::paths::contract_tilde(&ws.path);
        let max = (ui.available_width() / 7.0).max(6.0) as usize;
        let shown = if full.chars().count() > max {
            let i = full.char_indices().rev().nth(max-2).map_or(0, |(i,_)| i);
            format!("…{}", &full[i..])
        } else { full };
        ui.add(egui::Label::new(RichText::new(shown).font(style::mono(11.0))
            .color(p.text_muted)).truncate()).on_hover_text(path.as_ref());
    });
}

const MENU_MAX_HEIGHT: f32 = 340.0;

pub(super) enum MenuResult { Stay, Close, StopDelegated }

pub(super) fn menu(ctx: &egui::Context, pane: PaneId, anchor: Rect, chat_height: f32, view: &mut AgentView,
    tasks: &[Task], p: &style::Palette) -> MenuResult
{
    let screen = ctx.content_rect();
    let frame = popover_frame(p);
    let margin = frame.total_margin().sum();
    let width = (screen.width()-34.0).clamp(160.0, 352.0);
    let pos = pos2((anchor.right()-width-margin.x).max(screen.left()+6.0), anchor.bottom()+6.0);
    let max_height = MENU_MAX_HEIGHT.min(chat_height * 0.6).min(screen.bottom() - pos.y - 8.0);
    let mut picked = None;
    let mut stop = false;
    let popup = egui::Area::new(Id::new(("subsessions",pane))).order(Order::Foreground)
        .fixed_pos(pos).movable(false).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            // Leave a thin scroll indicator visible even before the pointer enters the list.
            ui.spacing_mut().scroll.dormant_handle_opacity = 0.45;
            ScrollArea::vertical().id_salt(("subsession-list",pane)).auto_shrink([false,true])
                .min_scrolled_height(0.0)
                .max_height((max_height - margin.y).max(1.0))
                .scroll_source(egui::scroll_area::ScrollSource::ALL)
                .show(ui, |ui| {
                let counts = Counts::of(tasks);
                let mut first = true;
                for (active, label) in [(true,t("Active")), (false,t("History"))] {
                    let mut rows = grouped_rows(tasks, active).into_iter().peekable();
                    if rows.peek().is_none() { continue; }
                    if !first { ui.separator(); }
                    first = false;
                    let (head,_) = ui.allocate_exact_size(vec2(ui.available_width(),25.0),Sense::hover());
                    let caption = if active {
                        tf("{} · {} running · {} waiting", &[label, &counts.running.to_string(), &counts.waiting.to_string()])
                    } else {
                        format!("{label} · {}", counts.history)
                    };
                    truncated_label(ui.painter(), head.left_center()+vec2(10.0,0.0),
                        head.width()-20.0, &caption, style::semibold(11.5), p.text_muted);
                    if active && tasks.iter().any(|t| t.child.is_some() && t.in_progress() && t.state != "ready") {
                        let response = ui.small_button(t("Stop all delegated tasks"))
                            .on_hover_text(t("Interrupt managed child sessions and cancel their queued work."));
                        #[cfg(debug_assertions)]
                        crate::devtest::record("stop-all-delegated", response.rect);
                        stop = response.clicked();
                    }
                    for (_index, task) in rows.enumerate() {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(),50.0),Sense::hover());
                        let click = ui.interact(r,ui.id().with(&task.key),Sense::click());
                        if !ui.is_rect_visible(r) { continue; }
                        #[cfg(debug_assertions)]
                        {
                            let visible = r.intersect(ui.clip_rect());
                            if task.workflow { crate::devtest::record("native-workflow", visible); }
                            if task.parent_key.is_some() { crate::devtest::record("nested-agent", visible); }
                            crate::devtest::record(format!("subsession:{}",task.key), visible);
                            crate::devtest::record(format!("agent-row:{active}:{_index}"), visible);
                        }
                        row(&ui.painter_at(r),r,task,view.selected.as_ref()==Some(&task.key),click.hovered(),p);
                        if click.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&task.title).clicked() {
                            picked = Some(task.key.clone());
                        }
                    }
                }
            });
        });
    });
    #[cfg(debug_assertions)]
    crate::devtest::record("agent-menu", popup.response.rect);
    let close = picked.is_some() || clicked_outside(ctx,popup.response.rect,anchor);
    if picked.is_some() { view.selected = picked; }
    if stop { MenuResult::StopDelegated } else if close { MenuResult::Close } else { MenuResult::Stay }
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
        let label = if tasks.iter().all(|item| item.child.is_some()) {
            tf("Agent reports · {} of {} ready", &[&done.to_string(), &tasks.len().to_string()])
        } else {
            tf("Delegated tasks · {} of {} completed", &[&done.to_string(), &tasks.len().to_string()])
        };
        let text = paint.text(r.left_center()+vec2(23.0,0.0), Align2::LEFT_CENTER, label, style::medium(12.5), p.text_muted);
        if text.right()+14.0 < r.right() {
            let rail = Rect::from_min_max(pos2(text.right()+14.0,r.center().y-2.0), pos2(r.right(),r.center().y+2.0));
            let width = rail.width()/tasks.len() as f32;
            for (i, task) in tasks.iter().enumerate() {
                let x = rail.left()+i as f32*width;
                let ink = if task.in_progress() && !task.active() { p.border_strong } else { color(task,p) };
                paint.rect_filled(Rect::from_min_size(pos2(x,rail.top()),vec2((width-2.0).max(0.5),4.0)),2,ink);
            }
        }
        if click.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            view.folded.insert(tasks[0].anchor, !folded);
            if !folded { view.selected = None; }
        }
        if folded { return; }
    }
    for a in tasks {
        let (r, response) = ui.allocate_exact_size(vec2(w, 50.0), Sense::click());
        if !ui.is_rect_visible(r) { continue; }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("chat-agent:{}", a.key), r);
        let active = view.selected.as_deref() == Some(a.key.as_str());
        row(&ui.painter_at(r),r,a,active,response.hovered(),p);
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&a.title).clicked() {
            view.selected = (!active).then(|| a.key.clone());
        }
    }
}

pub(super) fn inspector(ui: &mut Ui, rect: Rect, chat: &mut ChatSession, tasks: &[Task],
    focused: bool, font: f32, link: &mut Option<(Option<PaneId>, String)>) -> Rect {
    let view = &mut chat.agents;
    let parent = chat.agent;
    let Some(key) = &view.selected else { return rect };
    let Some(index) = tasks.iter().position(|a| &a.key == key) else { view.selected = None; return rect };
    let task = &tasks[index];
    let peer = view.compare.and_then(|id| tasks.iter().find(|other| other.child == Some(id) && other.key != task.key));
    let mut detail = rect;
    if peer.is_none() && rect.width() >= 870.0 { detail.min.x = rect.right() - (rect.width()*0.40).clamp(390.0,560.0); }
    let p = style::pal(ui);
    let panel = ui.painter_at(detail);
    panel.rect_filled(detail,0,style::over(p.canvas,p.surface,0.55));
    panel.vline(detail.left(),detail.y_range(),Stroke::new(1.0,p.border));
    let mut close = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
    let n = tasks.len();
    let top = Rect::from_min_size(detail.min,vec2(detail.width(),44.0));
    panel.hline(top.x_range(),top.bottom()-0.5,Stroke::new(1.0,p.border));
    let bar = top.shrink2(vec2(12.0,8.0));
    ui.scope_builder(UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(detail));
        ui.spacing_mut().item_spacing.x = 2.0;
        let exit = kit::icon_button_ex(ui, icons::X, t("Close"), false, 28.0);
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-agent-close", exit.rect);
        close |= exit.clicked();
        if n > 1 && bar.width() >= 100.0 {
            let (divider,_) = ui.allocate_exact_size(vec2(13.0,14.0),Sense::hover());
            panel.vline(divider.center().x,divider.y_range(),Stroke::new(1.0,p.border_strong));
            for (glyph,tip,next) in [(icons::ARROW_RIGHT,t("Next agent"),(index+1)%n),
                (icons::ARROW_LEFT,t("Previous agent"),(index+n-1)%n)] {
                let button = kit::icon_button_ex(ui,glyph,tip,false,26.0);
                #[cfg(debug_assertions)]
                crate::devtest::record(if glyph == icons::ARROW_RIGHT { "chat-agent-next" } else { "chat-agent-prev" }, button.rect);
                if button.clicked() {
                    view.selected = Some(tasks[next].key.clone());
                }
            }
            if bar.width() >= 244.0 {
                ui.add_space(6.0);
                ui.label(RichText::new(format!("{} / {n}",index+1)).font(style::medium(12.0)).color(p.text_muted));
            }
        }
        let room = ui.available_rect_before_wrap();
        if room.width() >= 36.0 {
            let logo = Rect::from_center_size(room.left_center()+vec2(16.0,0.0),vec2(17.0,17.0));
            agent_logo::paint(&panel,logo,task.agent,p.text,false);
            if room.width() > 100.0 {
                let name = panel.layout_no_wrap(task.agent.label().into(),style::medium(13.0),p.text);
                let lock = (room.left()+40.0+name.size().x).min(room.right()-11.0);
                truncated_label(&panel,room.left_center()+vec2(33.0,0.0),lock-room.left()-39.0,
                    task.agent.label(),style::medium(13.0),p.text);
                let mark = panel.text(pos2(lock+4.0,room.center().y),Align2::CENTER_CENTER,
                    icons::LOCK_SIMPLE,style::icon_font(13.0),p.text_faint);
                ui.interact(mark.expand(4.0),ui.id().with("agent-lock"),Sense::hover()).on_hover_text(t("Read only. Send instructions in the parent chat."));
            }
        }
    });
    let body = Rect::from_min_max(top.left_bottom(),detail.max);
    if let Some(other) = peer {
        ui.scope_builder(UiBuilder::new().max_rect(body.shrink(12.0)).layout(Layout::top_down(Align::LEFT)), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            let back = kit::secondary(ui,Some(icons::ARROW_U_UP_LEFT),t("Back to details"));
            #[cfg(debug_assertions)]
            crate::devtest::record("agent-compare-back",back.rect);
            if back.clicked() { view.compare = None; }
            let wide = ui.available_width() >= 630.0;
            let area = ui.available_rect_before_wrap().shrink(5.0);
            for (i,item) in [task,other].into_iter().enumerate() {
                let mut col = area;
                if wide {
                    if i == 0 { col.max.x = area.center().x-6.0; } else { col.min.x = area.center().x+6.0; }
                } else if i == 0 { col.max.y = area.center().y-6.0; } else { col.min.y = area.center().y+6.0; }
                ui.painter().rect_filled(col,10,p.surface);
                ui.scope_builder(UiBuilder::new().max_rect(col.shrink(12.0)).id_salt(&item.key), |ui| {
                    ui.set_clip_rect(col.intersect(ui.clip_rect()));
                    ScrollArea::vertical().auto_shrink([false,false]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&item.title).font(style::semibold(17.0))).wrap());
                        ui.colored_label(color(item,&p),item.label());
                        ui.label(RichText::new(&item.model).size(12.0).color(p.text_muted));
                        workspace_info(ui,item,&p);
                        if let Some(id) = item.child && kit::secondary(ui,Some(icons::CHAT_CENTERED_TEXT),t("View child chat")).clicked() {
                            view.open_child = Some(id);
                        }
                        for line in &item.details { ui.label(line); }
                        ui.separator();
                        for step in item.activity.iter().rev().take(4).rev() {
                            ui.colored_label(if step.failed { p.warn } else { p.text_muted },&step.label);
                        }
                        let summary = [(item.child, &item.report), (item.child, &item.response), (None, &item.brief)];
                        if let Some((origin, text)) = summary.into_iter().find(|(_,s)| !s.is_empty()) {
                            let mut clicked = None;
                            render_markdown_prose(ui,ui.id().value(),text,font,&p,&mut chat.copied_code_key,&mut clicked);
                            if let Some(url) = clicked { *link = Some((origin, url)); }
                        }
                    });
                });
            }
        });
        if close { view.compare = None; }
        return Rect::from_min_max(rect.min,pos2(rect.left(),rect.bottom()));
    }
    view.compare = None;
    ui.scope_builder(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::LEFT)), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(body));
        ScrollArea::vertical().id_salt(("agent-detail",&task.key)).auto_shrink([false,false]).show(ui, |ui| {
            let pad = if detail.width() < 310.0 { 14 } else { 22 };
            egui::Frame::NONE.inner_margin(Margin::symmetric(pad,20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(egui::Label::new(RichText::new(&task.title).font(style::semibold(19.0))).wrap());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new(status_icon(task)).font(style::icon_font(15.0)).color(color(task,&p)));
                    ui.label(RichText::new(task.label()).font(style::medium(12.0)).color(p.text));
                    ui.label(RichText::new("·").color(p.text_faint));
                    ui.label(RichText::new(task.kind()).size(12.0).color(p.text_muted));
                    let duration = task.seconds.map(|s| format!("{}:{:02}", s/60, s%60));
                    for field in [Some(task.model.as_str()),duration.as_deref()].into_iter().flatten().filter(|s| !s.is_empty()) {
                        ui.label(RichText::new("·").color(p.text_faint));
                        ui.label(RichText::new(field).size(12.0).color(p.text_muted));
                    }
                });
                if let Some(parent) = task.parent_key.as_ref().and_then(|k| tasks.iter().find(|t| &t.key == k)) {
                    if ui.link(tf("Parent · {}", &[&parent.title])).clicked() { view.selected = Some(parent.key.clone()); }
                } else if task.depth.is_some_and(|n| n > 1) {
                    ui.colored_label(p.text_muted, t("Nested agent · parent not reported"));
                }
                if task.workflow {
                    let count = tasks.iter().filter(|t| t.parent_key.as_ref() == Some(&task.key)).count();
                    let label = if count == 0 { t("Only the workflow was reported. Individual agents may not be visible.").to_owned() }
                        else { tf("Reported child tasks · {}", &[&count.to_string()]) };
                    ui.add(egui::Label::new(RichText::new(label).size(12.0).color(p.text_muted)).wrap());
                }
                if task.state == "unconfirmed" {
                    ui.colored_label(p.warn, t("Connection lost. Background work may still be running."));
                }
                if let Some(tokens) = task.tokens {
                    ui.colored_label(p.text_muted, tf("Reported tokens · {}", &[&tokens.to_string()]));
                }
                workspace_info(ui,task,&p);
                for line in &task.details {
                    ui.add(egui::Label::new(RichText::new(line).size(12.0).color(p.text_muted)).wrap());
                }
                if let Some(child) = task.child {
                    let open = kit::secondary(ui, Some(icons::CHAT_CENTERED_TEXT), t("View child chat"));
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("open-worker:{child}"),open.rect);
                    if open.clicked() { view.open_child = Some(child); }
                    dependency_map(ui,tasks,child,view,&p);
                }
                ui.add_space(7.0);
                ui.separator();
                let mut last_logo = None;
                let mut message = |ui: &mut Ui, from_parent: bool, text: &str, key: u64| {
                    if text.is_empty() { return; }
                    ui.add_space(10.0);
                    let agent = if from_parent { parent } else { task.agent };
                    ui.push_id((&task.key, key), |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let logo = ui.allocate_exact_size(vec2(17.0,17.0),Sense::hover()).0;
                            if let Some(start) = last_logo {
                                ui.painter().vline(logo.center().x, start..=logo.top()-6.0, Stroke::new(1.0,p.border_strong));
                            }
                            last_logo = Some(logo.bottom()+6.0);
                            agent_logo::paint(ui.painter(),logo,agent,p.text,false);
                            ui.label(RichText::new(agent.label()).font(style::semibold(13.0)).color(p.text));
                            if from_parent && ui.available_width() > 92.0 {
                                ui.label(RichText::new(t("Main session")).size(11.5).color(p.text_faint));
                            }
                        });
                        egui::Frame::NONE.inner_margin(Margin { left: 27, ..Default::default() }).show(ui, |ui| {
                            let mut clicked = None;
                            render_markdown_prose(ui, ui.id().value(), text, font, &p, &mut chat.copied_code_key, &mut clicked);
                            if let Some(url) = clicked {
                                let origin = if from_parent { None } else { task.child };
                                *link = Some((origin, url));
                            }
                        });
                    });
                };
                for (i, (parent, text)) in task.history.iter().enumerate() {
                    message(ui, *parent, text, 10 + i as u64);
                }
                message(ui, true, &task.brief, 1);
                if !task.activity.is_empty() {
                    egui::Frame::NONE.inner_margin(Margin { left: 27, ..Default::default() }).show(ui, |ui| {
                        let count = crate::i18n::count(task.activity.len(),t("1 step"),t("{} steps"));
                        egui::CollapsingHeader::new(RichText::new(count).color(p.text_muted))
                            .id_salt(("activity",&task.key)).default_open(task.active()).show(ui, |ui| {
                            for step in &task.activity {
                                ui.horizontal_top(|ui| {
                                    let (glyph,ink) = if step.failed { (icons::WARNING,p.warn) }
                                        else if step.running { (icons::CLOCK,p.accent_text) }
                                        else if task.native { (icons::CIRCLE,p.text_faint) }
                                        else { (icons::CHECK,p.text_muted) };
                                    ui.label(RichText::new(glyph).font(style::icon_font(15.0)).color(ink));
                                    ui.add(egui::Label::new(RichText::new(&step.label).size(12.0).color(p.text_muted)).wrap());
                                });
                            }
                        });
                    });
                }
                message(ui, false, &task.question, 2);
                message(ui, true, &task.answer, 3);
                message(ui, false, &task.response, 5);
                if !task.report.is_empty() && task.report != task.question {
                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::FILE_TEXT).font(style::icon_font(16.0)).color(p.text_muted));
                        ui.label(RichText::new(t("Report")).font(style::semibold(13.0)).color(p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let id = ui.id().with((&task.key,"copy-report"));
                            let copied = ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or_default());
                            let copy = kit::icon_button_ex(ui,if copied { icons::CHECK } else { icons::COPY },
                                t("Copy report"),false,24.0);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("chat-agent-report-copy",copy.rect);
                            if copy.clicked() { ui.ctx().copy_text(task.report.clone()); }
                            if copy.clicked() || (copied && !copy.hovered()) {
                                ui.ctx().data_mut(|d| d.insert_temp(id,copy.clicked()));
                            }
                        });
                    });
                    ui.push_id((&task.key,"report"), |ui| {
                        let mut clicked = None;
                        render_markdown_prose(ui, ui.id().value(), &task.report, font, &p, &mut chat.copied_code_key, &mut clicked);
                        if let Some(url) = clicked { *link = Some((task.child, url)); }
                    });
                }
            });
        });
    });
    if close { view.selected = None; }
    Rect::from_min_max(rect.min,pos2(detail.left(),rect.bottom()))
}

/// Topological creation order puts every prerequisite above its consumers.
/// Each source gets a vertical lane, so fan-out shares a single stroke.
fn dependency_map(ui: &mut Ui, tasks: &[Task], current: PaneId, view: &mut AgentView, p: &style::Palette) {
    let mut rows: Vec<_> = tasks.iter().filter_map(|t| t.child.map(|id| (id,t))).collect();
    if rows.len() < 2 { return; }
    rows.sort_by_key(|(id,_)| *id);
    let sources: Vec<_> = rows.iter().filter(|(id,_)| rows.iter().any(|(_,t)| t.dependencies.contains(id)))
        .map(|(id,_)| *id).collect();
    ui.add_space(5.0);
    let count = rows.iter().filter(|(_,t)| t.finished()).count();
    let title = tf("Workflow · {} of {} reports ready", &[&count.to_string(),&rows.len().to_string()]);
    ui.label(RichText::new(title).font(style::semibold(12.0)).color(p.text_muted));
    let h = 36.0;
    let (area,_) = ui.allocate_exact_size(vec2(ui.available_width(),h*rows.len() as f32),Sense::hover());
    let paint = ui.painter_at(area);
    let x = area.left()+10.0+sources.len() as f32*8.0;
    let mid = |i: usize| area.top()+(i as f32+0.5)*h;
    for (i,(id,task)) in rows.iter().enumerate() {
        for source in &task.dependencies {
            let Some(lane) = sources.iter().position(|s| s == source) else { continue };
            let Some((prev,(_,from))) = rows.iter().enumerate().find(|(_,r)| r.0 == *source) else { continue };
            let left = area.left()+3.0+8.0*lane as f32;
            let ink = if *source == current || *id == current { color(from,p) } else { p.border_strong };
            paint.add(egui::Shape::line(vec![pos2(x,mid(prev)),pos2(left,mid(prev)),pos2(left,mid(i)),pos2(x,mid(i))],Stroke::new(1.3,ink)));
            paint.add(egui::Shape::line(vec![pos2(x-10.0,mid(i)-3.0),pos2(x-6.0,mid(i)),pos2(x-10.0,mid(i)+3.0)],Stroke::new(1.2,ink)));
        }
    }
    for (i,(id,item)) in rows.iter().enumerate() {
        let center = pos2(x,mid(i));
        paint.circle_filled(center,6.0,p.surface);
        paint.circle_filled(center,4.0,color(item,p));
        let r = Rect::from_min_max(pos2(x+10.0,mid(i)-16.0),pos2(area.right(),mid(i)+16.0));
        let compare = *id != current && r.width() > 130.0;
        let mut row = r;
        if compare { row.max.x -= 32.0; }
        let response = ui.interact(row,ui.id().with(("agent-row",id)),Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("workflow-node:{id}"),row);
        if response.hovered() || *id == current {
            paint.rect_filled(r,7,if *id == current { p.accent_tint } else { p.hover });
        }
        let mut right = row.right()-5.0;
        if row.width() > 210.0 {
            right = paint.text(pos2(right,mid(i)),Align2::RIGHT_CENTER,item.label(),style::medium(11.0),color(item,p)).left()-9.0;
        }
        truncated_label(&paint,row.left_center()+vec2(7.0,0.0),(right-row.left()-7.0).max(1.0),
            &format!("#{id}  {}",item.title),style::medium(12.0),p.text);
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&item.title).clicked() {
            view.selected = Some(item.key.clone());
        }
        if compare {
            let button = Rect::from_center_size(r.right_center()-vec2(15.0,0.0),vec2(28.0,28.0));
            let resp = ui.interact(button,ui.id().with(("compare",id)),Sense::click());
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("workflow-compare:{id}"),button);
            if resp.hovered() { paint.rect_filled(button,6,p.hover); }
            let b = button.shrink(7.0);
            paint.rect_stroke(b,2,Stroke::new(1.2,p.text_muted),StrokeKind::Inside);
            paint.vline(b.center().x,b.y_range(),Stroke::new(1.2,p.text_muted));
            if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("Compare side by side")).clicked() {
                view.compare = Some(*id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_rows_handle_cycles_and_missing_parents_without_hiding_tasks() {
        let tasks = [("b","a"),("a","b"),("c","unknown"),("root",""),("child","root")]
            .map(|(key,parent)| serde_json::from_value(serde_json::json!({
                "key":key, "provider":"claude", "native":true, "state":"done", "title":"Review",
                "parent_key":(!parent.is_empty()).then_some(parent), "workflow":key=="root",
                "model":"", "brief":"", "question":"", "answer":"", "report":"", "activity":[]
            })).unwrap());
        let rows = grouped_rows(&tasks, false);
        assert_eq!(rows[0].key, "root");
        assert_eq!(rows[1].key, "child");
        assert_eq!(rows.len(), tasks.len());
        assert_eq!(rows.iter().map(|t| &t.key).collect::<std::collections::HashSet<_>>().len(), tasks.len());
    }

    #[test]
    fn counts_keep_waiting_and_interrupted_agents_out_of_running() {
        let tasks = ["working", "background", "needs_input", "paused", "queued", "done", "interrupted"]
            .map(|state| serde_json::from_value(serde_json::json!({
                "key":state, "provider":"codex", "native":false, "state":state, "title":"Review",
                "model":"", "brief":"", "question":"", "answer":"", "report":"", "activity":[]
            })).unwrap());
        assert_eq!(Counts::of(&tasks), Counts { running: 2, waiting: 3, history: 2 });
        assert_eq!(Counts::of(&tasks[5..]), Counts { running: 0, waiting: 0, history: 2 });
        assert_eq!(Counts::of(&[]), Counts::default());
    }
}
