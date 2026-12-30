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
    pub steer: bool,
    pub stop: bool,
    pub cancel_edit: bool,
}

pub(super) fn toolbar(ui: &Ui, pane: PaneId, c: &ChatSession, bar: Rect, tr: &mut ComposerTriggerRects,
    tip: &str) -> Buttons {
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
    let running = c.turn_state.is_busy() && !c.can_reply_directly();
    let queue = c.should_queue() && !c.can_reply_directly();
    let can_send = !c.composer_text.trim().is_empty() || !c.attachments.is_empty();
    let show_steer = c.capabilities.supports_steer;
    let blocker = c.steer_prompt_blocker(&c.composer_text, &c.attachments);
    let blue = if p.is_dark() { Color32::from_rgb(46,115,237) } else { Color32::from_rgb(23,102,233) };
    let mut end = bar.right();
    if let Some((index, _)) = &c.queue_edit {
        // Keep save/cancel accessible even when the shelf is folded or pushed off screen.
        let wide = bar.width() >= 330.0;
        let save_w = if wide { 82.0 } else { side };
        let save = centered(end-save_w,y,save_w,side);
        let cancel = centered(save.left()-gap-side,y,side,side);
        let response = button(ui,pane,&format!("chat-queue-save-{index}"),save,false)
            .on_hover_text(t("Save queued message (Enter)"));
        clicked.send = can_send && response.clicked();
        pt.rect_filled(save,9,if can_send { blue } else { p.subtle });
        let ink = if can_send { Color32::WHITE } else { p.text_faint };
        pt.text(save.left_center()+vec2(side/2.0,0.0),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(16.0),ink);
        if wide { pt.text(save.left_center()+vec2(30.0,0.0),Align2::LEFT_CENTER,t("Save"),style::medium(12.0),ink); }
        let response = button(ui,pane,&format!("chat-queue-cancel-{index}"),cancel,false)
            .on_hover_text(t("Cancel editing (Esc)"));
        clicked.cancel_edit = response.clicked();
        pt.text(cancel.center(),Align2::CENTER_CENTER,icons::X,style::icon_font(16.0),if response.hovered() { p.text } else { fg });
        end = cancel.left()-gap;
        if running && end-bar.left() >= 105.0 {
            let stop = centered(end-side,y,side,side);
            let resp = button(ui,pane,"chat-stop",stop,false).on_hover_text(t("Stop turn and pause queue"));
            pt.rect_filled(Rect::from_center_size(stop.center(),vec2(11.0,11.0)),2,if resp.hovered(){p.err}else{fg});
            clicked.stop = resp.clicked();
            end = stop.left()-gap;
        }
    } else if running || !queue {
        let r = centered(end-side,y,side,side);
        let resp = button(ui,pane,if running { "chat-stop" } else { "chat-send" },r,false);
        pt.rect_filled(r,9,if running || !can_send { p.subtle } else { blue });
        if running {
            #[cfg(debug_assertions)]
            crate::devtest::record("chat-send",r);
            pt.rect_filled(Rect::from_center_size(r.center(),vec2(11.0,11.0)),2,if resp.hovered(){p.err}else{fg});
            clicked.stop = resp.on_hover_text(t("Stop turn and pause queue")).clicked();
        } else {
            let mid = r.center();
            let stroke = Stroke::new(2.0,if can_send { Color32::WHITE } else { p.text_faint });
            pt.line_segment([mid-vec2(0.0,6.6),mid+vec2(0.0,6.6)],stroke);
            pt.add(egui::Shape::line(vec![mid-vec2(5.8,0.8),mid-vec2(0.0,6.6),mid+vec2(5.8,-0.8)],stroke));
            clicked.send = resp.on_hover_text(t("Send (Enter)")).clicked() && can_send;
        }
        end = r.left()-gap-2.0;
    }
    if queue && c.queue_edit.is_none() {
        let keys = bar.width() >= 470.0;
        let mac = cfg!(target_os="macos");
        for secondary in [false, true] {
            if secondary && (!show_steer || bar.width() < 140.0) { break; }
            let (tag, label, tip) = if secondary {
                ("chat-btn-steer",t("Steer"),if mac { t("Guide this turn (Cmd+Enter)") } else { t("Guide this turn (Ctrl+Enter)") })
            } else {
                ("chat-btn-queue",t("Queue"),t("Add to the end of the queue (Enter)"))
            };
            let key_w = if !keys { 0.0 } else if !secondary { 21.0 } else if mac { 36.0 } else { 46.0 };
            let w = (pt.layout_no_wrap(label.into(),style::medium(size),p.text).size().x+20.0+key_w)
                .min((end-bar.left()-52.0).max(24.0));
            let r = centered(end-w,y,w,side);
            #[cfg(debug_assertions)]
            if secondary && c.steer_unavailable().is_none() {
                crate::devtest::record("chat-steer-ready", r);
            }
            let disabled = secondary && blocker.is_some();
            let resp = if secondary && let Some(reason) = blocker {
                #[cfg(debug_assertions)]
                crate::devtest::record("chat-steer-disabled", r);
                ui.interact(r,Id::new((tag,pane)),Sense::hover()).on_hover_text(reason)
            } else {
                button(ui,pane,tag,r,false).on_hover_text(tip)
            };
            if secondary {
                clicked.steer = resp.clicked() && !disabled;
            } else {
                clicked.send = resp.clicked() && can_send;
                pt.rect_filled(r,9,if can_send { blue } else { p.subtle });
            }
            let col = if disabled { p.text_muted } else if !can_send { p.text_faint } else if secondary { p.text } else { Color32::WHITE };
            if w < 48.0 {
                pt.text(r.center(),Align2::CENTER_CENTER,if secondary { icons::ARROW_ELBOW_LEFT_UP } else { icons::QUEUE },style::icon_font(16.0),col);
            } else {
                pt.text(r.left_center()+vec2(10.0,0.0),Align2::LEFT_CENTER,label,style::medium(size),col);
            }
            if keys {
                let hint = if secondary && can_send { fg } else { col };
                let at = r.right_center()-vec2(16.0,0.0);
                if secondary {
                    let (key,font) = if mac { (icons::COMMAND,style::icon_font(13.0)) } else { (t("Ctrl"),style::medium(10.0)) };
                    pt.text(at-vec2(9.0,0.0),Align2::RIGHT_CENTER,key,font,hint);
                }
                let k = Stroke::new(1.4,hint);
                pt.add(egui::Shape::line(vec![at+vec2(5.0,-4.5),at+vec2(5.0,1.5),at+vec2(-5.0,1.5)],k));
                pt.add(egui::Shape::line(vec![at+vec2(-2.0,-1.5),at+vec2(-5.0,1.5),at+vec2(-2.0,4.5)],k));
            }
            end = r.left()-gap;
        }
    }
    if crate::dictation::AVAILABLE && end-bar.left() >= (if queue { 215.0 } else { 98.0 }) {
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
    let effort_btn = c.capabilities.supports_effort && !c.efforts.is_empty() && available >= (if queue { 188.0 } else { 61.0 });
    let bars = tc_chat::effort_meter_size(&c.efforts);
    let bars_w = (4.5 * bars as f32).min(28.0) - 1.0;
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
                                tc_chat::effort_meter_size(&c.efforts),vec2(3.0,2.0),if selected { p.accent_text } else { p.text },p.border_strong);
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
    pub(super) fn dictation_ui(&mut self, ui: &Ui, pane: PaneId, input: Rect, bar: Rect, font_size: f32, shortcuts: bool) {
        let Some(c) = self.chats.get_mut(&pane) else { return };
        let Some(d) = c.dictation.as_mut() else { return };
        d.visible = true;
        d.poll();
        let failed = d.error.is_some();
        let p = style::pal(ui);
        let draft = d.text(&c.composer_text);
        let empty = draft == c.composer_text;
        let paused = d.paused();
        let (text,ink) = if draft.is_empty() && !failed {
            (if d.pending { t("Starting dictation…") } else if paused { t("Paused") } else { t("Listening…") },p.text_faint)
        } else { (draft.as_str(),p.text) };
        let font = FontId::proportional(font_size);
        let mut job = egui::text::LayoutJob::simple(text.to_owned(),font.clone(),ink,input.width());
        if let Some(message) = &d.error {
            let separator = if text.is_empty() { "" } else { "\n" };
            job.append(&format!("{separator}{message}"),0.0,egui::TextFormat::simple(font,p.warn));
        }
        let g = ui.painter().layout_job(job);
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
            || shortcuts && ui.input_mut(|i|i.consume_key(egui::Modifiers::NONE,Key::Escape));
        let mut toggle = button(ui,pane,"chat-dictation-pause",pause,false)
            .on_hover_text(if failed { t("Retry dictation") } else if paused { t("Resume dictation") } else { t("Pause dictation") }).clicked();
        let done = button(ui,pane,"chat-dictation-accept",accept,false).on_hover_text(t("Insert into draft")).clicked();
        pt.text(cancel.center(),Align2::CENTER_CENTER,icons::X,style::icon_font(19.0),p.text_muted);
        pt.circle_filled(pause.center(),side/2.0,p.subtle);
        if failed {
            #[cfg(debug_assertions)]
            crate::devtest::record("chat-dictation-retry", pause);
            pt.text(pause.center(),Align2::CENTER_CENTER,icons::ARROW_CLOCKWISE,style::icon_font(18.0),p.text);
        } else if paused {
            pt.text(pause.center(),Align2::CENTER_CENTER,icons::PLAY,style::icon_font(18.0),p.text);
        } else {
            for dx in [-3.3,3.3] {
                pt.rect_filled(Rect::from_center_size(pause.center()+vec2(dx,0.0),vec2(3.0,13.0)),2,p.text);
            }
        }
        pt.rect_filled(accept,10,if empty {p.subtle} else {p.accent});
        pt.text(accept.center(),Align2::CENTER_CENTER,icons::CHECK,style::icon_font(20.0),if empty {p.text_faint} else {Color32::WHITE});
        if failed {
            let label = pt.layout_no_wrap(t("Retry dictation").to_owned(),style::medium(style::SMALL),p.accent_text);
            let width = label.size().x + 16.0;
            if x-bar.left() > width {
                toggle |= button(ui,pane,"chat-dictation-retry-label",centered(bar.left(),y,width,side),false).clicked();
                pt.galley(bar.left_center()+vec2(8.0,-label.size().y/2.0),label,p.accent_text);
            }
        } else if x-bar.left() >= 65.0 {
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
        if done && !click_cancel && (!empty || !paused) {
            d.insert_after_finish = true;
            d.suspend();
        }
        if click_cancel || (d.insert_after_finish && d.paused() && !empty) {
            c.dictation = None;
            c.focus_composer = true;
            if !click_cancel {
                c.composer_text = draft;
                c.cursor_to_end = true;
                c.history_cursor = None;
                self.mark_dirty();
            }
        } else if toggle && !d.pending {
            d.insert_after_finish = false;
            if paused { d.resume(); } else { d.suspend(); }
        } else if !paused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(42));
        }
    }
}

