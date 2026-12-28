//! A project without tabs owns no process. Opening a session uses the same
//! account-aware resume action as the in-chat session switcher.
use eframe::egui::{self, Align2, CursorIcon, FontId, Rect, Sense, Stroke, StrokeKind, Ui, vec2};
use tc_core::ProjectId;

use super::{chat_ui::truncated_label, dialogs, icons, kit, style};
use crate::{actions::Action, app::App, i18n::t};

impl App {
    pub(super) fn project_home(&mut self, ui: &mut Ui, id: ProjectId, area: Rect) {
        if area.width() < 90.0 || area.height() < 32.0 { return; }
        let Some(project) = self.project(id) else { return };
        let name = project.name.clone();
        let path = project.path.display().to_string();
        let color = project.color32();
        let letters = project.letters();
        let loading = self.sessions_running.contains(&id);
        let rows = self.merged_project_sessions(id);
        let p = style::pal(ui);
        let width = (area.width() - 36.0).min(612.0);
        let stacked = width < 458.0;
        let top = ((area.height() - 410.0) * 0.34).clamp(16.0, 148.0);
        let rect = Rect::from_center_size(area.center(), vec2(width, area.height()-8.0));
        let filter = egui::Id::new(("project-home-filter", id));
        let mut query = ui.data(|d| d.get_temp::<String>(filter)).unwrap_or_default();
        #[cfg(debug_assertions)]
        crate::devtest::record("project-home", rect);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(rect));
            egui::ScrollArea::vertical().id_salt(("project-home",id)).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(top);
                let w = ui.available_width();
                let (head, resp) = ui.allocate_exact_size(vec2(w, 50.0), Sense::hover());
                resp.on_hover_text(&path);
                let tile = Rect::from_center_size(head.left_center()+vec2(23.0, 0.0), vec2(46.0,46.0));
                kit::paint_project_tile(ui.painter(), tile, &letters, color, ui.visuals().dark_mode);
                truncated_label(ui.painter(), head.left_center()+vec2(61.0,-10.0), w-62.0, &name, style::semibold(22.0), p.text);
                truncated_label(ui.painter(), head.left_center()+vec2(62.0,14.0), w-62.0, &path, style::mono(11.5), p.text_muted);
                ui.add_space(24.0);
                let card_w = if stacked { w } else { (w-12.0)*0.5 };
                let (cards, _) = ui.allocate_exact_size(vec2(w, if stacked { 144.0 } else { 68.0 }), Sense::hover());
                for (second, tag, icon, title, hint, action) in [
                    (false, "home-agent", icons::SPARKLE, t("Run agent"), t("Start a new chat"), Action::PickPreset),
                    (true, "home-terminal", icons::TERMINAL_WINDOW, t("Open terminal"), t("Run shell commands"), Action::NewTab),
                ] {
                    let at = if !second { cards.min } else if stacked { cards.min+vec2(0.0,76.0) } else { cards.min+vec2(card_w+12.0,0.0) };
                    let r = Rect::from_min_size(at,vec2(card_w,68.0));
                    let resp = ui.interact(r, ui.id().with(tag), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    #[cfg(debug_assertions)]
                    crate::devtest::record(tag,r);
                    let hot = resp.hovered() || resp.has_focus();
                    let pt = ui.painter_at(r);
                    let ink = if second { p.text_muted } else { p.accent_text };
                    pt.rect(r, 12, if hot { p.hover } else if second { p.surface } else { p.accent_tint },
                        Stroke::new(1.0, if hot { p.accent_text } else if second { p.border_strong } else { style::soft(p.accent_text,0.32) }), StrokeKind::Inside);
                    pt.text(r.left_center()+vec2(25.0,0.0), Align2::CENTER_CENTER, icon, style::icon_font(22.0), ink);
                    let mut room = card_w-58.0;
                    if let Some(keys) = kit::keys(&action) {
                        let kw = kit::kbd_width(&pt,keys);
                        if room-kw > 135.0 {
                            kit::paint_kbd_text(&pt, r.right_center()-vec2(kw+12.0,0.0),keys,&p);
                            room -= kw+6.0;
                        }
                    }
                    truncated_label(&pt,r.left_center()+vec2(47.0,-10.0), room,title,style::semibold(14.0),p.text);
                    truncated_label(&pt,r.left_center()+vec2(47.0,10.0),room,hint,FontId::proportional(12.0),p.text_muted);
                    if resp.on_hover_text(kit::tip(hint,action.clone())).clicked() { self.actions.push(action); }
                }
                ui.add_space(28.0);
                ui.horizontal(|ui| {
                    let search = !rows.is_empty() || !query.is_empty();
                    let wide = w >= 370.0;
                    let sw = if wide && search { (w*0.45).min(226.0) } else { 0.0 };
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (r,_) = ui.allocate_exact_size(vec2((w-sw-40.0).max(1.0),30.0),Sense::hover());
                    truncated_label(ui.painter(),r.left_center(),r.width(),t("Recent sessions"),style::semibold(14.0),p.text);
                    if sw > 0.0 {
                        let _response = kit::field(ui,filter,&mut query,Some(icons::MAGNIFYING_GLASS),t("Search sessions…"),sw,true);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("home-search", _response.rect);
                    }
                    let refresh = kit::icon_button_ex(ui,icons::ARROWS_CLOCKWISE,t("Refresh sessions"),false,26.0);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("home-refresh",refresh.rect);
                    if refresh.clicked() && !loading { self.request_project_sessions_refresh(id, std::time::Duration::ZERO); }
                });
                if w < 370.0 && (!rows.is_empty() || !query.is_empty()) {
                    let _response = kit::field(ui,filter,&mut query,Some(icons::MAGNIFYING_GLASS),t("Search sessions…"),w,true);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("home-search", _response.rect);
                }
                ui.add_space(10.0);
                let needle = query.to_lowercase();
                let mut shown = 0;
                for row in &rows {
                    if !tc_chat::interactive(row.agent) { continue; }
                    let mut meta = row.agent.label().to_string();
                    for part in [row.profile_id.as_deref(),row.branch.as_deref()].into_iter().flatten() {
                        meta.push_str(" · ");
                        meta.push_str(part);
                    }
                    if !needle.is_empty() {
                        let haystack = format!("{} {} {}", row.title,meta,row.id).to_lowercase();
                        if !needle.split_whitespace().all(|word| haystack.contains(word)) { continue; }
                    }
                    shown += 1;
                    let (r,resp) = ui.allocate_exact_size(vec2(w,56.0),Sense::click());
                    if !ui.is_rect_visible(r) { continue; }
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("home-session-{shown}"),r.intersect(ui.clip_rect()));
                    let pt = ui.painter_at(r);
                    pt.hline(r.x_range(), r.top(), Stroke::new(1.0,p.border));
                    let hot = resp.hovered() || resp.has_focus();
                    if hot { pt.rect_filled(r.shrink(1.0),8,p.hover); }
                    kit::paint_agent_avatar(&pt,Rect::from_center_size(r.left_center()+vec2(20.0,0.0),vec2(21.0,21.0)),Some(row.agent),&p);
                    let mut room = w-48.0;
                    if w > 260.0 {
                        let time = dialogs::ago(row.updated);
                        let age = pt.text(r.right_center()-vec2(32.0,0.0),Align2::RIGHT_CENTER,time,style::medium(11.5),p.text_muted);
                        pt.text(r.right_center()-vec2(13.0,0.0),Align2::CENTER_CENTER,icons::ARROW_RIGHT,style::icon_font(15.0),if hot { p.accent_text } else { p.text_muted });
                        room -= age.width()+36.0;
                    }
                    truncated_label(&pt,r.left_center()+vec2(41.0,-9.0),room,&row.title,style::medium(13.5),p.text);
                    truncated_label(&pt,r.left_center()+vec2(41.0,10.0),room,&meta,FontId::proportional(11.5),p.text_muted);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&row.title).clicked() {
                        self.actions.push(Action::ResumeProjectSession { project:id, agent:row.agent,
                            session_id:row.id.clone(), profile_id:row.profile_id.clone() });
                        query.clear();
                    }
                }
                if shown == 0 {
                    let label = if loading { t("Loading recent sessions…") }
                        else if !needle.is_empty() { t("No matching sessions") }
                        else { t("Your agent chats for this project will appear here.") };
                    ui.separator();
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new(label).size(13.0).color(p.text_muted));
                }
                ui.add_space(22.0);
            });
        });
        ui.data_mut(|d| d.insert_temp(filter,query));
    }
}
