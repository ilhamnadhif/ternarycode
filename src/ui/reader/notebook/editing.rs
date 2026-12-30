//! Per-tab notebook state. The open file is always the saveable document, even
//! while a cell has focus. A draft holds only the text of that one cell.
use super::*;
use super::document::{Change, Document};
use crate::{actions::Action, app::App, editor::{self, Find, OpenFile}, ui::docview_ui};
use std::{collections::{BTreeSet, VecDeque}, sync::mpsc};

#[derive(Default)]
pub(crate) struct Session {
    rev: u64,
    loading: Option<mpsc::Receiver<Notebook>>,
    book: Option<Notebook>,
    pad: Pad,
    undo: History,
    redo: History,
    group: Option<(usize, f64)>,
    resume: bool,
    python: Option<runtime::Python>,
    confirm: Option<Run>,
    error: Option<&'static str>,
}

struct Snapshot {
    text: String,
    selected: Option<usize>,
    stale: BTreeSet<usize>,
}

#[derive(Default)]
struct History {
    entries: VecDeque<Snapshot>,
    bytes: usize,
}

impl History {
    fn push(&mut self, text: String, selected: Option<usize>, stale: BTreeSet<usize>) {
        self.bytes += text.len();
        self.entries.push_back(Snapshot { text, selected, stale });
        while self.bytes > 16 << 20 || self.entries.len() > 60 {
            self.bytes -= self.entries.pop_front().unwrap().text.len();
        }
    }

    fn pop(&mut self) -> Option<Snapshot> {
        let entry = self.entries.pop_back()?;
        self.bytes -= entry.text.len();
        Some(entry)
    }
}

#[derive(Default)]
pub(super) struct Pad {
    // Track outputs produced by earlier code without adding private metadata to the file.
    pub stale: BTreeSet<usize>,
    pub selected: Option<usize>,
    pub draft: Option<Draft>,
    pub caret: Option<usize>,
    writable: bool,
    python: bool,
    reveal: Option<usize>,
    event: Option<Command>,
}

pub(super) struct Draft {
    pub index: usize,
    id: egui::Id,
    text: String,
    changed: bool,
    focus: bool,
    select: Option<(usize, usize)>,
    highlight: Option<(usize, usize)>,
    locked: bool,
}

#[derive(Clone, Copy)]
enum Run {
    All,
    Cell(usize),
}

#[derive(Clone, Copy)]
enum Command {
    Run(Run),
    Select(usize, bool),
    Finish,
    Change(Change),
    Undo,
    Redo,
}

fn update(file: &mut OpenFile, next: String) -> String {
    let previous = std::mem::replace(&mut file.text, next);
    file.rev += 1;
    (file.lines, file.max_line_bytes) = file.text.split('\n').fold((0, 0), |(lines, longest), line| {
        (lines + 1, longest.max(line.len()))
    });
    file.compare_diff = None;
    file.refresh_dirty();
    previous
}

impl Session {
    fn load(&mut self, rt: &tokio::runtime::Runtime, ctx: &egui::Context, file: &mut OpenFile) {
        if self.rev != file.rev { *self = Self { rev: file.rev, ..Self::default() }; }
        if file.conflict || file.read_only {
            self.confirm = None;
            self.python = None;
        }
        if let Some(reply) = self.python.as_mut().and_then(runtime::Python::poll) {
            match reply {
                Ok(results) => {
                    if let Some(doc) = self.book.as_ref().and_then(|b| b.document.as_ref()) {
                        let mut stale = self.pad.stale.clone();
                        for (index, _) in &results { stale.remove(index); }
                        match runtime::apply(doc, &file.text, results) {
                            Ok((text, i)) => self.commit(file, Snapshot { text, selected: Some(i), stale }, false, false),
                            Err(err) => self.error = Some(err),
                        }
                    }
                }
                Err(err) => { self.python = None; self.error = Some(err); }
            }
        }
        if self.book.is_some() { return; }
        if let Some(rx) = &self.loading {
            self.book = Some(match rx.try_recv() {
                Ok(book) => book,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Notebook::notice(t("Could not load notebook.")),
            });
            self.loading = None;
            if let Some(i) = self.pad.selected {
                self.select(file, i, self.resume, None);
                self.resume = false;
            }
        } else if file.truncated || file.lossy {
            self.book = Some(Notebook::notice(t("Open a UTF-8 notebook of 8 MiB or less.")));
        } else {
            let (tx, rx) = mpsc::channel();
            self.loading = Some(rx);
            let text = file.text.clone();
            let ctx = ctx.clone();
            rt.spawn_blocking(move || {
                let _ = tx.send(parse(text.as_bytes()));
                ctx.request_repaint();
            });
        }
    }

    fn select(&mut self, file: &OpenFile, index: usize, edit: bool, range: Option<(usize, usize)>) {
        self.group = None;
        self.pad.draft = None;
        let Some(book) = self.book.as_mut() else { return; };
        let Some(cell) = book.document.as_ref().and_then(|d| d.cells.get(index)) else {
            self.pad.selected = None;
            return;
        };
        self.pad.selected = Some(index);
        let locked = file.read_only || file.conflict || !cell.editable || self.python.as_ref().is_some_and(|py| py.running);
        if (range.is_some() && cell.text.len() <= document::MAX_SOURCE) || (edit && !locked) {
            self.pad.draft = Some(Draft {
                index, text: cell.text.clone(), changed: false, focus: range.is_none(), select: range, highlight: range, locked,
                id: egui::Id::new(("notebook-edit", &file.path, index, file.rev)),
            });
        }
        for block in &mut book.blocks[..=cell.block] {
            if block.kind == Kind::Markdown && block.end > cell.block { block.folded = false; }
        }
    }