pub(super) enum QueueAction {
    Resume,
    Steer(usize),
    Edit(usize),
    Preview(std::path::PathBuf),
}

pub(super) const QUEUE_ROW: f32 = 42.0;

pub(super) fn queue_shelf(ui: &mut Ui, pane: PaneId, c: &mut ChatSession, rect: Rect, writable: bool,
    mut thumbnail: impl FnMut(&std::path::Path) -> Option<egui::TextureId>) -> Option<QueueAction>
{
    let p = style::pal(ui);
    let pt = ui.painter_at(rect);
    let fill = if p.is_dark() && !style::is_translucent() { Color32::from_rgb(25,26,30) } else { dock_surface_fill(&p) };
    let radius = CornerRadius { nw: 14, ne: 14, sw: 4, se: 4 };
    pt.rect_filled(rect,radius,fill);
    pt.rect_stroke(rect,radius,Stroke::new(1.0,p.border),StrokeKind::Inside);
    let paused = c.queue_is_paused();
    let pending = c.steering_row();
    let can_resume = writable && !c.turn_state.is_busy() && c.queue_edit.is_none() && pending.is_none();
    let y = rect.top()+19.0;
    let fg = if paused { p.warn } else { p.text };
    let mut action = None;
    let mut right = rect.right()-6.0;
    if let Some((i, _)) = &c.queue_edit {
        let label = crate::i18n::tf("Editing #{}", &[&(i+1).to_string()]);
        let r = pt.text(pos2(right-7.0,y),Align2::RIGHT_CENTER,label,style::semibold(12.0),p.accent_text);
        right = r.left();
    } else if paused {
        let full = rect.width() > 278.0;
        let w = if full { 118.0 } else { 28.0 };
        let r = centered(right-w,y,w,28.0);
        let color = if can_resume { p.accent_text } else { p.text_faint };
        if can_resume && button(ui,pane,"chat-queue-resume",r,false).on_hover_text(t("Resume queue")).clicked() {
            action = Some(QueueAction::Resume);
        }
        pt.text(r.left_center()+vec2(14.0,0.0),Align2::CENTER_CENTER,icons::PLAY,style::icon_font(13.0),color);
        if full { pt.text(r.left_center()+vec2(26.0,0.0),Align2::LEFT_CENTER,t("Resume queue"),style::medium(12.0),color); }
        right = r.left()-2.0;
    }
    let fold = centered(rect.left()+6.0,y,(right-rect.left()-6.0).min(160.0),30.0);
    if button(ui,pane,"chat-queue-fold",fold,false).clicked() { c.queue_collapsed = !c.queue_collapsed; }
    let mid = fold.left_center()+vec2(14.0,0.0);
    if paused {
        for dx in [-3.0,3.0] {
            pt.rect_stroke(Rect::from_center_size(mid+vec2(dx,0.0),vec2(3.0,11.0)),1,Stroke::new(1.2,fg),StrokeKind::Middle);
        }
    } else {
        for dy in [-4.0,0.0,4.0] {
            pt.hline(mid.x-6.0..=mid.x+if dy < 0.0 { 6.0 } else { 1.0 },y+dy,Stroke::new(1.2,p.text_muted));
        }
        pt.text(mid+vec2(5.0,2.0),Align2::CENTER_CENTER,icons::PLAY,style::icon_font(8.0),p.text_muted);
    }
    let mut x = mid.x+13.0;
    if fold.width() > 140.0 {
        let title = if paused { t("Queue paused") }
            else if c.pending_question.is_some() { t("After reply") }
            else { t("Up next") };
        x = pt.text(pos2(x,y),Align2::LEFT_CENTER,title,style::semibold(12.0),fg).right()+7.0;
    }
    let count = pt.layout_no_wrap(c.queued_prompts.len().to_string(),style::medium(11.0),p.text_muted);
    let badge = centered(x,y,(count.size().x+8.0).max(17.0),17.0);
    pt.rect_filled(badge,5,p.subtle);
    pt.galley(badge.center()-count.size()*0.5,count,p.text_muted);
    pt.text(badge.right_center()+vec2(13.0,0.0),Align2::CENTER_CENTER,
        if c.queue_collapsed { icons::CARET_DOWN } else { icons::CARET_UP },style::icon_font(12.0),p.text_faint);
    if c.queue_collapsed || rect.height() <= 38.0 { return action; }

    let area = Rect::from_min_max(rect.min+vec2(6.0,36.0),rect.max-vec2(6.0,2.0));
    let mut rows = ui.new_child(UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
    rows.set_clip_rect(ui.clip_rect().intersect(area));
    let scroll = ScrollArea::vertical().id_salt(("chat-queue",pane)).auto_shrink([false,false]).min_scrolled_height(1.0);
    let mut remove = None;
    crate::ui::kit::show_rows(scroll,&mut rows,QUEUE_ROW,c.queued_prompts.len(),|ui, range| {
        for ix in range {
            let q = &c.queued_prompts[ix];
            let (r,_) = ui.allocate_exact_size(vec2(ui.available_width(),QUEUE_ROW),Sense::hover());
            if !ui.is_rect_visible(r) { continue; }
            let pt = ui.painter_at(r);
            let editing = c.queue_edit.as_ref().is_some_and(|(i,_)| *i==ix);
            if editing || ui.rect_contains_pointer(r) { pt.rect_filled(r.shrink2(vec2(0.0,2.0)),7,p.hover); }
            let y = r.center().y;
            pt.text(r.left_center()+vec2(15.0,0.0),Align2::CENTER_CENTER,(ix+1).to_string(),style::mono(11.0),p.text_faint);
            let mut x = r.left()+31.0;
            let files = if editing { &c.attachments } else { &q.attachments };
            let text = if editing { &c.composer_text } else { &q.text };
            let preview_count = if r.width() > 440.0 { 3 } else if r.width() > 285.0 { 2 } else { 1 };
            let mut shown = 0;
            for (n, file) in files.iter().enumerate().filter(|(_,a)| a.is_image).take(preview_count) {
                let Some(texture) = thumbnail(&file.path) else { continue };
                let thumb = centered(x,y,32.0,32.0);
                let resp = button(ui,pane,&format!("chat-queue-image-{ix}-{n}"),thumb,false)
                    .on_hover_text(&file.display_name);
                paint_rounded_image(&pt,thumb,texture,CornerRadius::same(6));
                pt.rect_stroke(thumb,6,Stroke::new(1.0,if resp.hovered() { p.accent } else { p.border }),StrokeKind::Inside);
                if resp.clicked() { action = Some(QueueAction::Preview(file.path.clone())); }
                x += 36.0;
                shown += 1;
            }
            if files.len() > shown && r.width() > 190.0 {
                let label = if shown == 0 { files.len().to_string() } else { format!("+{}",files.len()-shown) };
                let badge = centered(x,y,34.0,24.0);
                pt.rect_filled(badge,5,p.subtle);
                if shown == 0 { pt.text(badge.left_center()+vec2(9.0,0.0),Align2::CENTER_CENTER,icons::FILE,style::icon_font(13.0),p.text_muted); }
                pt.text(badge.center()+vec2(if shown==0 {7.0} else {0.0},0.0),Align2::CENTER_CENTER,label,style::medium(11.0),p.text_muted);
                ui.interact(badge,Id::new(("queue-files",pane,ix)),Sense::hover())
                    .on_hover_text(files.iter().map(|f| f.display_name.as_str()).collect::<Vec<_>>().join("\n"));
                x += 38.0;
            }
            if shown > 0 { x += 4.0; }
            let close = centered(r.right()-30.0,y,27.0,27.0);
            let edit = centered(close.left()-30.0,y,27.0,27.0);
            let mut end = if c.queue_edit.is_some() { r.right()-8.0 } else { edit.left() };
            if pending == Some(ix) {
                end -= 27.0;
                crate::ui::status::paint_spinner(&pt,pos2(end+12.0,y),13.0,p.accent_text);
            } else if writable && c.capabilities.supports_steer && c.queue_edit.is_none() {
                let full = r.width() >= 270.0;
                let w = if full { 60.0 } else { 26.0 };
                let steer = centered(end-w-3.0,y,w,25.0);
                end = steer.left();
                let blocked = c.steer_prompt_blocker(&q.text, &q.attachments);
                let color = if let Some(reason) = blocked {
                    ui.interact(steer,Id::new(("queue-steer-disabled",pane,ix)),Sense::hover()).on_hover_text(reason);
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("chat-queue-steer-disabled-{ix}"), steer);
                    p.text_faint
                } else {
                    let resp = button(ui,pane,&format!("chat-queue-steer-{ix}"),steer,false)
                        .on_hover_text(t("Send this message to the active turn now"));
                    if resp.clicked() { action = Some(QueueAction::Steer(ix)); }
                    if resp.hovered() { p.accent_text } else { p.text_muted }
                };
                let anchor = if full { steer.left_center()+vec2(12.0,0.0) } else { steer.center() };
                pt.text(anchor,Align2::CENTER_CENTER,icons::ARROW_ELBOW_LEFT_UP,style::icon_font(14.0),color);
                if full { pt.text(anchor+vec2(10.0,0.0),Align2::LEFT_CENTER,t("Steer"),style::medium(12.0),color); }
            }
            let body = centered(x,y,(end-x-3.0).max(1.0),26.0);
            let row_button = |ui: &Ui, tag: &str, rect, icon, tip, color| {
                let resp = button(ui,pane,&format!("chat-queue-{tag}-{ix}"),rect,false).on_hover_text(tip);
                pt.text(rect.center(),Align2::CENTER_CENTER,icon,style::icon_font(15.0),
                    if resp.hovered() { color } else { p.text_faint });
                resp.clicked()
            };
            let label = text.trim().lines().next().filter(|s| !s.is_empty())
                .unwrap_or_else(|| files.first().map_or(t("Attachment"),|a| a.display_name.as_str()));
            truncated_label(&pt,body.left_center(),body.width(),label,FontId::proportional(13.0),if editing { p.accent_text } else { p.text });
            if writable && c.queue_edit.is_none() && pending.is_none() && c.dictation.is_none() && c.worktree_prompt.is_none() {
                let resp = ui.interact(body,Id::new(("queue-label",pane,ix)),Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if text.is_empty() { label } else { text });
                if row_button(ui,"remove",close,icons::X,t("Remove from queue"),p.err) {
                    remove = Some(ix);
                } else if row_button(ui,"edit",edit,icons::PENCIL_SIMPLE,t("Edit queued message"),p.text) || resp.clicked() {
                    action = Some(QueueAction::Edit(ix));
                }
            }
        }
    });
    if let Some(ix) = remove { c.queued_prompts.remove(ix); }
    action
}
