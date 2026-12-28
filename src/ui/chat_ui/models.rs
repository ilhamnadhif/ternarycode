use super::*;
use crate::ui::profiles_ui::{Meter, profile_meters};
use tc_chat::ModelOption;

const PROVIDERS: [AgentKind; 5] = [
    AgentKind::Codex, AgentKind::Claude, AgentKind::Antigravity, AgentKind::OpenCode, AgentKind::Copilot,
];

fn provider_name(agent: AgentKind) -> &'static str {
    if agent == AgentKind::Antigravity { "Antigravity" } else { agent.label() }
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
    pub(super) fn chat_model_popup(&mut self, ctx: &egui::Context, pane: PaneId, anchor: Rect, panel: Rect, p: &style::Palette) -> bool {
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
                self.chat_provider_profile(pane, kind).map(|pr| pr.id)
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
        let narrow = panel.width() < 500.0;
        let width = panel.width().clamp(300.0,534.0).min(screen.width()-16.0)-2.0;
        let left = (width*0.36).round();
        let x = (if narrow { panel.left() } else { anchor.left()-8.0 })
            .clamp(screen.left()+7.0,screen.right()-width-7.0);
        let height = (panel.top()-screen.top()-20.0).max(288.0)
            .min(if narrow { 389.0 } else { 377.0 }).min(screen.height()-16.0);
        let y = (panel.top()-9.0).max(screen.top()+height+6.0);
        let list_height = height-49.0;
        let short = height<310.0;
        let mut action = None;
        let mut switch_view = None;
        let mut close = false;
        let mut filter = c.model_filter.clone();
        let popup = egui::Area::new(Id::new(("chat-pop-model", pane)))
            .order(Order::Foreground).movable(false).pivot(Align2::LEFT_BOTTOM).fixed_pos(pos2(x,y))
            .show(ctx, |ui| {
                let bg = if p.is_dark() { Color32::from_rgb(33,34,39) } else { p.surface };
                popover_frame(p).fill(bg).inner_margin(0).corner_radius(17).show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let search_id = Id::new(("chat-model-filter", pane));
                    let enter = ctx.memory(|m| m.has_focus(search_id))
                        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                    let (search,_) = ui.allocate_exact_size(vec2(width,47.0),Sense::hover());
                    ui.painter().text(search.left_center()+vec2(25.0,0.0),Align2::CENTER_CENTER,icons::MAGNIFYING_GLASS,style::icon_font(18.0),p.text_muted);
                    let input = search.shrink2(vec2(44.0,10.0));
                    let response = ui.place(input,TextEdit::singleline(&mut filter).id(search_id).frame(egui::Frame::NONE)
                        .font(FontId::proportional(13.5)).desired_width(input.width())
                        .vertical_align(Align::Center).hint_text(if account_view.is_some() {t("Search to return to models")} else {t("Search model or provider")}));
                    if response.changed() { switch_view = Some(ChatPopover::AgentModel); }
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-model-filter",response.rect);
                    let close_rect = Rect::from_center_size(search.right_center()-vec2(27.0,0.0),vec2(32.0,28.0));
                    let dismiss = ui.interact(close_rect,search_id.with("close"),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    if narrow || !filter.is_empty() {
                        ui.painter().text(close_rect.center(),Align2::CENTER_CENTER,icons::X,style::icon_font(16.0),p.text_muted);
                    } else {
                        ui.painter().rect_stroke(close_rect.shrink2(vec2(1.0,3.0)),5,Stroke::new(1.0,p.border_strong),StrokeKind::Inside);
                        ui.painter().text(close_rect.center(),Align2::CENTER_CENTER,t("Esc"),style::medium(11.0),p.text_muted);
                    }
                    if dismiss.clicked() {
                        if filter.is_empty() { close = true; }
                        else { filter.clear(); response.request_focus(); }
                    }
                    let (area,_) = ui.allocate_exact_size(vec2(width,list_height),Sense::hover());
                    let split = area.left()+left;
                    ui.painter().hline(area.x_range(),area.top(),Stroke::new(1.0,p.border));
                    ui.painter().vline(split,area.y_range(),Stroke::new(1.0,p.border));
                    let pad = if narrow {5.0} else {10.0};
                    let inset = if narrow {6.0} else {10.0};
                    let head_h = if short {25.0} else {39.0};
                    let row = Rect::from_min_size(pos2(area.left()+pad,area.bottom()-if short {39.0} else {47.0}),vec2(left-2.0*pad,34.0));
                    let account_top = row.top()-if short {25.0} else {34.0};
                    let h = ((account_top-area.top()-head_h-4.0)/providers.len() as f32-2.0).clamp(1.0,39.0);
                    let heading = area.top()+head_h/2.0;
                    let start = area.top()+head_h;
                    let rail_x = area.left()+pad;
                    let rail_w = left-2.0*pad;
                    let name_font = style::medium(if narrow {12.0} else {13.5});
                    let pt = &ui.painter().clone();
                    pt.rect_filled(Rect::from_min_max(area.min,pos2(split-1.0,area.bottom())),CornerRadius {sw:16,..Default::default()},Color32::from_black_alpha(9));
                    pt.text(pos2(rail_x+inset,heading),Align2::LEFT_CENTER,t("Provider"),style::medium(12.0),p.text_faint);
                    for (i,provider) in providers.iter().enumerate() {
                        let kind = provider.agent;
                        let active = kind == agent;
                        let r = Rect::from_min_size(pos2(rail_x,start+i as f32*(h+2.0)),vec2(rail_w,h));
                        let resp = ui.interact(r,Id::new(("chat-provider",pane,kind)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        #[cfg(debug_assertions)]
                        {
                            crate::devtest::record(format!("chat-provider:{}",kind.slug()),r);
                            if i+1==providers.len() { crate::devtest::record("chat-provider-bottom",r); }
                        }
                        if active || resp.hovered() { pt.rect_filled(r,9,if active {p.border_strong} else {p.hover}); }
                        let fg = if active || resp.hovered() {p.text} else {p.text_muted};
                        let logo = if narrow {15.0} else {19.0};
                        agent_logo::paint(pt,Rect::from_center_size(r.left_center()+vec2(inset+logo/2.0,0.0),vec2(logo,logo)),kind,p.text,false);
                        let label = provider_name(kind);
                        let lead = inset*2.0+logo;
                        truncated_label(pt,r.left_center()+vec2(lead,0.0),rail_w-lead-3.0,label,name_font.clone(),fg);
                        let tip = if !active {
                            crate::i18n::tf("Continue this chat with {}", &[label])
                        } else { label.to_string() };
                        if resp.on_hover_text(tip).clicked() {
                            filter.clear();
                            if active { switch_view = Some(ChatPopover::AgentModel); }
                            else { action = Some(Action::ChatProvider(pane,kind,None)); }
                        }
                    }
                    let provider = providers.iter().find(|pr| pr.agent==agent).unwrap_or(&providers[0]);
                    let account = provider.profile.as_deref().unwrap_or(t("Default"));
                    let managed = crate::profiles::supports_profile(agent);
                    pt.hline(rail_x+7.0..=split-pad-7.0,account_top,Stroke::new(1.0,p.border));
                    pt.text(pos2(rail_x+inset,(account_top+row.top())*0.5),Align2::LEFT_CENTER,t("Account"),style::medium(12.0),p.text_faint);
                    let resp = ui.interact(row,Id::new(("chat-account",pane)),if managed {Sense::click()} else {Sense::hover()});
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-account",row);
                    pt.rect_filled(row,9,p.hover);
                    pt.rect_stroke(row,9,Stroke::new(1.0,if resp.hovered() || account_view.is_some() { p.accent_text } else { p.border_strong }),StrokeKind::Inside);
                    if !narrow { pt.text(row.left_center()+vec2(18.0,0.0),Align2::CENTER_CENTER,icons::USER_CIRCLE,style::icon_font(16.0),p.text_muted); }
                    let lead = if narrow {7.0} else {33.0};
                    let account = if managed {account} else {t("CLI login")};
                    truncated_label(pt,row.left_center()+vec2(lead,0.0),rail_w-lead-24.0,account,name_font,p.text);
                    if managed { chevron(pt,row.right_center()-vec2(14.0,0.0),p.text_faint); }
                    if managed && resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tf("Choose account · {}", &[account])).clicked() {
                        filter.clear();
                        switch_view = Some(if account_view.is_some() {ChatPopover::AgentModel} else {ChatPopover::Account(agent)});
                    }
                    let side = if narrow {5.0} else {9.0};
                    let right = Rect::from_min_max(pos2(split+side,area.top()),area.max-vec2(side,8.0));
                    let list = Rect::from_min_max(pos2(right.left(),start),right.max);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("chat-model-list",list);
                    let mut column = ui.new_child(UiBuilder::new().max_rect(list));
                    column.set_clip_rect(list.intersect(ui.clip_rect()));
                    if account_view.is_some() {
                        let weekly = agent == AgentKind::Antigravity &&
                            provider.accounts.iter().all(|a| a.meters.iter().all(|m|m.label=="Wk" || m.label.ends_with('d')));
                        let stride = if narrow {57.0} else {69.0};
                        let pad = if narrow {8.0} else {12.0};
                        let name_width = right.width()-2.0*pad-if weekly {stride} else {stride*2.0};
                        let count = if weekly {1} else {2};
                        let column_x = |i: usize| right.right()-pad-i as f32*stride;
                        let left = right.left()+pad;
                        truncated_label(pt,pos2(left,heading),name_width,t("Switch account"),style::medium(12.0),p.text_faint);
                        for (i,label) in [t("Wk"),t("5h")].into_iter().take(count).enumerate() {
                            pt.text(pos2(column_x(i),heading),Align2::RIGHT_CENTER,label,style::medium(12.0),p.text_faint);
                        }
                        ScrollArea::vertical().id_salt(("chat-accounts",pane,agent)).auto_shrink([false,true]).show(&mut column, |ui| {
                            if provider.accounts.is_empty() { ui.label(t("No enabled accounts")); }
                            for account in &provider.accounts {
                                let selected = provider.profile.as_ref()==Some(&account.id);
                                let (r,response) = ui.allocate_exact_size(vec2(ui.available_width(),if narrow {41.0} else {36.0}),Sense::click());
                                if !ui.is_rect_visible(r) { continue; }
                                #[cfg(debug_assertions)]
                                crate::devtest::record(format!("chat-option-{}",account.id),r.intersect(ui.clip_rect()));
                                let painter = ui.painter_at(r);
                                if selected || response.hovered() { painter.rect_filled(r,8,if selected {p.accent_tint} else {p.hover}); }
                                let fg = if selected {p.accent_text} else {p.text};
                                let check = selected && !narrow;
                                let y = r.center().y;
                                truncated_label(&painter,pos2(left,y),name_width-if check {22.0} else {0.0},&account.id,style::medium(if narrow {12.0} else {13.0}),fg);
                                if check { painter.text(pos2(left+name_width-10.0,y),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(14.0),fg); }
                                for i in 0..count {
                                    let x = column_x(i);
                                    let used = account.meters.iter().find(|m| {
                                        let week = m.label=="Wk" || m.label=="Weekly" || m.label.ends_with('d');
                                        weekly || week==(i==0)
                                    }).and_then(|m|m.pct);
                                    let label = used.map_or_else(|| "—".into(), |v|format!("{}%",crate::profiles::quota_percent(v)));
                                    let ink = if selected { fg } else { p.text_muted };
                                    if let Some(value) = used {
                                        meter(&painter,pos2(x-44.0,y),value/100.0,p.accent_text,p.border_strong);
                                    }
                                    painter.text(pos2(x,y),Align2::RIGHT_CENTER,label,style::medium(12.0),ink);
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
                        let title = if query.is_empty() { t("Model") } else { t("Search results") };
                        let header = ui.painter().text(pos2(right.left()+10.0,heading),Align2::LEFT_CENTER,title,style::medium(12.0),p.text_muted);
                        ui.painter().text(header.right_center()+vec2(7.0,0.0),Align2::LEFT_CENTER,models.len().to_string(),style::mono(11.0),p.text_muted);
                        let blocked = agent == AgentKind::Antigravity && self.agy_vault_busy;
                        column.add_enabled_ui(!blocked, |ui| {
                            ScrollArea::vertical().id_salt(("chat-models",pane,agent,&query)).auto_shrink([false,true]).show(ui, |ui| {
                                if models.is_empty() {
                                    if c.turn_state == TurnState::Connecting || c.sdk_syncing {
                                        ui.horizontal(|ui| { ui.spinner(); ui.label(t("Loading models…")); });
                                    } else if let Some(error) = &c.last_error {
                                        ui.colored_label(p.err, error);
                                    } else {
                                        ui.label(t("No matching models"));
                                    }
                                }
                                for (i,(kind,m)) in models.iter().enumerate() {
                                    let active = *kind == agent;
                                    let selected = active && c.model.as_ref() == Some(&m.id);
                                    let (r,resp) = ui.allocate_exact_size(vec2(ui.available_width(),if narrow {41.0} else {34.0}),Sense::click());
                                    if !ui.is_rect_visible(r) && !(enter && i==0) { continue; }
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record(format!("chat-model:{}",m.id),r.intersect(ui.clip_rect()));
                                    let painter = ui.painter_at(r);
                                    if selected || resp.hovered() { painter.rect_filled(r,7,if selected { p.accent_tint } else { p.hover }); }
                                    let fg = if selected { p.accent_text } else { p.text };
                                    let mut end = r.right()-10.0;
                                    if selected {
                                        painter.text(pos2(end-6.0,r.center().y),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(15.0),fg);
                                        end -= 22.0;
                                    }
                                    let mut label_start = r.left()+10.0;
                                    if !query.is_empty() {
                                        agent_logo::paint(&painter,Rect::from_center_size(pos2(label_start+7.5,r.center().y),vec2(15.0,15.0)),*kind,p.text,false);
                                        label_start += 23.0;
                                        if !narrow && let Some(id) = providers.iter().find(|pr|pr.agent==*kind).and_then(|pr|pr.profile.as_deref()) {
                                            let w = (end-label_start-120.0).clamp(0.0,88.0);
                                            truncated_label(&painter,pos2(end-w,r.center().y),w,id,FontId::proportional(11.0),p.text_muted);
                                            end -= w+6.0;
                                        }
                                    }
                                    truncated_label(&painter,pos2(label_start,r.center().y),end-label_start,&m.label,FontId::proportional(if narrow {13.0} else {13.5}),fg);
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