    fn write(&mut self, file: &mut OpenFile, now: f64) {
        let Some(draft) = &mut self.pad.draft else { return; };
        if !std::mem::take(&mut draft.changed) || !self.pad.writable { return; }
        let Some(book) = self.book.as_mut() else { return; };
        let Some(doc) = &mut book.document else { return; };
        let i = draft.index;
        if doc.cells[i].text == draft.text { return; }
        let next = match doc.replace(&file.text, i, &draft.text) {
            Ok(text) => text,
            Err(err) => {
                self.error = Some(err);
                draft.text.clone_from(&doc.cells[i].text);
                return;
            }
        };
        let previous = update(file, next);
        if !self.group.is_some_and(|(cell, time)| i == cell && now - time < 0.75) {
            self.undo.push(previous, Some(i), self.pad.stale.clone());
        }
        self.group = Some((i, now));
        self.redo = History::default();
        self.error = None;
        self.rev = file.rev;
        let start = doc.cells[i].block;
        let block = &mut book.blocks[start];
        if matches!(block.kind, Kind::Input(_)) && block.end > start + 1 { self.pad.stale.insert(i); }
        block.content = if matches!(block.kind, Kind::Input(_)) && draft.text.len() <= BLOCK_BYTES
            && draft.text.lines().count() <= BLOCK_LINES
        {
            Content::Code(draft.text.clone())
        } else {
            Budget::default().text(draft.text.clone(), block.kind == Kind::Markdown)
        };
        book.index_cells();
    }

    fn act(&mut self, file: &mut OpenFile, command: Command) {
        self.group = None;
        let selected = self.pad.selected;
        let (snapshot, resume) = match command {
            Command::Select(index, edit) => {
                self.select(file, index, edit, None);
                if let (Some(draft), Some(pos)) = (&mut self.pad.draft, self.pad.caret.take()) {
                    draft.select = Some((pos, pos));
                }
                return;
            }
            Command::Finish => { self.pad.draft = None; return; }
            _ if !self.pad.writable => return,
            Command::Run(run) => {
                if self.python.is_none() || matches!(run, Run::All) {
                    self.pad.draft = None;
                    self.confirm = Some(run);
                } else {
                    self.start(file, run, None);
                }
                return;
            }
            Command::Change(op) => {
                let Some(doc) = self.book.as_ref().and_then(|b| b.document.as_ref()) else { return; };
                let index = selected.unwrap_or_else(|| doc.cells.len().saturating_sub(1));
                let (next, i) = match doc.change(&file.text, index, op) {
                    Ok(result) => result,
                    Err(err) => { self.error = Some(err); return; }
                };
                self.redo = History::default();
                let stale = self.pad.after_change(op, index, i);
                (Snapshot { text: next, selected: Some(i), stale }, matches!(op, Change::AddText | Change::AddCode | Change::Convert))
            }
            Command::Undo | Command::Redo => {
                let stack = if matches!(command, Command::Undo) { &mut self.undo } else { &mut self.redo };
                let Some(previous) = stack.pop() else { return; };
                (previous, self.pad.draft.is_some())
            }
        };
        self.commit(file, snapshot, resume, matches!(command, Command::Undo));
    }

    fn commit(&mut self, file: &mut OpenFile, snapshot: Snapshot, resume: bool, undo: bool) {
        let previous = update(file, snapshot.text);
        let stack = if undo { &mut self.redo } else { &mut self.undo };
        stack.push(previous, self.pad.selected, std::mem::take(&mut self.pad.stale));
        self.rev = file.rev;
        self.error = None;
        self.book = None;
        self.resume = resume;
        self.pad = Pad { stale: snapshot.stale, selected: snapshot.selected, reveal: snapshot.selected, ..Default::default() };
    }

