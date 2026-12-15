//! LSP locations arrive as ranges. Read files and build snippets off the GUI
//! thread, and discard work if its document revision or owning project changed.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{self, Ui};
use tc_core::ProjectId;
use tc_lsp::pos::{Encoding, LineIndex};
use tc_lsp::types as lt;

use super::inspect::{background, limited_read};
use super::panel::PanelTab;
use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::lsp::{LocItem, ServerKey};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind { References, Text, Incoming, Outgoing, Peek }

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::References => t("Semantic references"),
            Self::Text => t("Text matches"),
            Self::Incoming => t("Incoming calls"),
            Self::Outgoing => t("Outgoing calls"),
            Self::Peek => t("Peek Definition"),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub kind: Kind,
    popup: bool,
    project: ProjectId,
    path: PathBuf,
    revision: u64,
    pub(crate) at: usize,
    name: String,
    seq: u64,
}

impl Request {
    // Some servers return the name, others the whole declaration. Restrict
    // broad ranges to their first line so a recursive call still goes to its definition.
    pub(crate) fn definition_here(&self, origin: lt::Position, path: &Path, range: &lt::Range) -> bool {
        origin.line == range.start.line && (origin == range.start || range.start < origin && origin < range.end)
            && (path == self.path || crate::paths::canonical(path) == crate::paths::canonical(&self.path))
    }
}

struct Results {
    req: Request,
    items: Arc<[LocItem]>,
    query: String,
    filter: usize,
    limited: bool,
    calls: Option<CallTree>,
}

struct CallTree {
    key: ServerKey,
    enc: Encoding,
    nodes: Vec<CallNode>,
}

struct CallNode {
    // Preserve opaque provider data for subsequent expansions.
    item: Value,
    path: PathBuf,
    pos: lt::Position,
    open: bool,
    visible: bool,
    loading: bool,
    children: Option<Vec<CallNode>>,
}

fn branch_mut<'a>(nodes: &'a mut [CallNode], path: &[usize]) -> Option<&'a mut CallNode> {
    let (&first, rest) = path.split_first()?;
    let node = nodes.get_mut(first)?;
    if rest.is_empty() { Some(node) } else { branch_mut(node.children.as_mut()?, rest) }
}

fn call_nodes(value: Value, incoming: bool) -> Vec<CallNode> {
    let field = if incoming { "from" } else { "to" };
    let mut seen = HashSet::new();
    let Value::Array(rows) = value else { return Vec::new() };
    rows.into_iter().take(3000).filter_map(|mut call| {
        let item = call.get_mut(field)?.take();
        let uri: lt::Uri = serde_json::from_value(item["uri"].clone()).ok()?;
        let path = tc_lsp::pos::path(&uri)?;
        let pos: lt::Position = serde_json::from_value(item["selectionRange"]["start"].clone()).ok()?;
        if !seen.insert((path.clone(), pos.line, pos.character)) { return None; }
        Some(CallNode { item, path, pos, open: false, visible: true, loading: false, children: None })
    }).collect()
}

fn result_filters(ui: &mut Ui, query: &mut String, filter: &mut usize) {
    ui.add(egui::TextEdit::singleline(query).hint_text(t("Filter files and code")).desired_width(f32::INFINITY));
    ui.horizontal_wrapped(|ui| {
        for (i, name) in [t("All"), t("Production"), t("Tests")].into_iter().enumerate() {
            ui.selectable_value(filter, i, name);
        }
    });
}

/// Keep the path to a matching descendant visible. Filtering never issues LSP
/// requests or changes the branch indices used to route pending responses.
fn filter_calls(nodes: &mut [CallNode], root: &Path, query: &str, filter: usize) -> bool {
    let mut any = false;
    for node in nodes {
        let path = node.path.strip_prefix(root).unwrap_or(&node.path);
        let matches = (filter == 0 || is_test(path) == (filter == 2)) && (query.is_empty()
            || node.item["name"].as_str().is_some_and(|s| s.to_lowercase().contains(query))
            || path.to_string_lossy().to_lowercase().contains(query));
        let child = node.open && node.children.as_mut().is_some_and(|c| filter_calls(c, root, query, filter));
        node.visible = matches || child;
        any |= node.visible;
    }
    any
}

