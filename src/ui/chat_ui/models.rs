use super::*;
use crate::ui::profiles_ui::{Meter, meter_color, profile_meters};
use tc_chat::ModelOption;

const PROVIDERS: [AgentKind; 3] = [AgentKind::Codex, AgentKind::Claude, AgentKind::Antigravity];

fn provider_name(agent: AgentKind) -> &'static str {
    if agent == AgentKind::Antigravity { "Agy" } else { agent.label() }
}

fn model_matches(agent: AgentKind, model: &ModelOption, query: &str) -> bool {
    if query.is_empty() { return true; }
    let text = format!("{} {} {} {} {} {}", agent.label(), provider_name(agent), agent.slug(), model.label, model.id,
        model.tag.as_deref().unwrap_or_default()).to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

struct Provider {
    agent: AgentKind,
    profile: Option<String>,
    accounts: Vec<Account>,
}

struct Account {
    id: String,
    meters: Vec<Meter>,
}

impl App {
    pub(super) fn chat_model_popup(&mut self, ctx: &egui::Context, pane: PaneId, anchor: Rect, p: &style::Palette) -> bool {
        let Some(c) = self.chats.get(&pane) else { return true };
        let agent = c.agent;
        let busy = c.turn_state.is_busy();
        let account_view = match c.active_popover {
            ChatPopover::Account(kind) => Some(kind),
            _ => None,
        };
        let profiles = self.effective_profiles();
        let Some(source) = self.panes.get(&pane) else { return true };
        let providers = PROVIDERS.map(|kind| {
            let profile = if kind == agent {
                self.resolved_pane_profile_id(source, kind, &profiles)
            } else {
                self.preferred_profile_for(kind, Some(source.project)).map(|pr| pr.id)
            };
            let accounts = profiles.iter().filter(|pr| pr.agent == kind && pr.enabled).map(|pr| {
                let meters = self.profiles_rt.get(&pr.id)
                    .filter(|_| kind != AgentKind::Antigravity || self.is_agy_profile_active(&pr.id))
                    .map(|rt| profile_meters(pr, rt, crate::profiles::now_unix_secs()))
                    .unwrap_or_default();
                Account { id: pr.id.clone(), meters }
            }).collect();
            Provider { agent: kind, profile, accounts }
        });
        let screen = ctx.content_rect();
        let width = (screen.width()-34.0).clamp(232.0,450.0);
        let left = (width*0.36).clamp(98.0,166.0);
        let x = (anchor.right()-width-18.0).clamp(screen.left()+8.0,(screen.right()-width-26.0).max(screen.left()+8.0));
        let y = anchor.top()-9.0;
        let list_height = (y-screen.top()-156.0).clamp(130.0,220.0);
        let mut action = None;
        let mut switch_view = None;
        let mut close = false;
        let mut filter = c.model_filter.clone();
        let popup = egui::Area::new(Id::new(("chat-pop-model", pane)))
            .order(Order::Foreground).movable(false).pivot(Align2::LEFT_BOTTOM).fixed_pos(pos2(x,y))
            .show(ctx, |ui| {
                popover_frame(p).show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let search_id = Id::new(("chat-model-filter", pane));
                    let enter = ctx.memory(|m| m.has_focus(search_id))
                        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                    ui.allocate_ui_with_layout(vec2(width,36.0),Layout::left_to_right(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(icons::MAGNIFYING_GLASS).font(style::icon_font(16.0)).color(p.text_muted));
                        let response = ui.add(TextEdit::singleline(&mut filter).id(search_id).frame(egui::Frame::NONE)
                            .font(FontId::proportional(13.0)).desired_width(width-64.0)
                            .hint_text(t("Search models across providers")));
                        if response.changed() { switch_view = Some(ChatPopover::AgentModel); }
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-model-filter",response.rect);
                        if !filter.is_empty() && ghost_icon_btn(ui,icons::X,14.0,p).clicked() {
                            filter.clear();
                            ctx.memory_mut(|m| m.request_focus(search_id));
                        }
                    });
                    let (area,_) = ui.allocate_exact_size(vec2(width,list_height),Sense::hover());
                    let split = area.left()+left;
                    ui.painter().hline(area.x_range(),area.top(),Stroke::new(1.0,p.border));
                    ui.painter().vline(split,area.y_range(),Stroke::new(1.0,p.border));
                    let heading = area.top()+17.0;
                    let show_heading = list_height >= 184.0;
                    if show_heading {
                        ui.painter().text(pos2(area.left()+10.0,heading),Align2::LEFT_CENTER,t("Provider"),style::medium(12.0),p.text_muted);
                    }
                    let start = area.top()+if show_heading { 34.0 } else { 4.0 };
                    let h = (area.bottom()-start-4.0)/3.0;
                    for (i, provider) in providers.iter().enumerate() {
                        let kind = provider.agent;
                        let active = kind == agent;
                        let r = Rect::from_min_size(pos2(area.left(),start+i as f32*h),vec2(left-7.0,h-3.0));
                        let x = r.left()+if left >= 134.0 { 34.0 } else { 6.0 };
                        let account = provider.profile.as_deref().unwrap_or(t("Default"));
                        let name = provider_name(kind);
                        let top = Rect::from_min_max(r.min,pos2(r.right(),r.center().y));
                        let lower = Rect::from_min_max(top.left_bottom(),r.max);
                        let choose = ui.interact(top,Id::new(("chat-provider",pane,kind)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        let accounts = ui.interact(lower,Id::new(("chat-account",pane,kind)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        #[cfg(debug_assertions)]
                        {
                            crate::devtest::record(format!("chat-provider:{}",kind.slug()), top);
                            if i == providers.len()-1 { crate::devtest::record("chat-provider-bottom", r); }
                            if active { crate::devtest::record("chat-account",lower); }
                        }
                        if active || choose.hovered() || accounts.hovered() {
                            ui.painter().rect_filled(r,8,if active { p.subtle } else { p.hover });
                        }
                        let fg = if active { p.text } else { p.text_muted };
                        if left >= 134.0 {
                            agent_logo::paint(ui.painter(),Rect::from_center_size(r.left_center()+vec2(17.0,0.0),vec2(18.0,18.0)),kind,fg,false);
                        }
                        let label_w = r.right()-x-6.0;
                        let offset = (h*0.2).min(10.0);
                        truncated_label(ui.painter(),pos2(x,r.center().y-offset),label_w,name,style::medium(13.0),fg);
                        let color = if accounts.hovered() || account_view == Some(kind) { p.accent_text } else { p.text_muted };
                        truncated_label(ui.painter(),pos2(x,r.center().y+offset),label_w-13.0,account,FontId::proportional(11.0),color);
                        ui.painter().text(pos2(r.right()-10.0,r.center().y+offset),Align2::CENTER_CENTER,icons::CARET_DOWN,style::icon_font(10.0),color);
                        if choose.on_hover_text(name).clicked() {
                            if active { filter.clear(); switch_view = Some(ChatPopover::AgentModel); }
                            else { action = Some(Action::ChatProvider(pane,kind,None)); }
                        }
                        if accounts.on_hover_text(crate::i18n::tf("Choose account · {}", &[account])).clicked() {
                            switch_view = Some(if account_view == Some(kind) { ChatPopover::AgentModel } else { ChatPopover::Account(kind) });
                        }
                    }
                    let right = Rect::from_min_max(pos2(split+7.0,area.top()+3.0),area.max-vec2(0.0,5.0));
                    let list = Rect::from_min_max(pos2(right.left(),start),right.max);
                    // The two columns share a fixed allocation. A short account list
                    // must not pull the effort controls up into the provider buttons.
                    let mut column = ui.new_child(UiBuilder::new().max_rect(list));
                    if let Some(provider) = providers.iter().find(|pr| Some(pr.agent) == account_view) {
                        if show_heading {
                            ui.painter().text(pos2(right.left()+8.0,heading),Align2::LEFT_CENTER,t("Account"),style::medium(12.0),p.text_muted);
                            if right.width() > 195.0 {
                                ui.painter().text(pos2(right.right()-10.0,heading),Align2::RIGHT_CENTER,t("Used"),FontId::proportional(11.0),p.text_muted);
                            }
                        }
                        ScrollArea::vertical().id_salt(("chat-accounts",pane,provider.agent)).auto_shrink([false,true]).show(&mut column, |ui| {
                            if provider.accounts.is_empty() { ui.label(t("No enabled accounts")); }
                            for account in &provider.accounts {
                                let selected = agent == provider.agent && provider.profile.as_ref() == Some(&account.id);
                                let (r,response) = ui.allocate_exact_size(vec2(ui.available_width(),39.0),Sense::click());
                                if !ui.is_rect_visible(r) { continue; }
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("chat-option-{}",account.id),r.intersect(ui.clip_rect()));
                                let painter = ui.painter_at(r);
                                if selected || response.hovered() { painter.rect_filled(r,7,if selected { p.accent_tint } else { p.hover }); }
                                let fg = if selected { p.accent_text } else { p.text };
                                let meters = show_heading && right.width() > 195.0;
                                truncated_label(&painter,r.left_center()+vec2(9.0,0.0),r.width()-if meters { 147.0 } else { 34.0 },&account.id,style::medium(12.0),fg);
                                if selected { painter.text(r.right_center()-vec2(if meters { 126.0 } else { 12.0 },0.0),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(12.0),fg); }
                                if meters {
                                    let mut x = r.right() - 6.0;
                                    if account.meters.is_empty() {
                                        painter.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, "—", style::medium(11.0), p.text_muted);
                                    }
                                    for meter in account.meters.iter().rev() {
                                        let label = &meter.label;
                                        let value = meter.pct.map_or_else(|| "—".into(), |v| format!("{}%", crate::profiles::quota_percent(v)));
                                        let color = if meter.pct.is_some_and(|v| v >= 90.0) { p.rate_limited } else { p.text_muted };
                                        painter.text(pos2(x-27.0, r.center().y-3.0), Align2::CENTER_CENTER,
                                            format!("{label} {value}"), style::medium(11.0), color);
                                        if let Some(used) = meter.pct {
                                            let mut track = Rect::from_min_size(pos2(x-49.0, r.bottom()-8.0), vec2(44.0, 2.5));
                                            painter.rect_filled(track, 2, p.border);
                                            if used > 0.0 {
                                                track.set_width(44.0 * used / 100.0);
                                                painter.rect_filled(track, 2, meter_color(used, false, p));
                                            }
                                        }
                                        x -= 57.0;
                                    }
                                }
                                if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&account.id).clicked() {
                                    switch_view = Some(ChatPopover::AgentModel);
                                    if !selected { action = Some(Action::SetPaneProfile(pane,account.id.clone())); }
                                }
                            }
                        });
                    } else {
                        let query = filter.trim().to_lowercase();
                        let mut models: Vec<_> = c.models.iter().filter(|m| model_matches(agent,m,&query)).map(|m| (agent,m.clone())).collect();
                        if !query.is_empty() {
                            for provider in providers.iter().filter(|pr| pr.agent != agent) {
                                if let Some(id) = &provider.profile
                                    && let Some(catalog) = self.chat_catalog_for_profile(provider.agent,id)
                                {
                                    models.extend(catalog.models.into_iter().filter(|m| model_matches(provider.agent,m,&query)).map(|m| (provider.agent,m)));
                                }
                            }
                        }
                        if show_heading {
                            ui.painter().text(pos2(right.left()+9.0,heading), Align2::LEFT_CENTER,
                                crate::i18n::tf("Models · {}", &[&models.len().to_string()]),style::medium(12.0),p.text_muted);
                        }
                        let blocked = agent == AgentKind::Antigravity && self.agy_vault_busy;
                        column.add_enabled_ui(!blocked, |ui| {
                            ScrollArea::vertical().id_salt(("chat-models",pane,agent,&query)).auto_shrink([false,true]).show(ui, |ui| {
                                if models.is_empty() { ui.label(t("No matching models")); }
                                for (i,(kind,m)) in models.iter().enumerate() {
                                    let active = *kind == agent;
                                    let selected = active && c.model.as_ref() == Some(&m.id);
                                    let (r,resp) = ui.allocate_exact_size(vec2(ui.available_width(),35.0),Sense::click());
                                    if !ui.is_rect_visible(r) { continue; }
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("chat-model:{}",m.id),r.intersect(ui.clip_rect()));
                                    let painter = ui.painter_at(r);
                                    if selected || resp.hovered() { painter.rect_filled(r,7,if selected { p.accent_tint } else { p.hover }); }
                                    let fg = if selected { p.accent_text } else { p.text };
                                    let mut end = r.right()-10.0;
                                    if selected {
                                        painter.text(pos2(end-6.0,r.center().y),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(15.0),fg);
                                        end -= 22.0;
                                    } else if !active {
                                        agent_logo::paint(&painter,Rect::from_center_size(pos2(end-7.0,r.center().y),vec2(15.0,15.0)),*kind,p.text,false);
                                        end -= 21.0;
                                    }
                                    truncated_label(&painter,r.left_center()+vec2(10.0,0.0),end-r.left()-10.0,&m.label,style::medium(13.0),fg);
                                    let mut tip = format!("{} · {}",provider_name(*kind),m.id);
                                    if let Some(tag) = &m.tag { tip.push_str(&format!(" · {tag}")); }
                                    if !active { tip.push_str(t(" · Cached catalog")); }
                                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() || (enter && i == 0 && !blocked) {
                                        action = Some(if active { Action::ChatSelectModel { pane, model: m.id.clone() } }
                                            else { Action::ChatProvider(pane,*kind,Some(m.id.clone())) });
                                    }
                                }
                            });
                        });
                    }
                    ui.separator();
                    let (label,_) = ui.allocate_exact_size(vec2(width,29.0),Sense::hover());
                    ui.painter().text(label.left_center()+vec2(8.0,0.0),Align2::LEFT_CENTER,t("Reasoning effort"),style::medium(12.0),p.text_muted);
                    if width >= 320.0 {
                        let model = c.current_model_label();
                        let w = ui.painter().layout_no_wrap(model.clone(),FontId::proportional(11.0),p.text_faint).size().x.min(width-146.0);
                        truncated_label(ui.painter(),label.right_center()-vec2(w+8.0,0.0),w,&model,FontId::proportional(11.0),p.text_faint);
                    }
                    if c.efforts.is_empty() || !c.capabilities.supports_effort {
                        ui.label(RichText::new(t("Automatic for this model")).size(12.0).color(p.text_faint));
                    } else {
                        let (strip,_) = ui.allocate_exact_size(vec2(width,47.0),Sense::hover());
                        #[cfg(debug_assertions)]
                        crate::devtest::record("chat-effort-strip", strip);
                        ui.painter().rect_filled(strip,10,p.subtle);
                        let weights: Vec<_> = c.efforts.iter().map(|s| ui.painter().layout_no_wrap(effort_short_label(s).into(),style::medium(12.0),p.text).size().x+24.0).collect();
                        let sum: f32 = weights.iter().sum();
                        let mut x = strip.left();
                        for (i,effort) in c.efforts.iter().enumerate() {
                            let w = width*weights[i]/sum;
                            let r = Rect::from_min_size(pos2(x,strip.top()),vec2(w,strip.height())).shrink(1.5);
                            x += w;
                            let selected = c.effort.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(effort));
                            let resp = ui.interact(r,Id::new(("chat-effort",pane,i)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                            #[cfg(debug_assertions)]
                            crate::devtest::record(format!("chat-effort-{effort}"),r);
                            if selected || resp.hovered() { ui.painter().rect_filled(r,8,if selected {p.accent_tint} else {p.hover}); }
                            let fg = if selected { p.accent_text } else { p.text_muted };
                            let bars = if c.efforts.len() >= 5 { 5 } else { 4 };
                            paint_effort_bars(ui.painter(),pos2(r.center().x-8.0,r.center().y-2.0),effort_meter_level(&c.efforts,effort),bars,vec2(2.0,1.5),fg,p.border_strong);
                            let name = effort_short_label(effort);
                            let size = (12.0*(w-7.0)/(weights[i]-24.0).max(1.0)).clamp(10.0,12.0);
                            ui.painter_at(r).text(r.center()+vec2(0.0,10.0),Align2::CENTER_CENTER,name,style::medium(size),fg);
                            if resp.on_hover_text(t(effort_description(effort))).clicked() {
                                action = Some(Action::ChatSelectEffort { pane, effort: effort.clone() });
                            }
                        }
                    }
                });
            });
        #[cfg(debug_assertions)]
        crate::devtest::record("chat-pop-model",popup.response.rect);
        if let Some(c) = self.chats.get_mut(&pane) {
            c.model_filter = filter;
            if let Some(view) = switch_view { c.active_popover = view; }
            if account_view.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE,Key::Escape)) {
                c.active_popover = ChatPopover::AgentModel;
            }
        }
        if let Some(action) = action {
            if busy && matches!(action, Action::SetPaneProfile(..) | Action::ChatProvider(..)) {
                self.toast(t("Stop or wait for the current turn before switching accounts").into());
            } else {
                self.actions.push(action);
                close = true;
            }
        }
        close || clicked_outside(ctx,popup.response.rect,anchor)
    }
}