    fn start(&mut self, file: &OpenFile, run: Run, ctx: Option<&egui::Context>) {
        self.confirm = None;
        self.group = None;
        let Some(book) = &self.book else { return; };
        let index = match run { Run::All => None, Run::Cell(i) => Some(i) };
        let result = book.batch(index).and_then(|batch| {
            if self.python.is_none() {
                let ctx = ctx.ok_or(t("Please start the runtime first."))?;
                self.python = Some(runtime::Python::start(&file.path, ctx.clone())?);
            }
            self.python.as_mut().unwrap().run(batch)
        });
        match result {
            Ok(()) => {
                self.pad.draft = None;
                self.error = None;
                self.redo = History::default();
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn shortcuts(&mut self, ui: &Ui) {
        use egui::{Key, Modifiers as M};
        let focus = ui.ctx().memory(|m| m.focused());
        if focus.is_some() && focus != self.pad.draft.as_ref().map(|d| d.id) { return; }
        ui.input_mut(|input| {
            if focus.is_some() {
                // Bound one paste before egui allocates a glyph for every character.
                input.events.retain(|event| {
                    if let egui::Event::Paste(text) | egui::Event::Text(text) = event
                        && text.len() > document::MAX_SOURCE {
                        self.error = Some(t("This paste exceeds the 128 KiB cell limit."));
                        return false;
                    }
                    true
                });
            }
            if input.consume_key(M::COMMAND | M::SHIFT, Key::Z) || input.consume_key(M::COMMAND, Key::Y) {
                self.pad.event = Some(Command::Redo);
            } else if input.consume_key(M::COMMAND, Key::Z) {
                self.pad.event = Some(Command::Undo);
            } else if self.pad.python && let Some(i) = self.pad.selected && input.consume_key(M::SHIFT, Key::Enter) {
                let code = self.book.as_ref().is_some_and(|b| b.document.as_ref()
                    .and_then(|d| d.cells.get(i)).is_some_and(|c| matches!(b.blocks[c.block].kind, Kind::Input(_))));
                self.pad.event = Some(if code { Command::Run(Run::Cell(i)) } else { Command::Finish });
            } else if self.pad.draft.is_some() && (input.consume_key(M::NONE, Key::Escape)
                || input.consume_key(M::COMMAND, Key::Enter)) {
                self.pad.event = Some(Command::Finish);
            } else if self.pad.draft.is_none() && let Some(doc) = self.book.as_ref().and_then(|b| b.document.as_ref())
                && !doc.cells.is_empty()
            {
                if let Some(i) = self.pad.selected && input.consume_key(M::NONE, Key::Enter) {
                    self.pad.event = Some(Command::Select(i, true));
                } else {
                    let next = if input.consume_key(M::NONE, Key::ArrowDown) {
                        self.pad.selected.map_or(0, |i| (i + 1).min(doc.cells.len() - 1))
                    } else if input.consume_key(M::NONE, Key::ArrowUp) {
                        self.pad.selected.unwrap_or(0).saturating_sub(1)
                    } else { return; };
                    self.pad.event = Some(Command::Select(next, false));
                    self.pad.reveal = Some(next);
                }
            }
        });
    }
}

impl App {
    pub(crate) fn notebook_body(&mut self, ui: &mut Ui, project: tc_core::ProjectId, body: Rect, side: Option<usize>) -> bool {
        let overlay = self.overlay_open();
        let Some(e) = self.editors.get_mut(&project) else { return false; };
        let Some(file) = e.files.get_mut(side.unwrap_or(e.active)) else { return false; };
        if file.doc.is_some() || !editor::is_notebook(&file.path) {
            file.notebook = None;
            return false;
        }
        let mut session = file.notebook.take().unwrap_or_default();
        session.load(&self.rt, ui.ctx(), file);
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(("notebook", &file.path, side)).max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)));
        ui.set_clip_rect(ui.clip_rect().intersect(body));
        if let Some(book) = session.book.as_mut() {
            if book.blocks.is_empty() && let Some(notice) = book.notice {
                ui.add_space(24.0);
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(24, 8)).show(&mut ui, |ui| {
                    ui.label(RichText::new(t("Cannot open notebook")).font(style::semibold(style::TITLE)));
                    ui.add_space(4.0);
                    ui.colored_label(style::pal(ui).text_muted, notice);
                });
            } else if side.is_some() {
                book.show(&mut ui, &file.path, file.text_zoom, &mut Pad::default());
            } else {
                let busy = session.python.as_ref().is_some_and(|py| py.running);
                session.pad.writable = !file.read_only && !file.conflict && book.document.is_some() && !busy && session.confirm.is_none();
                session.pad.python = session.pad.writable && matches!(book.syntax.as_str(), "" | "py");
                if file.conflict { session.pad.draft = None; }
                if !file.dirty() { session.group = None; }
                if !overlay && !egui::Popup::is_any_open(ui.ctx()) && session.confirm.is_none() && !busy && (self.editor_keyboard || ui.rect_contains_pointer(body)
                    || session.pad.draft.as_ref().is_some_and(|d| ui.ctx().memory(|m| m.has_focus(d.id)))) {
                    session.shortcuts(&ui);
                }
                session.toolbar(&mut ui, file, &mut self.actions);
                if session.confirm.is_none() && !session.python.as_ref().is_some_and(|py| py.running) {
                    session.search(&mut ui, file, &mut e.find);
                }
                if let Some(book) = session.book.as_mut() {
                    session.pad.caret = None;
                    book.show(&mut ui, &file.path, file.text_zoom, &mut session.pad);
                }
                if !overlay && (ui.rect_contains_pointer(body) || session.pad.draft.as_ref().is_some_and(|d| {
                    d.focus || ui.ctx().memory(|m| m.has_focus(d.id))
                })) {
                    self.editor_seen = true;
                }
                session.write(file, ui.input(|i| i.time));
                if let Some(event) = session.pad.event.take() && session.confirm.is_none()
                    && !session.python.as_ref().is_some_and(|py| py.running) {
                    session.act(file, event);
                    ui.ctx().request_repaint();
                }
            }
        } else {
            ui.centered_and_justified(|ui| ui.spinner());
        }
        file.notebook = Some(session);
        true
    }
}