enum TreeAction {
    Expand(Vec<usize>, Value),
    Jump(PathBuf, lt::Position, bool),
}

fn call_rows(ui: &mut Ui, root: &Path, nodes: &mut [CallNode], route: &mut Vec<usize>,
    ancestors: &mut Vec<(PathBuf, lt::Position)>, action: &mut Option<TreeAction>) {
    for (i, node) in nodes.iter_mut().enumerate() {
        if !node.visible { continue; }
        route.push(i);
        let cycle = ancestors.iter().any(|(path, pos)| path == &node.path && pos == &node.pos);
        let name = node.item["name"].as_str().unwrap_or("?");
        let file = node.path.strip_prefix(root).unwrap_or(&node.path);
        let label = format!("{}  ·  {}:{}", name, file.display(), node.pos.line + 1);
        ui.push_id(&*route, |ui| {
            ui.horizontal(|ui| {
                ui.add_space((route.len() - 1).min(8) as f32 * 12.0);
                if cycle {
                    ui.weak("↻").on_hover_text(t("Recursive call"));
                } else if node.loading {
                    ui.add(egui::Spinner::new().size(16.0));
                } else if node.children.as_ref().is_some_and(Vec::is_empty) {
                    ui.weak("·").on_hover_text(t("No further calls"));
                } else if route.len() >= 48 {
                    ui.weak("…").on_hover_text(t("Start a new search from this symbol"));
                } else {
                    let icon = if node.open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
                    let button = kit::icon_button_ex(ui, icon, t("Toggle calls"), node.open, 20.0);
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("call-expand:{name}"), button.rect);
                    if button.clicked() {
                        node.open = !node.open;
                        if node.open && node.children.is_none() {
                            node.loading = true;
                            *action = Some(TreeAction::Expand(route.clone(), node.item.clone()));
                        }
                    }
                }
                let split = kit::icon_button_ex(ui, icons::ARROW_SQUARE_OUT, t("Open to Side"), false, 20.0).clicked();
                let response = ui.add(egui::Label::new(&label).truncate().sense(egui::Sense::click()));
                #[cfg(debug_assertions)]
                crate::devtest::record(format!("usage:{}", node.pos.line + 1), response.rect);
                if split || response.on_hover_text(&label).clicked() {
                    *action = Some(TreeAction::Jump(node.path.clone(), node.pos, split));
                }
            });
        });
        if node.open && !cycle && let Some(children) = &mut node.children {
            ancestors.push((node.path.clone(), node.pos));
            call_rows(ui, root, children, route, ancestors, action);
            ancestors.pop();
        }
        route.pop();
    }
}

#[derive(Default)]
pub(crate) struct Navigation {
    seq: u64,
    results: HashMap<ProjectId, Results>,
    peek: Option<Results>,
    pending: Option<Receiver<Results>>,
    pub lenses: HashMap<(PathBuf, u64, usize), Option<usize>>,
    pub hints_for: Option<(PathBuf, u64, usize)>,
    pub hints: HashMap<usize, String>,
    refresh: Option<(PathBuf, Instant)>,
    cancel: Arc<AtomicBool>,
}

impl Navigation {
    pub(super) fn peek_open(&self) -> bool { self.peek.is_some() }

    pub(crate) fn call_failed(&mut self, req: &Request, branch: &[usize]) {
        if let Some(res) = self.results.get_mut(&req.project).filter(|r| r.req.seq == req.seq)
            && let Some(tree) = &mut res.calls && let Some(node) = branch_mut(&mut tree.nodes, branch)
        {
            node.loading = false;
            node.open = false;
        }
    }

