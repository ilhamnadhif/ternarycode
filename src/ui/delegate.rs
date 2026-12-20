//! A user-initiated child conversation with a preview of the code and scope it will receive.
use eframe::egui::{self, Ui};
use tc_core::{PaneId, agent::AgentKind};
use tc_lsp::pos::LineIndex;

use super::{dialogs, icons, kit, style};
use crate::app::{App, Dialog, EditorAskDraft};
use crate::i18n::{t, tf};
use crate::model_catalog::Picker;

pub struct Form {
    pub(crate) parent: PaneId,
    pub(crate) generation: u64,
    pub(crate) project: tc_core::ProjectId,
    draft: Option<EditorAskDraft>,
    task: String,
    pub(crate) title: String,
    pub(crate) agent: AgentKind,
    pub(crate) account: Option<String>,
    pub(crate) picker: Picker,
    revision: u64,
    at: usize,
    impact: bool,
    include: bool,
    error: String,
}

impl App {
    pub(super) fn delegate_session(&mut self, parent: PaneId) {
        let Some(pane) = self.panes.get(&parent) else { return };
        if self.team.link(parent).is_some() || !pane.is_live() { return; }
        let agent = pane.tracker.agent.or(pane.last_agent).filter(|a| tc_chat::supported(*a)).unwrap_or(AgentKind::Codex);
        self.dialog = Some(Dialog::Delegate(Box::new(Form {
            parent, project: pane.project, generation: pane.generation, agent, account: None,
            draft: None, title: String::new(), task: String::new(), picker: Picker::default(),
            revision: 0, at: 0, impact: false, include: false, error: String::new(),
        })));
    }

    pub(crate) fn prepare_delegation(&mut self, ctx: &egui::Context, impact: bool) {
        let Some(parent) = self.current_pane() else { return };
        let Some(pane) = self.panes.get(&parent) else { return };
        let generation = pane.generation;
        let agent = pane.tracker.agent.or(pane.last_agent).filter(|a| tc_chat::supported(*a)).unwrap_or(AgentKind::Claude);
        let Some(f) = self.active.and_then(|id| self.editors.get(&id)).and_then(|e| e.file()) else { return };
        let revision = f.rev;
        let line = f.caret.0.saturating_sub(1) as u32;
        let mut at = f.caret_index.unwrap_or(0);
        if f.selection.is_none() && let Some((_, items)) = self.lsp.outline.get(&f.path).filter(|(rev, _)| *rev == f.rev)
            && let Some(symbol) = items.iter().filter(|s| s.start <= line && s.end >= line && s.end > s.start)
                .min_by_key(|s| s.end - s.start)
            && let Some(server) = self.lsp.server_for(&f.path)
        {
            at = LineIndex::new(&f.text).char_index(&f.text, symbol.position, server.enc);
        }
        let title = tf(if impact { "Impact of {}" } else { "Review {}" }, &[&f.name()]).chars().take(80).collect();
        self.ask_symbol("");
        let Some(mut draft) = self.editor_ask.take() else { return };
        draft.question = if impact {
            t("Analyze how changes to this symbol affect callers and tests. Verify the references, identify risks and recommend tests. Do not edit files.").into()
        } else { String::new() };
        if impact { self.ide_cmd(ctx, crate::lsp::IdeCmd::ReferencesAt(at)); }
        self.dialog = Some(Dialog::Delegate(Box::new(Form {
            parent, generation, project: draft.project, task: std::mem::take(&mut draft.question), draft: Some(draft), title, agent, account: None, picker: Picker::default(),
            revision, at, impact, include: true, error: String::new(),
        })));
    }