fn marked(_name: &str, response: egui::Response) -> bool {
    #[cfg(debug_assertions)]
    crate::devtest::record(format!("notebook-{_name}"), response.rect);
    response.clicked()
}

fn icon(ui: &mut Ui, name: &str, glyph: &str, hint: &str, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| marked(name, kit::icon_button_ex(ui, glyph, hint, false, 26.0))).inner
}

impl Session {
    fn toolbar(&mut self, ui: &mut Ui, file: &mut OpenFile, actions: &mut Vec<Action>) {
        let p = style::pal(ui);
        let book = self.book.as_ref().unwrap();
        let doc = book.document.as_ref();
        let busy = self.python.as_ref().is_some_and(|py| py.running);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), egui::Sense::hover());
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.border));
        let bar = r.shrink2(vec2(8.0, 0.0));
        let writable = self.pad.writable;
        let narrow = bar.width() < 342.0;
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = 2.0;
        if !file.read_only && doc.is_some() {
            for (op, name, glyph, text, hint) in [
                (Change::AddCode, "add-code", icons::CODE, t("Code"), t("Add code cell")),
                (Change::AddText, "add-text", icons::TEXT_AA, t("Text"), t("Add Markdown cell")),
            ] {
                let enabled = writable && doc.is_some_and(|d| d.can(0, op));
                let clicked = if narrow { icon(&mut row, name, glyph, hint, enabled) } else {
                    row.add_enabled_ui(enabled, |ui| marked(name,
                        kit::button_ex(ui, kit::Kind::Ghost, Some(icons::PLUS), text, false).on_hover_text(hint))).inner
                };
                if clicked { self.pad.event = Some(Command::Change(op)); }
            }
            if !narrow { row.separator(); }
            if self.pad.python && !book.blocks.is_empty() {
                let run = if narrow {
                    icon(&mut row, "run-all", icons::PLAY, t("Run all cells locally"), true)
                } else {
                    marked("run-all", kit::button_ex(&mut row, kit::Kind::Ghost, Some(icons::PLAY), t("Run all"), false))
                };
                if run { self.pad.event = Some(Command::Run(Run::All)); }
            }
            if self.python.is_some() && self.confirm.is_none() {
                if busy {
                    row.spinner();
                    if !narrow { row.label(RichText::new(t("Running")).color(p.text_muted)); }
                }
                if icon(&mut row, "stop", icons::STOP, t("Stop Python and clear variables"), true) {
                    self.python = None;
                    ui.ctx().request_repaint();
                }
            }
        } else {
            row.label(RichText::new(t("Read-only")).font(style::medium(style::SMALL)).color(p.text_muted));
        }

        // Keep document tools anchored to the right as cell actions and runtime state change.
        let mut tail = bar;
        tail.min.x = row.cursor().left();
        if tail.width() >= 230.0 {
            docview_ui::zoom_controls(ui, &mut file.text_zoom, bar.right(), bar.center().y, 0.8, 2.5);
            tail.max.x -= 98.0;
        }
        let mut tools = ui.new_child(egui::UiBuilder::new().max_rect(tail).layout(egui::Layout::right_to_left(egui::Align::Center)));
        tools.spacing_mut().item_spacing.x = 2.0;
        if tools.available_width() >= 56.0 && icon(&mut tools, "find", icons::MAGNIFYING_GLASS, t("Find in cells"), doc.is_some()) {
            actions.push(Action::Find);
        }
        if !file.read_only && doc.is_some() {
            if tools.available_width() >= 86.0 {
                if icon(&mut tools, "redo", icons::ARROW_CLOCKWISE, t("Redo"), writable && !self.redo.entries.is_empty()) {
                    self.pad.event = Some(Command::Redo);
                }
                if icon(&mut tools, "undo", icons::ARROW_COUNTER_CLOCKWISE, t("Undo"), writable && !self.undo.entries.is_empty()) {
                    self.pad.event = Some(Command::Undo);
                }
            }
            if tools.available_width() >= 26.0 && icon(&mut tools, "save", icons::FLOPPY_DISK, t("Save notebook"), file.dirty() && writable) {
                actions.push(Action::SaveFile);
            }
        }
        if tools.available_width() > 150.0 && (!book.language.is_empty() || self.python.is_some()) {
            let language = if self.python.is_some() { t("Python 3 · Local") }
                else if book.language.eq_ignore_ascii_case("python") { t("Python") } else { &book.language };
            tools.separator();
            tools.add_space(6.0);
            tools.add(egui::Label::new(RichText::new(language).font(style::medium(style::SMALL)).color(p.text_muted)).truncate());
        }
        if file.conflict {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(p.warn, t("Notebook changed on disk. Choose which version to keep."));
                if ui.button(t("Discard edits and reload")).clicked() { actions.push(Action::ReloadFile); }
                if ui.button(t("Overwrite disk file")).clicked() { actions.push(Action::ForceSave); }
            });
        }
        if let Some(err) = self.error {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(p.warn, err);
                if kit::icon_button_ex(ui, icons::X, t("Dismiss"), false, 24.0).clicked() { self.error = None; }
            });
        }
        if book.blocks.is_empty() && doc.is_some() && writable {
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.colored_label(p.text_muted, t("Add a code or Markdown cell to begin."));
            });
        }
        if let Some(run) = self.confirm {
            egui::Frame::NONE.fill(p.hover).inner_margin(egui::Margin::symmetric(14, 9)).show(ui, |ui| {
                ui.take_available_width();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                    ui.label(RichText::new(t("Only run trusted code. Local Python can access your files and network.")).color(p.text));
                    let label = match run { Run::All => t("Run all locally"), Run::Cell(_) => t("Run cell locally") };
                    if marked("confirm-run", kit::button_ex(ui, kit::Kind::Primary, Some(icons::PLAY), label, false)) {
                        self.start(file, run, Some(ui.ctx()));
                        ui.ctx().request_repaint();
                    }
                    if marked("cancel-run", kit::button_ex(ui, kit::Kind::Ghost, None, t("Cancel"), false))
                        || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.confirm = None;
                    }
                });
            });
        }
    }

    fn search(&mut self, ui: &mut Ui, file: &mut OpenFile, find: &mut Option<Find>) {
        let Some(doc) = self.book.as_ref().and_then(|b| b.document.as_ref()) else { return; };
        let p = style::pal(ui);
        file.selection = None;
        file.select = None;
        let jump = file.goto_line.take().and_then(|line| doc.at_line(&file.text, line));
        let mut target = jump.map(|i| (i, None));
        if let Some(f) = find {
            let mut close = false;
            let strip = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.take_available_width();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let id = ui.id().with("notebook-find");
                    let enter = ui.memory(|m| m.has_focus(id)) && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let width = (ui.available_width() - 206.0).clamp(105.0, 350.0);
                    let field = kit::field(ui, id, &mut f.query, Some(icons::MAGNIFYING_GLASS), t("Find in cells"), width, true);
                    let mut navigate = field.changed() || f.focus;
                    if std::mem::take(&mut f.focus) || enter { field.request_focus(); }
                    let case = kit::button_full(ui, kit::Kind::Ghost, None, t("Aa"), true, f.case).on_hover_text(t("Match case"));
                    if marked("match-case", case) { f.case = !f.case; navigate = true; }
                    let refreshed = f.refresh_with(file, |query, case| {
                        let mut matches = Vec::new();
                        for (index, cell) in doc.cells.iter().enumerate() {
                            if query.is_empty() || matches.len() == editor::MAX_MATCHES { break; }
                            // Never materialize a multi-megabyte cell in TextEdit from a search.
                            if cell.text.len() > document::MAX_SOURCE || cell.text.len() < query.len() { continue; }
                            let found = editor::find_all_case(&cell.text, query, case);
                            matches.extend(found.into_iter().take(editor::MAX_MATCHES - matches.len())
                                .map(|m| editor::Match { line: index, ..m }));
                        }
                        matches
                    });
                    // Returning to a tab should keep its highlighted occurrence without
                    // scrolling or moving the insertion point in a cell being typed in.
                    if refreshed && !navigate && let Some(draft) = &self.pad.draft
                        && let Some(range) = draft.highlight
                    {
                        f.current = f.matches.iter().position(|m| m.line == draft.index && m.chars == range);
                    }
                    let prev = icon(ui, "previous", icons::CARET_UP, t("Previous match"), !f.matches.is_empty());
                    let next = icon(ui, "next", icons::CARET_DOWN, t("Next match"), !f.matches.is_empty());
                    if (prev || next || navigate || enter)
                        && let Some(m) = f.step(!(prev || enter && ui.input(|i| i.modifiers.shift)), 0)
                    {
                        target = Some((m.line, Some(m.chars)));
                    }
                    if !f.query.is_empty() {
                        let label = match f.current {
                            Some(i) => format!("{} / {}", i + 1, f.matches.len()),
                            None if f.matches.is_empty() => t("No matches").to_string(),
                            None => count(f.matches.len(), t("1 match"), t("{} matches")),
                        };
                        ui.label(RichText::new(label).font(style::medium(style::SMALL)).color(p.text_muted));
                    }
                    close = icon(ui, "close-find", icons::X, t("Close"), true) || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            }).response.rect;
            ui.painter().hline(strip.x_range(), strip.bottom(), Stroke::new(1.0, p.border));
            if close { *find = None; target = None; }
        }
        if let Some(draft) = &mut self.pad.draft {
            draft.highlight = find.as_ref().and_then(|f| f.current.and_then(|i| f.matches.get(i)))
                .filter(|m| m.line == draft.index).map(|m| m.chars);
        }
        if let Some((index, range)) = target {
            self.select(file, index, false, range);
            self.pad.reveal = Some(index);
        }
    }
}