    pub(crate) fn forget(&mut self, project: ProjectId) {
        self.results.remove(&project);
        self.invalidate();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin(&mut self, project: ProjectId, path: PathBuf, revision: u64, at: usize, name: String, kind: Kind, popup: bool) -> Request {
        self.seq += 1;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.pending = None;
        self.peek = None;
        if !popup { self.results.remove(&project); }
        Request { project, path, revision, at, name, kind, popup, seq: self.seq }
    }

    pub fn invalidate(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.pending = None;
        self.seq += 1;
        self.lenses.clear();
        self.hints_for = None;
        self.hints.clear();
        self.peek = None;
    }

    pub fn indexed(&mut self, root: &Path) {
        self.refresh = Some((root.to_owned(), Instant::now() + Duration::from_millis(350)));
    }

    pub fn hints_answer(&mut self, path: PathBuf, rev: u64, start: usize, response: serde_json::Value) {
        if self.hints_for.as_ref() != Some(&(path, rev, start)) { return; }
        for hint in response.as_array().into_iter().flatten().take(500) {
            let Some(line) = hint["position"]["line"].as_u64() else { continue };
            let label = &hint["label"];
            let mut text = label.as_str().unwrap_or_default().to_owned();
            for part in label.as_array().into_iter().flatten() { text.push_str(part["value"].as_str().unwrap_or_default()); }
            let row = self.hints.entry(line as usize).or_default();
            if row.len() < 90 { row.push_str("  "); row.extend(text.chars().take(56)); }
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn count(&self, project: ProjectId) -> Option<usize> {
        self.results.get(&project).map(|r| r.calls.as_ref().map_or(r.items.len(), |tree| tree.nodes.len()))
    }
}

fn line_item(path: &Path, text: &str, ix: &LineIndex, line: usize, col: usize) -> LocItem {
    let snippet = line.saturating_sub(2)..(line + 3).min(ix.lines());
    LocItem {
        path: path.into(), line, col, error: false,
        label: ix.line_text(text, line).trim().chars().take(240).collect(),
        detail: snippet.map(|n| format!("{:4}  {}", n + 1, ix.line_text(text, n).chars().take(120).collect::<String>()))
            .collect::<Vec<_>>().join("\n"),
    }
}

impl Results {
    fn new(req: Request, mut items: Vec<LocItem>, limited: bool) -> Self {
        items.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
        items.dedup_by(|a, b| a.path == b.path && a.line == b.line && a.col == b.col);
        Self { req, items: items.into(), limited, query: String::new(), filter: 0, calls: None }
    }
}

fn is_test(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    name.starts_with("test_") || [".test.", ".spec.", "_test."].iter().any(|s| name.contains(s))
        || path.iter().any(|p| matches!(p.to_str(), Some("test" | "tests" | "__tests__")))
}

fn reference_rows(ui: &mut Ui, root: &Path, res: &mut Results) -> Option<(Action, bool)> {
    let p = style::pal(ui);
    let mut jump = None;
    let mut beside = false;
    if res.limited { ui.weak(t("Partial results: search limit reached.")); }
    result_filters(ui, &mut res.query, &mut res.filter);
    ui.separator();
    if res.items.is_empty() { ui.weak(t("No references found.")); }
    let query = res.query.to_lowercase();
    egui::ScrollArea::vertical().id_salt(("references", res.req.seq)).show(ui, |ui| {
        for group in res.items.chunk_by(|a,b| a.path == b.path) {
            let path = &group[0].path;
            let name = path.strip_prefix(root).unwrap_or(path);
            if res.filter != 0 && is_test(name) != (res.filter == 2) { continue; }
            let show_all = query.is_empty() || name.to_string_lossy().to_lowercase().contains(&query);
            let matches = |item: &&LocItem| show_all || item.label.to_lowercase().contains(&query);
            let count = group.iter().filter(matches).count();
            if count == 0 { continue; }
            egui::CollapsingHeader::new(format!("{}  ({count})", name.display())).default_open(true).id_salt(path).show(ui, |ui| {
                for item in group.iter().filter(matches) {
                    ui.horizontal(|ui| {
                        let split = kit::icon_button_ex(ui, icons::ARROW_SQUARE_OUT, t("Open to Side"), false, 20.0).clicked();
                        let mut job = egui::text::LayoutJob::default();
                        let normal = egui::TextFormat::simple(style::mono(style::DATA), p.text);
                        job.append(&format!("{}   ", item.line + 1), 0.0, egui::TextFormat::simple(style::mono(style::DATA), p.text_faint));
                        if !res.req.name.is_empty() && let Some((left, right)) = item.label.split_once(&res.req.name) {
                            job.append(left, 0.0, normal.clone());
                            job.append(&res.req.name, 0.0, egui::TextFormat::simple(style::mono_semibold(style::DATA), p.accent_text));
                            job.append(right, 0.0, normal);
                        } else { job.append(&item.label, 0.0, normal); }
                        let r = ui.add(egui::Label::new(job).truncate().sense(egui::Sense::click()));
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("{}:{}", if res.req.popup { "peek-usage" } else { "usage" }, item.line + 1), r.rect);
                        if split || r.clicked() {
                            jump = Some(Action::GotoLocation(item.path.clone(), item.line, item.col));
                            beside = split;
                        }
                        r.on_hover_ui(|ui| { ui.strong(t("Open in editor tab")); ui.monospace(&item.detail); });
                    });
                }
            });
        }
    });
    jump.map(|action| (action, beside))
}

impl App {
    pub(crate) fn navigation_current(&self, req: &Request) -> bool {
        self.lsp.navigation.seq == req.seq && self.active == Some(req.project)
            && self.editors.get(&req.project).and_then(|e| e.file()).is_some_and(|f| f.path == req.path && f.rev == req.revision)
    }

    fn changed_buffers(&self, project: ProjectId) -> HashMap<PathBuf, String> {
        self.editors.get(&project).into_iter().flat_map(|e| &e.files).filter(|f| f.dirty())
            .map(|f| (f.path.clone(), f.text.clone())).collect()
    }

    pub(crate) fn semantic_locations(&mut self, req: Request, mut ranges: Vec<(PathBuf, lt::Range)>, enc: Encoding) {
        let mut buffers = self.changed_buffers(req.project);
        let cancel = self.lsp.navigation.cancel.clone();
        self.lsp.navigation.pending = Some(background(self, move || {
            let mut limited = ranges.len() > 3000;
            let mut budget = 128usize << 20;
            ranges.truncate(3000);
            ranges.sort_by(|a, b| a.0.cmp(&b.0));
            let mut rows = Vec::new();
            for group in ranges.chunk_by(|a,b| a.0 == b.0) {
                if cancel.load(Ordering::Relaxed) || budget == 0 { limited = true; break; }
                let path = &group[0].0;
                let text = buffers.remove(path).or_else(|| String::from_utf8(limited_read(path, 4 << 20)?).ok()).unwrap_or_default();
                budget = budget.saturating_sub(text.len());
                let ix = LineIndex::new(&text);
                for (_, range) in group {
                    let line = range.start.line as usize;
                    let col = ix.char_index(&text, range.start, enc).saturating_sub(ix.line_start(line));
                    rows.push(line_item(path, &text, &ix, line, col));
                }
            }
            Results::new(req, rows, limited)
        }));
    }

    pub(crate) fn text_matches(&mut self, mut req: Request) {
        if !self.navigation_current(&req) { return; }
        if req.name.is_empty() { return self.toast(t("Place the cursor on a symbol.").into()); }
        let Some(root) = self.project(req.project).map(|p| p.path.clone()) else { return };
        req.kind = Kind::Text;
        let mut buffers = self.changed_buffers(req.project);
        let cancel = self.lsp.navigation.cancel.clone();
        self.lsp.navigation.pending = Some(background(self, move || {
            let files = crate::editor::project_files(&root, 20_000);
            let mut limited = files.len() == 20_000;
            let mut rows = Vec::new();
            let mut bytes = 0;
            let ident = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
            'files: for rel in files {
                if cancel.load(Ordering::Relaxed) || bytes > 128 << 20 { limited = true; break; }
                let path = root.join(rel);
                if !crate::paths::canonical(&path).starts_with(&root) { continue; }
                let Some(text) = buffers.remove(&path).or_else(|| {
                    let raw = limited_read(&path, 1 << 20)?;
                    bytes += raw.len();
                    String::from_utf8(raw).ok()
                }) else { continue };
                if text.contains('\0') || !text.contains(&req.name) { continue; }
                let ix = LineIndex::new(&text);
                for (n, line) in text.lines().enumerate() {
                    for (at, _) in line.match_indices(&req.name) {
                        if line[..at].chars().next_back().is_some_and(ident) || line[at + req.name.len()..].chars().next().is_some_and(ident) { continue; }
                        let col = line[..at].chars().count();
                        if req.popup && path == req.path && ix.line_start(n) + col == req.at { continue; }
                        rows.push(line_item(&path, &text, &ix, n, col));
                        if rows.len() == 1000 { limited = true; break 'files; }
                    }
                }
            }
            Results::new(req, rows, limited)
        }));
    }

    pub(crate) fn navigation_tick(&mut self) {
        if let Some((root, due)) = self.lsp.navigation.refresh.take() {
            if due > Instant::now() {
                self.ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
                self.lsp.navigation.refresh = Some((root, due));
            } else {
                self.lsp.refresh_annotations(&root);
                // A server can answer before its workspace index is ready. Retry only
                // the still-visible search, preserving the surface the user chose.
                let nav = &self.lsp.navigation;
                let retry = nav.peek.as_ref().or_else(|| self.active.and_then(|id| nav.results.get(&id)))
                    .filter(|res| res.req.kind == Kind::References && res.items.is_empty() && res.req.path.starts_with(&root)
                        && self.navigation_current(&res.req) && (res.req.popup || self.panel_tab(res.req.project) == Some(PanelTab::References)))
                    .map(|res| if res.req.popup { crate::lsp::IdeCmd::PeekReferencesAt(res.req.at) }
                        else { crate::lsp::IdeCmd::ReferencesAt(res.req.at) });
                if let Some(cmd) = retry {
                    self.ide_cmd(&self.ctx.clone(), cmd);
                }
            }
        }
        if let Some(rx) = &self.lsp.navigation.pending && let Ok(result) = rx.try_recv() {
            self.lsp.navigation.pending = None;
            if !self.navigation_current(&result.req) { return; }
            let req = &result.req;
            if req.kind == Kind::References && !result.limited
                && let Some(f) = self.editors.get(&req.project).and_then(|e| e.file())
                && let Some((start, end)) = crate::lsp::word_range(&f.text, req.at)
            {
                if let Some(count) = self.lsp.navigation.lenses.get_mut(&(f.path.clone(), f.rev, start)) {
                    *count = Some(result.items.len());
                }
                // The panel may still show an earlier answer for this declaration.
                if req.popup && let Some(panel) = self.lsp.navigation.results.get_mut(&req.project)
                    && matches!(panel.req.kind, Kind::References | Kind::Text) && panel.req.path == req.path
                    && panel.req.revision == req.revision && (start..=end).contains(&panel.req.at)
                {
                    panel.req.kind = Kind::References;
                    panel.items = result.items.clone();
                    panel.limited = false;
                }
            }
            if result.req.popup {
                self.lsp.navigation.peek = Some(result);
            } else {
                self.lsp.navigation.results.insert(result.req.project, result);
                if !matches!(self.dialog, Some(crate::app::Dialog::Delegate(_))) {
                    self.switch_panel(PanelTab::References, false);
                }
            }
        }
    }

    pub(crate) fn call_results(&mut self, key: &ServerKey, req: Request, branch: Vec<usize>, value: Value, enc: Encoding) {
        let limited = value.as_array().is_some_and(|a| a.len() > 3000);
        let nodes = call_nodes(value, req.kind == Kind::Incoming);
        let project = req.project;
        if branch.is_empty() {
            if !self.navigation_current(&req) { return; }
            let mut res = Results::new(req, Vec::new(), limited);
            res.calls = Some(CallTree { key: key.clone(), enc, nodes });
            self.lsp.navigation.results.insert(project, res);
            self.switch_panel(PanelTab::References, false);
        } else if let Some(res) = self.lsp.navigation.results.get_mut(&project).filter(|r| r.req.seq == req.seq)
            && let Some(tree) = &mut res.calls && let Some(node) = branch_mut(&mut tree.nodes, &branch)
        {
            node.loading = false;
            node.children = Some(nodes);
            res.limited |= limited;
        }
    }

    pub(super) fn references_panel(&mut self, ui: &mut Ui, project: ProjectId) {
        let Some(root) = self.project(project).map(|p| p.path.clone()) else { return };
        let mut jump = None;
        let mut beside = false;
        let p = style::pal(ui);
        let Some(res) = self.lsp.navigation.results.get(&project) else {
            ui.label(t("Use Find References on a symbol to list its usages here."));
            return;
        };
        let origin = self.editors.get(&project).and_then(|e| e.files.iter().find(|f| f.path == res.req.path));
        let declaration = origin.filter(|f| f.rev == res.req.revision && res.req.kind == Kind::References).and_then(|f| {
            let (_, ix) = f.index.as_ref().filter(|(rev, _)| *rev == f.rev)?;
            let line = ix.line_of(res.req.at);
            let (_, items) = self.lsp.outline.get(&f.path).filter(|(rev, _)| *rev == f.rev)?;
            let item = items.iter().find(|s| s.position.line as usize == line && s.name == res.req.name)?;
            let at = ix.char_index(&f.text, item.position, self.lsp.server_for(&f.path)?.enc);
            (at <= res.req.at && res.req.at <= at + item.name.chars().count()).then_some((line, at - ix.line_start(line)))
        });
        let Some(res) = self.lsp.navigation.results.get_mut(&project) else { return };
        if let Some(tree) = &mut res.calls {
            let mut action = None;
            let stale = origin.is_none_or(|f| f.rev != res.req.revision);
            egui::Frame::NONE.inner_margin(10).show(ui, |ui| {
                ui.strong(format!("{}  ·  {}", res.req.name, res.req.kind.label()));
                if stale { ui.colored_label(p.warn, t("Source changed. Repeat the search.")); }
                if res.limited { ui.weak(t("Partial results: search limit reached.")); }
                result_filters(ui, &mut res.query, &mut res.filter);
                if !filter_calls(&mut tree.nodes, &root, &res.query.to_lowercase(), res.filter) {
                    ui.weak(t("No calls found."));
                }
                ui.separator();
                egui::ScrollArea::vertical().id_salt(("calls", res.req.seq)).show(ui, |ui| {
                    ui.add_enabled_ui(!stale, |ui| call_rows(ui, &root, &mut tree.nodes, &mut Vec::new(), &mut Vec::new(), &mut action));
                });
            });
            let (key, enc, req) = (tree.key.clone(), tree.enc, res.req.clone());
            match action {
                Some(TreeAction::Expand(route, item)) => self.expand_calls(&key, req, route, item),
                Some(TreeAction::Jump(path, pos, split)) => {
                    if split && let Some(e) = self.editors.get_mut(&project) {
                        e.side_left = true;
                        e.side = e.file_mut().map(|f| { f.preview = false; f.path.clone() });
                    }
                    self.goto_range(&path, pos, enc, true);
                }
                None => {}
            }
            return;
        }
        egui::Frame::NONE.inner_margin(10).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(&res.req.name);
                ui.weak(format!("{} {}", res.items.len(), res.req.kind.label()));
            });
            if res.req.kind == Kind::Text { ui.colored_label(p.warn, t("Server unavailable. Names may refer to different symbols.")); }
            if let Some((line, col)) = declaration {
                let name = res.req.path.strip_prefix(&root).unwrap_or(&res.req.path).display().to_string();
                if ui.link(tf("Declaration: {}:{}", &[&name, &(line + 1).to_string()])).clicked() {
                    jump = Some(Action::GotoLocation(res.req.path.clone(), line, col));
                }
            }
            if origin.is_some_and(|f| f.rev != res.req.revision) {
                ui.colored_label(p.warn, t("Source changed. Repeat the search to refresh results."));
            }
            if let Some((action, split)) = reference_rows(ui, &root, res) {
                jump = Some(action);
                beside = split;
            }
        });
        if let Some(jump) = jump {
            self.remember_place();
            if beside && let Some(e) = self.editors.get_mut(&project) {
                e.side_left = true;
                e.side = e.file_mut().map(|f| { f.preview = false; f.path.clone() });
            }
            self.actions.push(jump);
        }
    }

    pub(super) fn peek_ui(&mut self, ctx: &egui::Context) {
        if self.overlay_open() { return; }
        let Some(mut result) = self.lsp.navigation.peek.take() else { return };
        if !self.navigation_current(&result.req) { return; }
        let mut open = !ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if result.req.kind != Kind::Peek {
            let Some(root) = self.project(result.req.project).map(|p| p.path.clone()) else { return };
            let mut chosen = None;
            let title = format!("{}   ·   {} ({})", result.req.name, result.req.kind.label(), result.items.len());
            let size = ctx.content_rect().size();
            let extent = egui::vec2(590.0, 320.0).min(size * 0.8);
            let mut pos = ctx.pointer_hover_pos().unwrap_or(ctx.content_rect().center());
            pos.x -= 30.0;
            pos.y += if pos.y + extent.y + 72.0 < ctx.content_rect().bottom() { 22.0 } else { -extent.y - 72.0 };
            let window = egui::Window::new(title).id(egui::Id::new("peek-references"))
                .open(&mut open).collapsible(false).default_pos(pos).default_size(extent)
                .show(ctx, |ui| {
                    if result.req.kind == Kind::Text {
                        ui.colored_label(style::pal(ui).warn, t("Server unavailable. Names may refer to different symbols."));
                    }
                    chosen = reference_rows(ui, &root, &mut result);
                });
            if let Some((action, split)) = chosen {
                self.remember_place();
                if let Some(e) = self.editors.get_mut(&result.req.project) && let Some(f) = e.file_mut() {
                    f.preview = false;
                    if split {
                        e.side = Some(f.path.clone());
                        e.side_left = true;
                    }
                }
                self.actions.push(action);
            } else if open && !window.is_some_and(|w| w.response.clicked_elsewhere()) {
                self.lsp.navigation.peek = Some(result);
            }
            return;
        }
        let mut jump = None;
        egui::Window::new(format!("{} / {}", result.req.kind.label(), result.req.name)).id(egui::Id::new("peek"))
            .open(&mut open).default_width(540.0).vscroll(true).show(ctx, |ui| {
                if result.items.is_empty() { ui.weak(t("No definition found.")); }
                for item in result.items.iter() {
                    let r = ui.link(format!("{}:{}", item.path.display(), item.line + 1));
                    #[cfg(debug_assertions)]
                    crate::devtest::record("peek-definition", r.rect);
                    if r.clicked() { jump = Some(Action::GotoLocation(item.path.clone(), item.line, item.col)); }
                    ui.monospace(&item.detail);
                }
            });
        if let Some(jump) = jump { self.remember_place(); self.actions.push(jump); }
        else if open { self.lsp.navigation.peek = Some(result); }
    }

    pub(super) fn impact_summary(&self, draft: &crate::app::EditorAskDraft, rev: u64, at: usize) -> Option<String> {
        let res = self.lsp.navigation.results.get(&draft.project)?;
        if res.req.path != draft.path || res.req.revision != rev || res.req.at != at
            || !matches!(res.req.kind, Kind::References | Kind::Text) { return None; }
        let root = &self.project(draft.project)?.path;
        let files: HashSet<_> = res.items.iter().map(|i| &i.path).collect();
        let tests = files.iter().filter(|p| is_test(p.strip_prefix(root).unwrap_or(p))).count();
        let errors = files.iter().filter_map(|path| self.lsp.diagnostics.get(*path)).flat_map(|(_, ds)| ds)
            .filter(|diag| diag.severity == Some(lt::DiagnosticSeverity::ERROR)).count();
        let mut summary = tf("{} · Matches {} · Files {} · Test files {} · Existing errors {}", &[
            res.req.kind.label(), &res.items.len().to_string(), &files.len().to_string(), &tests.to_string(), &errors.to_string()]);
        if res.limited { summary.push_str(t(" (partial results)")); }
        if res.req.kind == Kind::Text { summary.push_str(t(" (names may refer to different symbols)")); }
        for item in res.items.iter().take(24) {
            if let Ok(rel) = item.path.strip_prefix(root) {
                summary.push_str(&format!("\n{}:{}", rel.display(), item.line + 1));
            }
        }
        Some(summary)
    }

    pub(crate) fn ask_symbol(&mut self, question: &'static str) {
        let Some(pid) = self.active else { return };
        let Some(f) = self.editors.get(&pid).and_then(|e| e.file()) else { return };
        let line = f.caret.0.saturating_sub(1) as u32;
        let rev = f.rev;
        let range = self.lsp.outline.get(&f.path).filter(|(rev, _)| *rev == f.rev).and_then(|(_, syms)| {
            syms.iter().filter(|s| s.start <= line && s.end >= line && matches!(s.kind, lt::SymbolKind::FUNCTION
                | lt::SymbolKind::METHOD | lt::SymbolKind::CONSTRUCTOR | lt::SymbolKind::CLASS | lt::SymbolKind::STRUCT))
                .min_by_key(|s| s.end - s.start)
        });
        let snippet = range.filter(|_| f.selection.is_none()).and_then(|s| {
            let ix = LineIndex::new(&f.text);
            crate::editor::extract_selection(&f.text, (ix.line_start(s.start as usize), ix.line_start(s.end as usize + 1)))
        });
        let reference_in_context = self.lsp.navigation.results.get(&pid).is_some_and(|res| {
            f.selection.map_or_else(|| range.is_some_and(|s| s.name == res.req.name),
                |(a, b)| (a..b).contains(&res.req.at))
        });
        self.editor_ask = None;
        self.start_editor_ask_agent();
        if let Some(d) = &mut self.editor_ask {
            if let Some((start, end, text)) = snippet { d.start_line = start; d.end_line = end; d.snippet = text; }
            d.question = t(question).into();
            if let Some(res) = self.lsp.navigation.results.get(&pid)
                && res.req.path == d.path && res.req.revision == rev && !res.limited && res.req.kind == Kind::References
                && reference_in_context && !res.req.name.is_empty()
            {
                let files = res.items.iter().map(|i| i.path.as_path()).collect::<HashSet<_>>();
                let root = self.projects.iter().find(|p| p.id == pid).map(|p| p.path.as_path()).unwrap_or(Path::new(""));
                let tests = files.iter().filter(|p| is_test(p.strip_prefix(root).unwrap_or(p))).count();
                let errors = files.iter().filter_map(|path| self.lsp.diagnostics.get(*path)).flat_map(|(_, ds)| ds)
                    .filter(|diag| diag.severity == Some(lt::DiagnosticSeverity::ERROR)).count();
                d.question.push_str(&tf(" ({} references across {} files; {} test files; {} existing errors)",
                    &[&res.items.len().to_string(), &files.len().to_string(), &tests.to_string(), &errors.to_string()]));
                for item in res.items.iter().take(12) {
                    if let Ok(rel) = item.path.strip_prefix(root) {
                        d.question.push_str(&format!(" {}:{}", rel.display(), item.line + 1));
                    }
                }
            }
        }
    }

    pub(crate) fn split_editor(&mut self) {
        let Some(e) = self.editor_mut() else { return };
        if e.side.take().is_none() {
            e.side_left = false;
            e.side = e.files.iter().rev().find(|f| f.doc.is_none() && e.file().is_some_and(|here| here.path != f.path))
                .or_else(|| e.file()).map(|f| f.path.clone());
            for f in &mut e.files {
                if e.side.as_ref() == Some(&f.path) { f.preview = false; }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_click_distinguishes_definition_from_calls() {
        let path = Path::new("routes.go");
        let req = Navigation::default().begin(1, path.into(), 0, 5, "Route".into(), Kind::References, true);
        let name = lt::Position::new(0, 5);
        let range = lt::Range::new(name, lt::Position::new(0, 10));
        assert!(req.definition_here(name, path, &range));
        assert!(req.definition_here(name, path, &lt::Range::new(name, name)));
        assert!(!req.definition_here(name, Path::new("server.go"), &range));
        assert!(!req.definition_here(range.end, path, &range));
        let body = lt::Range::new(lt::Position::new(0, 0), lt::Position::new(3, 1));
        assert!(req.definition_here(name, path, &body));
        assert!(!req.definition_here(lt::Position::new(1, 8), path, &body));
    }

    #[test]
    fn recursive_branches_keep_opaque_server_data_and_direction() {
        let path = std::env::temp_dir().join("calls.rs");
        let item = serde_json::json!({"uri":tc_lsp::pos::uri(&path).as_str(),"name":"caller",
            "selectionRange":{"start":{"line":4,"character":6}},"data":{"id":97}});
        let incoming = serde_json::json!([{"from":item},{"from":item}]);
        let mut nodes = call_nodes(incoming.clone(), true);
        assert_eq!(nodes.len(), 1);
        assert!(call_nodes(incoming, false).is_empty());
        nodes[0].children = Some(call_nodes(serde_json::json!([{"to":item}]), false));
        assert_eq!(branch_mut(&mut nodes, &[0,0]).unwrap().item["data"]["id"], 97);
        assert!(branch_mut(&mut nodes, &[0,1]).is_none());
        nodes[0].open = true;
        let root = path.parent().unwrap();
        branch_mut(&mut nodes, &[0,0]).unwrap().path = root.join("tests/calls.rs");
        assert!(filter_calls(&mut nodes, root, "caller", 2));
        assert!(nodes[0].visible && branch_mut(&mut nodes, &[0,0]).unwrap().visible);
        assert!(!filter_calls(&mut nodes, root, "absent", 0));
    }
}