    pub(super) fn delegate_dialog(&mut self, ui: &mut Ui, form: &mut Form) -> bool {
        let p = style::pal(ui);
        dialogs::begin(ui, 640.0);
        let draft = form.draft.as_ref();
        let title = if form.impact { t("Impact analysis") } else { t("Delegate to agent") };
        let location = draft.map_or_else(|| tf("Parent session · {}", &[&self.session_name(form.parent)]),
            |d| format!("{}  ·  L{}–{}", d.rel_path, d.start_line, d.end_line));
        if dialogs::header(ui, icons::ARROW_ELBOW_DOWN_RIGHT, p.accent, title, Some(&location)) { return false; }
        let current = self.active == Some(form.project) && draft.is_none_or(|d| self.editors.get(&d.project).and_then(|e| e.file())
            .is_some_and(|f| f.path == d.path && f.rev == form.revision));
        let summary = draft.filter(|_| form.impact).and_then(|d| self.impact_summary(d, form.revision, form.at));
        let mut prompt = String::new();
        let mut ready = false;
        dialogs::body(ui, |ui| {
            egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 206.0).clamp(160.0, 530.0))
                .auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 9.0;
                if form.impact {
                    if let Some(text) = &summary {
                        let mut rows = text.lines();
                        let _label = ui.strong(rows.next().unwrap_or_default());
                        #[cfg(debug_assertions)]
                        crate::devtest::record("impact-results", _label.rect);
                        egui::ScrollArea::vertical().id_salt("impact-files").max_height(64.0).show(ui, |ui| {
                            for row in rows { ui.monospace(row); }
                        });
                    } else {
                        ui.weak(t("No reference list available yet. You can still send the code for analysis."));
                    }
                }
                dialogs::field_label(ui, t("Session title"));
                ui.add(egui::TextEdit::singleline(&mut form.title).char_limit(80).desired_width(f32::INFINITY));
                dialogs::field_label(ui, t("Task"));
                ui.add(egui::TextEdit::multiline(&mut form.task).desired_rows(3).desired_width(f32::INFINITY)
                    .hint_text(t("Describe the change, constraints and expected result")));
                let providers: Vec<_> = AgentKind::ALL.into_iter().filter(|a| tc_chat::supported(*a)).collect();
                let labels: Vec<_> = providers.iter().map(|a| a.label()).collect();
                ui.horizontal_wrapped(|ui| {
                    if let Some(i) = kit::select(ui, "delegate-agent", form.agent.label(), &labels, 140.0) {
                        form.agent = providers[i];
                        form.account = None;
                        form.picker = Picker::default();
                        form.error.clear();
                    }
                    let profiles = self.effective_profiles();
                    let mut choices = vec![t("Default account")];
                    choices.extend(profiles.iter().filter(|pr| pr.agent == form.agent && pr.enabled
                        && (form.agent != AgentKind::Antigravity || self.is_agy_profile_active(&pr.id))).map(|pr| pr.id.as_str()));
                    if choices.len() > 1 && let Some(i) = kit::select(ui, "delegate-account",
                        form.account.as_deref().unwrap_or(choices[0]), &choices, 156.0)
                    {
                        form.account = (i != 0).then(|| choices[i].to_owned());
                        form.picker = Picker::default();
                        form.error.clear();
                    }
                });
                let preset = self.preset_for_agent(form.agent);
                if form.picker.target.is_some() && form.picker.target != self.model_target(preset.clone(), self.active, form.account.as_deref()).ok() {
                    form.picker = Picker::default();
                }
                self.run_model_picker(ui, &preset, &mut form.picker, form.account.as_deref(), None);
                if let Some(model) = &form.picker.selected {
                    let tools = match model.tool_calls {
                        None => t("Tool support unknown"),
                        Some(true) => t("Tool calls supported"),
                        Some(false) => t("No tool calls"),
                    };
                    ui.weak(format!("{}  ·  {tools}", model.id));
                }
                let mut task = form.task.clone();
                if let Some(summary) = &summary { task.push_str("\n\n"); task.push_str(summary); }
                if draft.is_some() { ui.checkbox(&mut form.include, t("Include source snippet")); }
                let text = if let Some(draft) = draft.filter(|_| form.include) {
                    crate::editor::format_editor_selection_prompt(&draft.rel_path, draft.start_line, draft.end_line,
                        &draft.syntax, &draft.snippet, &task)
                } else if draft.is_some() { format!("{location}\n{task}") } else { task };
                prompt = crate::profiles::redact_secrets(&text, &self.known_profile_secrets());
                ui.collapsing(tf("Review prompt ({} / 12000 bytes)", &[&prompt.len().to_string()]), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&prompt).monospace()).wrap());
                });
                let parent = self.panes.get(&form.parent).filter(|pane| pane.is_live() && pane.generation == form.generation);
                if !current {
                    ui.colored_label(p.warn, t("The source changed. Reopen this dialog."));
                } else if parent.is_none() || self.team.link(form.parent).is_some() {
                    ui.colored_label(p.warn, t("Choose a live parent session before delegating."));
                } else if prompt.len() > 12_000 {
                    ui.colored_label(p.warn, t("Shorten the task or omit the source snippet."));
                } else if let Some(parent) = parent {
                    ui.weak(tf("Working folder: {}", &[&crate::paths::contract_tilde(&parent.cwd)]));
                    ready = !form.task.trim().is_empty() && !form.title.trim().is_empty() && form.picker.selected.is_some();
                }
                ui.colored_label(p.warn, t("Child sessions request full access where supported. They can edit files and run commands without asking."));
                if !form.error.is_empty() { ui.colored_label(p.err, &form.error); }
            });
        });
        let (cancel, launch) = dialogs::footer(ui, None, t("Start child session"), dialogs::Confirm::Primary, ready);
        if launch && ready {
            match self.launch_delegation(ui.ctx(), form, prompt) {
                Ok(()) => return false,
                Err(e) => form.error = e,
            }
        }
        !cancel
    }
}