impl Pad {
    fn after_change(&self, op: Change, from: usize, to: usize) -> BTreeSet<usize> {
        let mut stale = self.stale.iter().filter_map(|&i| match op {
            Change::AddCode | Change::AddText | Change::Duplicate if i >= to => Some(i + 1),
            Change::Clear | Change::Convert | Change::Delete if i == from => None,
            Change::Delete if i > from => Some(i - 1),
            Change::Up | Change::Down if i == from => Some(to),
            Change::Up | Change::Down if i == to => Some(from),
            _ => Some(i),
        }).collect::<BTreeSet<_>>();
        if op == Change::Duplicate && self.stale.contains(&from) { stale.insert(to); }
        stale
    }

    fn menu(&mut self, ui: &mut Ui, rect: Rect, doc: &Document, index: usize, block: &Block) {
        let code = matches!(block.kind, Kind::Input(_));
        let outputs = code && (block.end > doc.cells[index].block + 1 || matches!(block.kind, Kind::Input(Some(_))));
        let compact = rect.width() < 220.0;
        let editing = self.draft.is_some();
        let (glyph, hint) = if editing { (icons::CHECK, t("Finish editing")) } else { (icons::PENCIL_SIMPLE, t("Edit cell")) };
        let mut tools = ui.new_child(egui::UiBuilder::new().id(ui.id().with(("cell-actions", index)))
            .max_rect(Rect::from_min_size(pos2(rect.right() - 31.0, rect.top() + 4.0), vec2(26.0, 26.0))));
        let more = kit::icon_button_ex(&mut tools, icons::DOTS_THREE, t("Cell actions"), false, 26.0);
        #[cfg(debug_assertions)]
        crate::devtest::record("notebook-more", more.rect);
        egui::Popup::menu(&more).align(egui::RectAlign::BOTTOM_END).width(215.0).show(|ui| {
            if compact && doc.cells[index].editable && marked("edit", kit::menu_item(ui, Some(glyph), hint, None, false)) {
                self.event = Some(if editing { Command::Finish } else { Command::Select(index, true) });
                ui.close();
            }
            let convert = if code { (icons::TEXT_AA, if outputs { t("Markdown (clears output)") } else { t("Convert to Markdown") }) }
                else { (icons::CODE, t("Convert to code")) };
            for (op, name, icon, label) in [
                (Change::Up, "up", icons::ARROW_UP, t("Move cell up")),
                (Change::Down, "down", icons::ARROW_DOWN, t("Move cell down")),
                (Change::Duplicate, "duplicate", icons::FILES, t("Duplicate cell")),
                (Change::Convert, "convert", convert.0, convert.1),
                (Change::Clear, "clear", icons::ERASER, t("Clear output")),
                (Change::Delete, "delete", icons::TRASH, t("Delete cell")),
            ] {
                if op == Change::Clear && !outputs { continue; }
                if op == Change::Delete { ui.separator(); }
                ui.add_enabled_ui(doc.can(index, op), |ui| {
                    let item = kit::menu_item(ui, Some(icon), label, None, op == Change::Delete);
                    if item.has_focus() {
                        ui.painter().rect_stroke(item.rect, RADIUS, Stroke::new(1.0, style::pal(ui).ring), egui::StrokeKind::Inside);
                    }
                    if marked(name, item) {
                        self.event = Some(Command::Change(op));
                        ui.close();
                    }
                });
            }
        });
        if !compact && (editing || !code) && doc.cells[index].editable {
            let center = pos2(rect.right() - 45.0, rect.top() + 17.0);
            if marked("edit", button(ui, ("edit", index), center, glyph, hint)) {
                self.event = Some(if editing { Command::Finish } else { Command::Select(index, true) });
            }
        }
    }

