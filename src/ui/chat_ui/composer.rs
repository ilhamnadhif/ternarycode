//! Geometry shared by the feed reservation, multiline input, toolbar and dictation.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Dock {
    top: f32,
    gap: f32,
    bottom: f32,
    pub footer: f32,
    pub margin: f32,
}

impl Dock {
    const BAR_HEIGHT: f32 = 34.0;
    const INSET: f32 = 16.0;

    pub fn text_width(self, width: f32) -> f32 { (width - 2.0 * Self::INSET).max(1.0) }

    pub fn new(width: f32, height: f32) -> Self {
        if height < 260.0 {
            Self { top: 5.0, gap: 3.0, bottom: 2.0, footer: 33.0, margin: 2.0 }
        } else {
            Self { top: 14.0, gap: if width <= 570.0 { 9.0 } else { 11.0 },
                bottom: 10.0, footer: 35.0, margin: 8.0 }
        }
    }

    pub fn fixed_height(self) -> f32 { self.top + self.gap + Self::BAR_HEIGHT + self.bottom }
    pub fn line_height(self, size: f32) -> f32 { (size * 1.5).round() }

    pub fn text(self, ui: &Ui, text: String, size: f32, width: f32) -> std::sync::Arc<egui::Galley> {
        let mut job = egui::text::LayoutJob::simple(text, FontId::proportional(size), style::pal(ui).text, width);
        for section in &mut job.sections { section.format.line_height = Some(self.line_height(size)); }
        ui.painter().layout_job(job)
    }

    pub fn zones(self, r: Rect, chips: f32) -> (Rect, Rect, Rect) {
        let bar = Rect::from_min_max(r.left_bottom()+vec2(10.0,-self.bottom-Self::BAR_HEIGHT),r.max-vec2(10.0,self.bottom));
        let input = Rect::from_min_max(r.min+vec2(Self::INSET,self.top+chips),pos2(r.right()-Self::INSET,bar.top()-self.gap));
        let side = if r.width() <= 570.0 { 0.0 } else { 3.0 };
        let footer = Rect::from_min_max(r.left_bottom()+vec2(side,self.footer-32.0),r.max+vec2(-side,self.footer));
        (input,bar,footer)
    }

    pub fn paint(self, ui: &Ui, r: Rect, p: &style::Palette, focus: bool, drag: bool) {
        let painter = ui.painter();
        let edge = if drag { p.accent } else if focus { Color32::from_rgb(88,132,201) }
            else if p.is_dark() { Color32::from_rgb(57,58,65) } else { p.border_strong };
        let shadow = egui::Shadow { offset: [0,4], blur: 9, spread: 0, color: Color32::from_black_alpha(30) };
        painter.add(shadow.as_shape(r, CornerRadius::same(16)));
        if focus { painter.rect_stroke(r,16,Stroke::new(2.0,style::soft(p.accent,0.09)),StrokeKind::Outside); }
        let fill = if p.is_dark() && !style::is_translucent() { Color32::from_rgb(29,30,34) } else { dock_surface_fill(p) };
        painter.rect_filled(r,16,fill);
        painter.rect_stroke(r,16,Stroke::new(if drag { 1.5 } else { 1.0 },edge),StrokeKind::Inside);
    }
}

pub(super) fn meter(pt: &egui::Painter, center: egui::Pos2, ratio: f32, fg: Color32, track: Color32) {
    pt.circle_stroke(center,6.0,Stroke::new(2.0,track));
    let sweep = ratio.clamp(0.0,1.0);
    if sweep > 0.0 {
        let n = (sweep * 48.0).ceil() as usize;
        let arc = (0..=n).map(|i| {
            let a = sweep * std::f32::consts::TAU * (i as f32 / n as f32);
            center + vec2(a.sin(),-a.cos()) * 6.0
        }).collect();
        pt.add(egui::Shape::line(arc,Stroke::new(2.0,fg)));
    }
}

pub(super) fn chevron(pt: &egui::Painter, at: egui::Pos2, fg: Color32) {
    pt.add(egui::Shape::line(vec![at+vec2(-3.5,-1.75), at+vec2(0.0,1.75), at+vec2(3.5,-1.75)],Stroke::new(1.35,fg)));
}