    pub(super) fn cell(&mut self, ui: &mut Ui, index: usize, rect: Rect, page: &Page<'_>, block: &Block, doc: &Document) {
        if self.reveal == Some(index) {
            if !ui.is_rect_visible(rect) || self.draft.as_ref().is_none_or(|d| d.highlight.is_none()) {
                let target = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height().min(160.0)));
                ui.scroll_to_rect(target, None);
            }
            self.reveal = None;
            ui.ctx().request_repaint();
        }
        if !ui.is_rect_visible(rect) { return; }
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("notebook-cell:{index}"), rect.intersect(ui.clip_rect()));
        let selected = self.selected == Some(index);
        let code = matches!(block.kind, Kind::Input(_));
        if let Kind::Input(number) = block.kind {
            let center = page.prompt_center(rect);
            let hovered = ui.rect_contains_pointer(rect.union(Rect::from_center_size(center, vec2(32.0, 26.0))));
            if self.python && (hovered || selected || number.is_none()) && doc.cells[index].editable
                && matches!(block.content, Content::Code(_)) && !doc.cells[index].text.trim().is_empty()
            {
                let run = button(ui, ("play", index), center, icons::PLAY, t("Run cell locally (Shift+Enter)"));
                #[cfg(debug_assertions)]
                if selected { crate::devtest::record("notebook-run", run.rect); }
                if run.clicked() {
                    self.selected = Some(index);
                    self.event = Some(Command::Run(Run::Cell(index)));
                    return;
                }
            } else {
                page.prompt(ui, rect, index, number);
            }
        }
        if selected {
            let color = if self.draft.is_some() { page.p.accent } else { page.p.accent_text };
            ui.painter().vline(rect.left() - 2.0, rect.top() + 1.0..=rect.bottom() - 1.0, Stroke::new(2.5, color));
            if self.writable { self.menu(ui, rect, doc, index, block); }
            if self.draft.is_some() { return; }
        }
        let mut hit = rect;
        if code && page.gutter == 0.0 { hit.min.y += 30.0; }
        if !code && page.gutter == 0.0 && matches!(&block.content, Content::Markdown(parts)
            if parts.first().is_some_and(|part| part.heading() > 0)) {
            hit.min.x += 26.0;
        }
        hit.max.x -= page.action_width();
        if ui.rect_contains_pointer(hit) {
            if self.writable && doc.cells[index].editable { ui.ctx().set_cursor_icon(egui::CursorIcon::Text); }
            if ui.input(|i| i.pointer.primary_clicked()) {
                let double = ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
                self.event = Some(Command::Select(index, code || double));
            }
        }
    }
}

// A single source line can wrap across multiple visual rows.
fn match_rects(galley: &egui::Galley, origin: egui::Pos2, (from, to): (usize, usize)) -> Vec<Rect> {
    use egui::epaint::text::CharIndex;
    let mut rects = Vec::new();
    let mut offset = 0;
    for row in &galley.rows {
        if offset >= to { break; }
        let start = from.saturating_sub(offset);
        let end = (to - offset).min(row.char_count_excluding_newline().0);
        if start < end {
            let pos = origin + row.pos.to_vec2();
            let x0 = row.x_offset(CharIndex(start));
            let x1 = row.x_offset(CharIndex(end));
            rects.push(Rect::from_min_size(pos + vec2(x0, 0.0), vec2(x1 - x0, row.size.y)));
        }
        offset += row.char_count_including_newline().0;
    }
    rects
}

impl Page<'_> {
    pub(super) fn edit(&self, ui: &mut Ui, top: f32, i: usize, kind: Kind, draft: &mut Draft) -> f32 {
        let mut slot = ui.new_child(egui::UiBuilder::new().id_salt(("draft", i)).max_rect(self.rect(top, 0.0))
            .layout(egui::Layout::top_down(egui::Align::Min)));
        let syntax = if matches!(kind, Kind::Input(_)) { self.syntax } else { "" };
        let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, width: f32| {
            let mut job = code(buffer.as_str(), syntax, &self.p, self.zoom);
            job.wrap.max_width = width;
            ui.painter().layout_job(job)
        };
        let code_cell = matches!(kind, Kind::Input(_));
        let numbers = code_cell && self.width >= 430.0 * self.zoom;
        let frame = egui::Frame::NONE.fill(self.fill()).corner_radius(RADIUS).inner_margin(self.source_margin(code_cell));
        frame.show(&mut slot, |ui| {
            ui.take_available_width();
            let reveal_hit = draft.select.is_some() && draft.highlight.is_some();
            if let Some((a, b)) = draft.select.take() { kit::select_text(ui.ctx(), draft.id, a, b); }
            if std::mem::take(&mut draft.focus) { ui.memory_mut(|m| m.request_focus(draft.id)); }
            let mark = ui.painter().add(egui::Shape::Noop);
            let input = egui::TextEdit::multiline(&mut draft.text).id(draft.id).code_editor().desired_rows(1)
                .desired_width(ui.available_width()).font(style::mono(MONO * self.zoom)).frame(egui::Frame::NONE)
                .interactive(!draft.locked).layouter(&mut layouter).show(ui);
            if numbers { self.line_numbers(ui, &input.galley, input.galley_pos.x, input.galley_pos.y); }
            draft.changed = input.response.changed();
            if let Some(range) = draft.highlight && !input.response.has_focus() && !draft.changed {
                let rects = match_rects(&input.galley, input.galley_pos, range);
                if reveal_hit && let Some(first) = rects.first() { ui.scroll_to_rect(*first, None); }
                let color = style::soft(self.p.warn, 0.38);
                let shapes = rects.into_iter().map(|r| egui::Shape::rect_filled(r, 2, color)).collect();
                ui.painter().set(mark, egui::Shape::Vec(shapes));
            }
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("notebook-editor:{}", draft.index), input.response.rect);
        }).response.rect.height()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn session(file: &OpenFile) -> Session {
        Session {
            rev: file.rev, book: Some(parse(file.text.as_bytes())),
            pad: Pad { writable: true, ..Default::default() }, ..Default::default()
        }
    }

    #[test]
    fn find_uses_the_active_tabs_cells_when_returning_from_a_text_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.ipynb");
        fs::write(&path, r#"{"nbformat":4,"nbformat_minor":4,"metadata":{},"cells":[
            {"cell_type":"markdown","source":"Title"},
            {"cell_type":"code","source":"total + total","outputs":[]}
        ]}"#).unwrap();
        let mut file = editor::load(&path).ok().unwrap();
        let mut s = session(&file);
        let other = dir.path().join("other.txt");
        fs::write(&other, "total").unwrap();
        let text = editor::load(&other).ok().unwrap();
        let mut find = Find::default();
        find.query = "total".into();
        let mut find = Some(find);
        let ctx = egui::Context::default();
        ctx.set_fonts(tc_term::fonts::definitions(&Default::default(), false));
        for visit in 0..2 {
            ctx.run_ui(Default::default(), |ui| s.search(ui, &mut file, &mut find)).drop_without_applying_deltas();
            let f = find.as_mut().unwrap();
            assert_eq!(f.matches.len(), 2);
            assert!(f.matches.iter().all(|m| m.line == 1));
            if visit == 0 {
                s.select(&file, 1, false, Some(f.matches[1].chars));
            } else {
                assert_eq!(f.current, Some(1));
            }
            assert!(f.refresh(&text));
            assert_eq!(f.matches.len(), 1);
        }
    }

    #[test]
    fn search_marks_wrapped_text_by_character_even_after_multibyte_text() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let layout = ui.painter().layout("été abcdefghijklmnop".to_owned(), egui::FontId::monospace(14.0),
                egui::Color32::WHITE, 50.0);
            let rects = match_rects(&layout, pos2(10.0, 12.0), (4, 20));
            assert!(rects.len() >= 2);
            assert!(rects.iter().all(|r| r.width() > 0.0 && r.left() >= 10.0));
            assert!(rects[0].top() > 12.0);
            assert!(match_rects(&layout, pos2(0.0, 0.0), (21, 25)).is_empty());
        }).drop_without_applying_deltas();
    }

    #[test]
    fn previous_output_follows_cell_operations() {
        let pad = Pad { stale: BTreeSet::from([1, 3]), ..Default::default() };
        assert_eq!(pad.after_change(Change::AddCode, 0, 1), BTreeSet::from([2, 4]));
        assert_eq!(pad.after_change(Change::Duplicate, 1, 2), BTreeSet::from([1, 2, 4]));
        assert_eq!(pad.after_change(Change::Up, 2, 1), BTreeSet::from([2, 3]));
        assert_eq!(pad.after_change(Change::Down, 1, 2), BTreeSet::from([2, 3]));
        assert_eq!(pad.after_change(Change::Delete, 1, 1), BTreeSet::from([2]));
        assert_eq!(pad.after_change(Change::Clear, 3, 3), BTreeSet::from([1]));
    }

    #[test]
    fn grouped_edits_undo_redo_and_large_embedded_image_survive_save_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.IPYNB");
        let raw = serde_json::json!({"nbformat":4,"nbformat_minor":4,
            "metadata":{"extension":[42, true]}, "cells":[
                {"cell_type":"markdown","source":["Old title"]},
                {"cell_type":"code","source":"plot()","outputs":[{"data":{"image/png":"A".repeat(2_200_000)}}]}
            ]}).to_string();
        fs::write(&path, &raw).unwrap();
        let mut f = editor::load(&path).ok().unwrap();
        assert!(!f.read_only && !f.truncated);
        f.preview = true;
        let mut s = session(&f);
        s.select(&f, 0, true, None);
        for (time, text) in [(1.0, "# New"), (1.25, "# New title 🌿")] {
            let d = s.pad.draft.as_mut().unwrap();
            d.text = text.to_owned();
            d.changed = true;
            s.write(&mut f, time);
        }
        assert!(f.dirty() && !f.preview);
        assert_eq!(s.undo.entries.len(), 1);
        let changed = raw.replace("Old title", "# New title 🌿");
        assert!(f.text == changed);
        assert!(editor::save(&mut f, false).is_ok());
        s.act(&mut f, Command::Undo);
        assert!(f.text == raw && f.dirty());
        s.pad.writable = true;
        s.act(&mut f, Command::Redo);
        assert!(f.text == changed && !f.dirty());
        let reopened = editor::load(&path).ok().unwrap();
        assert!(reopened.text == changed);
        let d = parse(reopened.text.as_bytes()).document.unwrap();
        assert_eq!(d.cells[0].text, "# New title 🌿");
    }

    #[test]
    fn changed_disk_copy_is_never_overwritten_by_an_ordinary_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.ipynb");
        fs::write(&path, "").unwrap();
        let mut f = editor::load(&path).ok().unwrap();
        let mut s = session(&f);
        s.act(&mut f, Command::Change(Change::AddText));
        fs::write(&path, document::EMPTY).unwrap();
        assert!(matches!(editor::save(&mut f, false), Err(editor::SaveError::ChangedOnDisk)));
        assert!(f.dirty() && f.conflict);
        assert_eq!(fs::read_to_string(&path).unwrap(), document::EMPTY);
        editor::reload(&mut f);
        assert!(!f.dirty() && !f.conflict);
    }

    #[test]
    fn runtime_needs_confirmation_and_only_accepts_complete_python_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.ipynb");
        fs::write(&path, r#"{"cells":[{"cell_type":"code","source":"x=1"}]}"#).unwrap();
        let mut f = editor::load(&path).ok().unwrap();
        let mut s = session(&f);
        assert!(s.python.is_none() && s.confirm.is_none());
        s.act(&mut f, Command::Run(Run::Cell(0)));
        assert!(s.python.is_none() && s.confirm.is_some());
        let book = s.book.as_mut().unwrap();
        assert_eq!(book.batch(None).unwrap(), [(0, "x=1".to_owned())]);
        book.syntax = "js".into();
        assert!(book.batch(None).is_err());
        book.syntax = "py".into();
        book.document.as_mut().unwrap().cells[0].editable = false;
        assert!(book.batch(None).is_err());
        let text = serde_json::json!({"cells":[{"cell_type":"code","source":"a".repeat(BLOCK_BYTES+2)}]});
        assert!(parse(text.to_string().as_bytes()).batch(None).is_err());
    }
}