pub(super) fn button(ui: &Ui, pane: PaneId, tag: &str, r: Rect, active: bool) -> egui::Response {
    let resp = ui.interact(r,Id::new((tag,pane)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() || active { ui.painter().rect_filled(r,8,style::pal(ui).hover); }
    #[cfg(debug_assertions)]
    crate::devtest::record(tag,r);
    resp
}

fn centered(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_center_size(pos2(x+w/2.0,y),vec2(w,h))
}

#[derive(Default)]
pub(super) struct Buttons {
    pub add: bool,
    pub model: bool,
    pub effort: bool,
    pub mic: bool,
    pub send: bool,
    pub queue: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn toolbar(ui: &Ui, pane: PaneId, c: &ChatSession, bar: Rect, tr: &mut ComposerTriggerRects,
    tip: &str, running: bool, can_send: bool, steer: bool) -> Buttons {
    let mut clicked = Buttons::default();
    let p = style::pal(ui);
    let pt = ui.painter_at(bar);
    let y = bar.center().y;
    let narrow = bar.width() <= 544.0;
    let gap = if narrow { 2.0 } else { 4.0 };
    let size = 12.0;
    let fg = p.text_muted;
    let compact = bar.width() < 230.0;
    let side = if compact { 28.0 } else { 32.0 };
    let send = centered(bar.right()-side,y,side,side);
    let resp = button(ui,pane,"chat-send",send,false);
    let fill = if running || !can_send { p.subtle } else if resp.hovered() { p.accent }
        else if p.is_dark() { Color32::from_rgb(40,117,239) } else { Color32::from_rgb(23,102,233) };
    pt.rect_filled(send,10,fill);
    if running {
        pt.rect_filled(Rect::from_center_size(send.center(),vec2(10.0,10.0)),2,if resp.hovered(){p.err}else{p.text});
    } else {
        let color = if can_send { Color32::WHITE } else { p.text_faint };
        let mid = send.center();
        let stroke = Stroke::new(2.0,color);
        pt.line_segment([mid-vec2(0.0,6.6),mid+vec2(0.0,6.6)],stroke);
        let head = [mid-vec2(5.8,0.8),mid-vec2(0.0,6.6),mid+vec2(5.8,-0.8)];
        pt.add(egui::Shape::line(head.to_vec(),stroke));
        for end in head.into_iter().chain([mid+vec2(0.0,6.6)]) { pt.circle_filled(end,0.95,color); }
    }
    clicked.send = resp.on_hover_text(if running { t("Stop turn") } else { t("Send (Enter)") }).clicked();
    let mut end = send.left()-gap-2.0;
    if crate::dictation::AVAILABLE && bar.width() >= 136.0 {
        let mic = centered(end-side,y,side,side);
        clicked.mic = button(ui,pane,"chat-mic",mic,false).on_hover_text(t("Start dictation")).clicked();
        let m = mic.center();
        let stroke = Stroke::new(1.5,fg);
        pt.rect_stroke(Rect::from_center_size(m-vec2(0.0,3.0),vec2(6.0,11.0)),3,stroke,StrokeKind::Middle);
        let arc = (0..=18).map(|i|{
            let a = std::f32::consts::PI*i as f32/18.0;
            m+vec2(5.9*a.cos(),5.9*a.sin()-0.5)
        }).collect();
        pt.add(egui::Shape::line(arc,stroke));
        pt.line_segment([m+vec2(0.0,5.0),m+vec2(0.0,8.5)],stroke);
        end = mic.left()-gap;
    }
    if running && can_send && bar.width() >= 207.0 {
        let label = if steer { t("Steer") } else { t("Queue") };
        let w = (pt.layout_no_wrap(label.into(),style::medium(12.0),p.text).size().x+16.0).min(76.0);
        let r = centered(end-w,y,w,28.0);
        clicked.queue = button(ui,pane,"chat-btn-queue",r,false).on_hover_text(label).clicked();
        pt.rect_filled(r,8,p.accent_tint);
        truncated_label(&pt,r.left_center()+vec2(8.0,0.0),w-14.0,label,style::medium(12.0),p.accent_text);
        end = r.left()-gap;
    }
    tr.attach = centered(bar.left(),y,if compact { 27.0 } else { 30.0 },32.0);
    clicked.add = button(ui,pane,"chat-btn-plus",tr.attach,c.active_popover==ChatPopover::Attach)
        .on_hover_text(t("Add files or context")).clicked();
    for v in [vec2(6.5,0.0),vec2(0.0,6.5)] {
        pt.line_segment([tr.attach.center()-v,tr.attach.center()+v],Stroke::new(1.6,fg));
    }
    let mut x = tr.attach.right()+gap;
    if !narrow {
        pt.vline(x+2.5,y-8.0..=y+8.0,Stroke::new(1.0,p.border_strong));
        x += 9.0;
    }
    let available = end-x;
    let effort = c.effort.as_deref().or_else(|| c.efforts.first().map(String::as_str)).unwrap_or_default();
    let short = effort_short_label(effort);
    let label_w = pt.layout_no_wrap(short.into(),style::medium(size),fg).size().x;
    let effort_btn = c.capabilities.supports_effort && !c.efforts.is_empty() && available >= 61.0;
    let bars = if c.efforts.len() >= 5 { 5 } else { 4 };
    let bars_w = if bars==5 { 20.5 } else { 16.0 };
    let show_level = available >= label_w+85.0;
    let show_bars = bar.width() > 359.0 || !show_level;
    let ew = if effort_btn {
        (if show_bars { bars_w+6.0 } else { 0.0 }) + (if show_level { label_w } else { 0.0 })
            + (if narrow { 10.0 } else { 36.0 })
    } else { 0.0 };
    let room = (available-ew-gap).max(1.0);
    let logo = bar.width()>334.0 || room < 46.0;
    let pad = if narrow { 5.0 } else { 8.0 };
    let lead = if logo { if narrow { 26.0 } else { 30.0 } } else { pad };
    let tail = if room >= 75.0 { if narrow { 22.0 } else { 26.0 } } else { pad };
    let name = c.current_model_label();
    let name = name.strip_prefix("OpenCode/").unwrap_or(&name);
    let font = style::semibold(size);
    let text_w = pt.layout_no_wrap(name.to_owned(),font.clone(),p.text).size().x;
    let w = (lead+text_w+tail).min(room);
    let r = centered(x,y,w,34.0);
    tr.agent_model = r;
    let active = matches!(c.active_popover,ChatPopover::AgentModel | ChatPopover::Account(_));
    clicked.model = button(ui,pane,"chat-trigger-model",r,active).on_hover_text(tip).clicked();
    if logo {
        let a = r.left_center()+vec2((pad+8.0).min(w*0.5),0.0);
        agent_logo::paint(&pt.with_clip_rect(r),Rect::from_center_size(a,vec2(16.0,16.0)),c.agent,p.text,false);
    }
    if w-lead-tail > 12.0 { truncated_label(&pt,r.left_center()+vec2(lead,0.0),w-lead-tail+0.5,name,font,p.text); }
    if tail > pad { chevron(&pt,r.right_center()-vec2(pad+7.0,0.0),p.text_faint); }
    if effort_btn {
        let r = centered(r.right()+gap,y,ew,34.0);
        tr.effort = r;
        clicked.effort = button(ui,pane,"chat-trigger-effort",r,c.active_popover==ChatPopover::Effort)
            .on_hover_text(t("Reasoning effort")).clicked();
        let mut x = r.left()+pad;
        if show_bars {
            paint_effort_bars(&pt,pos2(x,y+7.0),effort_meter_level(&c.efforts,effort),bars,vec2(2.5,2.0),fg,p.border_strong);
            x += bars_w+6.0;
        }
        if show_level { pt.text(pos2(x,y),Align2::LEFT_CENTER,short,style::medium(size),fg); }
        if !narrow { chevron(&pt,r.right_center()-vec2(15.0,0.0),p.text_faint); }
    }
    clicked
}

pub(super) fn metadata(ui: &Ui, pane: PaneId, c: &ChatSession, r: Rect, tr: &mut ComposerTriggerRects,
    p: &style::Palette, enabled: bool) -> Option<ChatPopover> {
    let pt = ui.painter_at(r);
    let small = r.width() <= 570.0;
    let tiny = r.width() < 244.0;
    let mut action = None;
    let mut left = r.left();
    if c.capabilities.supports_modes && !c.modes.is_empty() {
        let plan = c.mode.as_deref() == Some("plan");
        let bypass = tc_chat::is_bypass_mode(c.agent,c.mode.as_deref());
        let permission = match c.mode.as_deref().or_else(|| c.modes.first().map(|m| m.id.as_str())) {
            Some("on-request" | "default") => t("Ask first").to_owned(),
            Some("plan") => t("Read only").to_owned(),
            _ => c.current_mode_label(),
        };
        for (tag, pop, text, icon, color) in [
            ("chat-work-mode", ChatPopover::WorkMode, if plan { t("Plan") } else { t("Agent") },
                if plan { icons::LIST } else { icons::CURSOR }, if plan { p.accent_text } else { p.text_muted }),
            ("chat-trigger-mode", ChatPopover::Mode, permission.as_str(),
                if plan { icons::LOCK_SIMPLE } else if bypass { icons::SHIELD_WARNING } else { icons::SHIELD_CHECK },
                if bypass && p.is_dark() { Color32::from_rgb(236,184,105) } else if bypass { p.warn } else { p.text_muted }),
        ] {
            let editable = enabled && !(pop == ChatPopover::Mode && plan);
            let caret = !tiny && editable && r.width()>360.0;
            let font = style::medium(12.0);
            let width = pt.layout_no_wrap(text.to_owned(),font.clone(),color).size().x;
            let trailing = if caret { 27.0 } else { 7.0 };
            let w = if tiny { 32.0 } else { (29.0+width+trailing).min((r.right()-left-38.0).max(32.0)) };
            let b = centered(left,r.center().y,w,32.0);
            if pop == ChatPopover::Mode { tr.mode = b; } else { tr.work_mode = b; }
            if editable && button(ui,pane,tag,b,c.active_popover==pop).on_hover_text(text).clicked() { action = Some(pop); }
            let center = b.left_center()+vec2(15.0,0.0);
            if icon == icons::CURSOR {
                let path = [(-5.6,-5.6),(5.6,-1.3),(0.4,0.4),(-1.3,5.6)];
                pt.add(egui::Shape::closed_line(path.map(|(x,y)|center+vec2(x,y)).to_vec(),Stroke::new(1.3,color)));
            } else {
                pt.text(center,Align2::CENTER_CENTER,icon,style::icon_font(16.0),color);
            }
            if w > 32.0 {
                truncated_label(&pt,b.left_center()+vec2(29.0,0.0),w-29.0-trailing+0.5,text,font,color);
                if caret { chevron(&pt,b.right_center()-vec2(14.0,0.0),color); }
            }
            left = b.right()+if small { 3.0 } else { 6.0 };
        }
    }
    let usage = &c.context_usage;
    let ratio = usage.fill_ratio();
    let value = match ratio {
        Some(v) => format!("{:.0}%",v*100.0),
        None if usage.has_data() => format_tokens(usage.used_tokens.max(usage.session_total_tokens)),
        None => String::new(),
    };
    let fg = match ratio {
        Some(v) if v>=0.9 => p.err,
        Some(v) if v>=0.72 => p.warn,
        _ => p.accent_text,
    };
    let label = if !small && !value.is_empty() { crate::i18n::tf("{} context",&[&value]) } else { value };
    let g = pt.layout_no_wrap(label,FontId::proportional(12.0),p.text_faint);
    let space = r.right()-left;
    let show = !g.text().is_empty() && g.size().x+37.0 <= space;
    let w = if show { g.size().x+37.0 } else { 30.0 };
    let b = centered(r.right()-w,r.center().y,w,32.0);
    tr.context = b;
    if enabled && button(ui,pane,"chat-context-ring",b,c.active_popover==ChatPopover::Context)
        .on_hover_text(context_tooltip(usage,c.agent,c.capabilities.protocol_label)).clicked() {
        action = Some(ChatPopover::Context);
    }
    meter(&pt,b.left_center()+vec2(15.0,0.0),ratio.unwrap_or_default(),fg,p.border_strong);
    if show { pt.galley(b.left_center()+vec2(30.0,-g.size().y/2.0),g,p.text_faint); }
    action
}

fn add_icon(pt: &egui::Painter, mid: egui::Pos2, token: &str, fg: Color32) {
    let stroke = Stroke::new(1.4,fg);
    let at = |x: f32,y: f32| mid+vec2(x,y);
    match token {
        "" => {
            let mut points = vec![at(-3.5,1.2)];
            for (x,r,side) in [(3.5_f32,1.2_f32,1.0_f32),(-3.5,2.6,-1.0),(3.5,4.0,1.0)] {
                for i in 0..=14 {
                    let a = i as f32 * std::f32::consts::PI/14.0;
                    points.push(at(x+side*r*a.sin(),side*r*a.cos()+if side<0.0 {1.4} else {0.0}));
                }
            }
            points.push(at(-3.0,-4.0));
            let rot = egui::emath::Rot2::from_angle(-std::f32::consts::FRAC_PI_4);
            for point in &mut points { *point = mid+rot*(*point-mid); }
            pt.add(egui::Shape::line(points,stroke));
        }
        "$" => {
            let mut points = Vec::new();
            for side in 0..4 {
                let rot = egui::emath::Rot2::from_angle(side as f32*std::f32::consts::FRAC_PI_2);
                points.push(mid+rot*vec2(-5.0,-5.0));
                for i in 0..=12 {
                    let a = i as f32*std::f32::consts::PI/12.0;
                    points.push(mid+rot*vec2(-2.0*a.cos(),-5.0+if side<2 {-2.0} else {2.0}*a.sin()));
                }
            }
            pt.add(egui::Shape::closed_line(points,stroke));
        }
        _ => { pt.text(mid,Align2::CENTER_CENTER,if token=="@" {icons::FOLDER} else {icons::TERMINAL_WINDOW},style::icon_font(17.0),fg); }
    }
}

impl App {
    pub(super) fn composer_menu(&mut self, ctx: &egui::Context, pane: PaneId, panel: Rect, edit: Id,
        tr: &ComposerTriggerRects, active: ChatPopover) -> bool {
        let Some(c) = self.chats.get_mut(&pane) else { return true };
        let (anchor,width): (Rect,f32) = match active {
            ChatPopover::Effort => (tr.effort, 248.0),
            ChatPopover::Context => (tr.context, 242.0),
            _ => (tr.attach,232.0),
        };
        let anchor = if active==ChatPopover::Effort && !anchor.is_positive() { tr.agent_model } else { anchor };
        if !anchor.is_positive() { return true; }
        let mut close = false;
        let x = if active==ChatPopover::Attach {panel.left()} else if active==ChatPopover::Context {panel.right()-width} else {anchor.left()};
        let menu = egui::Area::new(Id::new(("composer-menu",pane,std::mem::discriminant(&active))))
            .order(Order::Foreground).movable(false).pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(x,panel.top()-7.0)).show(ctx,|ui| {
            let p = style::pal(ui);
            popover_frame(&p).corner_radius(14).inner_margin(5).show(ui,|ui| {
                let w = width-12.0;
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = 0.0;
                if active == ChatPopover::Attach {
                    for (key,title,tag) in [
                        ("",t("File or image"),"chat-attach-file"),("@",t("Project file"),"chat-attach-mention"),
                        ("/",t("Command"),"chat-attach-slash"),("$",t("Skill"),"chat-attach-skill"),
                    ] {
                        if key == "@" {
                            let (line,_) = ui.allocate_exact_size(vec2(w,9.0),Sense::hover());
                            ui.painter().hline(line.shrink(8.0).x_range(),line.center().y,Stroke::new(1.0,p.border));
                        }
                        let (r,_) = ui.allocate_exact_size(vec2(w,36.0),Sense::hover());
                        let enabled = key != "$" || c.commands.iter().any(|cmd|cmd.trigger_prefix=='$' || cmd.is_skill);
                        let resp = if enabled { button(ui,pane,tag,r,false) } else {
                            ui.interact(r,Id::new((tag,pane)),Sense::hover()).on_hover_text(t("No skills available for this provider"))
                        };
                        let pt = ui.painter_at(r);
                        let fg = if enabled { p.text } else { p.text_faint };
                        add_icon(&pt,r.left_center()+vec2(20.0,0.0),key,if resp.hovered(){fg}else{p.text_muted});
                        truncated_label(&pt,r.left_center()+vec2(40.0,0.0),w-78.0,title,style::medium(13.0),fg);
                        if !key.is_empty() {
                            let cap = Rect::from_center_size(r.right_center()-vec2(21.0,0.0),vec2(22.0,20.0));
                            pt.rect_filled(cap,5,p.hover);
                            pt.rect_stroke(cap,5,Stroke::new(1.0,p.border_strong),StrokeKind::Inside);
                            pt.text(cap.center(),Align2::CENTER_CENTER,key,style::mono(12.0),p.text_muted);
                        }
                        if resp.clicked() && enabled {
                            close = true;
                            if key.is_empty() { self.actions.push(Action::ChatPickAttachment(pane)); }
                            else {
                                if !c.composer_text.is_empty() && !c.composer_text.ends_with(char::is_whitespace) {
                                    c.composer_text.push(' ');
                                }
                                c.composer_text.push_str(key);
                                c.ac_dismissed_token = None;
                                c.cursor_to_end = true;
                                c.focus_composer = true;
                                set_composer_cursor_end(ctx,edit,c.composer_text.chars().count());
                            }
                        }
                    }
                } else if active==ChatPopover::Effort {
                    let (title,_) = ui.allocate_exact_size(vec2(w,30.0),Sense::hover());
                    ui.painter().text(title.left_center()+vec2(10.0,0.0),Align2::LEFT_CENTER,t("Reasoning effort"),style::medium(12.0),p.text_faint);
                    ScrollArea::vertical().max_height((panel.top()-52.0).max(60.0)).show(ui,|ui| {
                        for effort in &c.efforts {
                            let selected = c.effort.as_ref()==Some(effort);
                            let (r,_) = ui.allocate_exact_size(vec2(ui.available_width(),37.0),Sense::hover());
                            let resp = button(ui,pane,&format!("chat-effort-{effort}"),r,selected);
                            paint_effort_bars(ui.painter(),r.left_center()+vec2(10.0,7.0),effort_meter_level(&c.efforts,effort),
                                if c.efforts.len()>=5 {5} else {4},vec2(3.0,2.0),p.text_muted,p.border_strong);
                            ui.painter().text(r.left_center()+vec2(44.0,0.0),Align2::LEFT_CENTER,effort_full_label(effort),style::medium(13.0),p.text);
                            if selected { ui.painter().text(r.right_center()-vec2(17.0,0.0),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(16.0),p.accent_text); }
                            if resp.on_hover_text(t(effort_description(effort))).clicked() {
                                self.actions.push(Action::ChatSelectEffort {pane,effort:effort.clone()});
                                close = true;
                            }
                        }
                    });
                } else {
                    ui.add_space(5.0);
                    ui.label(RichText::new(context_tooltip(&c.context_usage,c.agent,c.capabilities.protocol_label)).size(12.0).color(p.text_muted));
                    ui.separator();
                    if ui.add_enabled(!c.turn_state.is_busy(),egui::Button::new(t("Compact context")).min_size(vec2(w,32.0))).clicked() {
                        self.actions.push(Action::ChatCompact(pane));
                        close = true;
                    }
                }
            });
        });
        #[cfg(debug_assertions)]
        if active == ChatPopover::Attach { crate::devtest::record("chat-pop-attach",menu.response.rect); }
        close || clicked_outside(ctx,menu.response.rect,anchor)
    }
}

impl App {
    pub(super) fn dictation_ui(&mut self, ui: &Ui, pane: PaneId, input: Rect, bar: Rect, font_size: f32) {
        let Some(c) = self.chats.get_mut(&pane) else { return };
        let Some(d) = c.dictation.as_mut() else { return };
        d.visible = true;
        let error = d.poll().err();
        if error.is_some() { d.suspend(); }
        let p = style::pal(ui);
        let draft = d.text(&c.composer_text);
        let empty = draft == c.composer_text;
        let paused = d.paused();
        let (text,ink) = if draft.is_empty() {
            (if d.pending { t("Starting dictation…") } else if paused { t("Paused") } else { t("Listening…") },p.text_faint)
        } else { (draft.as_str(),p.text) };
        let g = ui.painter().layout(text.to_owned(),FontId::proportional(font_size),ink,input.width());
        let pos = input.min-vec2(0.0,(g.size().y-input.height()).max(0.0));
        ui.painter_at(input).galley(pos,g,ink);
        let pt = ui.painter_at(bar);
        let y = bar.center().y;
        let small = bar.width() < 240.0;
        let side = (bar.width()/3.0-4.0).clamp(20.0,32.0);
        let mut x = bar.right()-side;
        let accept = centered(x,y,side,side);
        x -= side+if small {2.0} else {8.0};
        let pause = centered(x,y,side,side);
        x -= side+4.0;
        let cancel = centered(x,y,side,side);
        let click_cancel = button(ui,pane,"chat-dictation-cancel",cancel,false).on_hover_text(t("Cancel dictation")).clicked()
            || ui.input_mut(|i|i.consume_key(egui::Modifiers::NONE,Key::Escape));
        let toggle = button(ui,pane,"chat-dictation-pause",pause,false)
            .on_hover_text(if paused { t("Resume dictation") } else { t("Pause dictation") }).clicked();
        let done = button(ui,pane,"chat-dictation-accept",accept,false).on_hover_text(t("Insert into draft")).clicked();
        pt.text(cancel.center(),Align2::CENTER_CENTER,icons::X,style::icon_font(19.0),p.text_muted);
        pt.circle_filled(pause.center(),side/2.0,p.subtle);
        if paused {
            pt.text(pause.center(),Align2::CENTER_CENTER,icons::PLAY,style::icon_font(18.0),p.text);
        } else {
            for dx in [-3.3,3.3] {
                pt.rect_filled(Rect::from_center_size(pause.center()+vec2(dx,0.0),vec2(3.0,13.0)),2,p.text);
            }
        }
        pt.rect_filled(accept,10,if empty {p.subtle} else {p.accent});
        pt.text(accept.center(),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(20.0),if empty {p.text_faint} else {Color32::WHITE});
        if x-bar.left() >= 65.0 {
            let dot = bar.left_center()+vec2(11.0,0.0);
            let color = if paused || d.pending {p.text_faint} else {Color32::from_rgb(255,103,109)};
            pt.circle_filled(dot,8.0,style::soft(color,0.1));
            pt.circle_filled(dot,4.0,color);
            let secs = d.seconds();
            pt.text(dot+vec2(13.0,0.0),Align2::LEFT_CENTER,format!("{:02}:{:02}",secs/60,secs%60),style::mono(12.0),p.text);
            let n = (((x-bar.left()-90.0)/4.0) as usize).min(d.samples.len());
            let step = (x-bar.left()-90.0)/n.max(1) as f32;
            for (i,value) in d.samples[d.samples.len()-n..].iter().enumerate() {
                let center = pos2(bar.left()+82.0+i as f32*step,y);
                pt.rect_filled(Rect::from_center_size(center,vec2(2.5,2.0+value*26.0)),2,if paused {p.text_faint} else {p.accent_text});
            }
        }
        if click_cancel || (empty && error.is_some()) || (done && !empty) {
            c.dictation = None;
            c.focus_composer = true;
            if done && !empty && !click_cancel {
                c.composer_text = draft;
                c.cursor_to_end = true;
                c.history_cursor = None;
                self.mark_dirty();
            }
        } else if toggle && !d.pending {
            if paused { d.resume(); } else { d.suspend(); }
        } else if !paused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(42));
        }
        if let Some(message) = error { self.toast_err(message.to_owned()); }
    }
}
