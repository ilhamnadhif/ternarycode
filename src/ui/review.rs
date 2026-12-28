//! Reviewing what changed (FR-E4, E5): every file changed since the agent run started (a
//! snapshot taken when the agent appeared, outside the user's index) or since the last commit,
//! with the diff of the selected file.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, CornerRadius, Key, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use tc_git::{ChangeKind, FileChange, FileDiff, LineKind};

use super::{icons, kit, style};
use crate::actions::Action;
use crate::app::{App, AppMsg};
use crate::i18n::{t, tf};
use tc_core::{PaneId, ProjectId};

/// Which side of a diff an inline review comment is anchored to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffSide {
    Old,
    New,
}

/// One inline review comment attached to a specific file and line in Changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffComment {
    pub id: u64,
    pub path: String,
    pub side: DiffSide,
    pub line: u32,
    pub snippet: String,
    pub body: String,
}

/// Active inline comment composer state in Changes.
#[derive(Clone, Debug)]
pub struct DiffDraft {
    pub editing: Option<u64>,
    pub path: String,
    pub side: DiffSide,
    pub line: u32,
    pub snippet: String,
    pub text: String,
    pub focus: bool,
}

/// Formats pending inline review comments into a structured prompt ready to send to an agent.
pub fn format_diff_comments_prompt(comments: &[DiffComment]) -> String {
    let mut out = String::from("Please address these code review comments:\n");
    for (i, c) in comments.iter().enumerate() {
        let side = if c.side == DiffSide::Old { " (removed line)" } else { "" };
        out.push_str(&format!("\n{}. `{}:{}`{}\n", i + 1, c.path, c.line, side));
        let snippet = c.snippet.trim();
        if !snippet.is_empty() {
            out.push_str(&format!("   > `{}`\n", snippet.replace('`', "'")));
        }
        for line in c.body.trim().lines() {
            out.push_str(&format!("   {line}\n"));
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    /// Since the agent run in this pane started.
    Run,
    /// Since the last commit.
    Head,
    /// A worktree: since its branch left its base (its commits and what is not committed).
    Branch,
}

/// A worktree's branch beside its base, for Review: its commits, which of them last changed each
/// file, and the files not committed yet.
#[derive(Clone, Debug, Default)]
pub struct BranchView {
    pub branch: String,
    pub base: String,
    pub ahead: usize,
    pub behind: usize,
    pub commits: Vec<tc_git::worktree::Commit>,
    pub by_file: HashMap<String, String>,
    pub uncommitted: HashSet<String>,
    /// The commit it branched at (short id).
    pub fork: String,
}

pub struct Review {
    needs_git: bool,
    /// The project reviewed (Review follows the project in view).
    pub project: ProjectId,
    /// The pane whose agent run and per-turn checkpoints are shown in `Base::Run`.
    pub pane: Option<PaneId>,
    /// Selected per-turn checkpoint id when viewing a single turn in `Base::Run` (`None` = whole run).
    pub checkpoint: Option<u64>,
    pub root: PathBuf,
    pub base: Base,
    /// Agent label and when its run started (for `Base::Run`).
    pub run: Option<(String, Instant, String)>,
    /// A worktree's branch and base (for `Base::Branch`), and what Review found about them.
    pub worktree: Option<(String, String)>,
    pub branch: Option<BranchView>,
    pub loading: bool,
    pub from: Option<String>,
    pub to: Option<String>,
    pub files: Vec<FileChange>,
    pub selected: usize,
    pub diff: Option<std::sync::Arc<FileDiff>>,
    /// Why the changes could not be listed.
    pub error: Option<String>,
    /// Why the selected file's diff could not be made (the list stays).
    pub diff_error: Option<String>,
    /// A file to select once the changes are listed (the Files column's Changes).
    pub want: Option<PathBuf>,
    /// Which load and which diff the answers must belong to (an older, slower one is dropped).
    load: u64,
    diff_load: u64,
    /// Kept false (Changes always lives inside the docked Code stage; never duplicates as a modal overlay).
    pub expanded: bool,
    /// How many files each base has, shown beside its name.
    pub counts: Vec<(Base, usize)>,
    /// Opened for the agent's run, which changed nothing: the changes since the last commit are
    /// shown instead.
    pub fell_back: bool,
    /// Folders new as a whole (git status lists them as one line), with how many files each
    /// has; each file's folder among them; the folders folded away.
    pub new_dirs: Vec<(String, usize)>,
    pub dir_of: Vec<Option<usize>>,
    pub folded: HashSet<usize>,
    reviewed: HashSet<usize>,
    /// Files that differ from the last commit: the ones the commit box can take.
    pub uncommitted: HashSet<String>,
    /// The last commit's short id ("Since last commit · HEAD 1a2b3c4").
    pub head_short: Option<String>,
}

/// Numbers review work, so late answers of earlier work are told apart.
static WORK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_work() -> u64 {
    WORK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Results of review work done off the UI thread.
pub enum ReviewMsg {
    NoRepository(u64),
    Loaded {
        load: u64,
        root: PathBuf,
        from: String,
        to: String,
        files: Result<Vec<FileChange>, String>,
        branch: Option<Box<BranchView>>,
        /// The base shown (the agent's run may have fallen back to the last commit).
        base: Base,
        counts: Vec<(Base, usize)>,
        fell_back: bool,
        uncommitted: Vec<String>,
        head_short: Option<String>,
    },
    Diff(u64, usize, Result<FileDiff, String>),
}

impl App {
    /// Keeps `self.review` synced with the active project: follows automatically when switching
    /// projects while the Changes right rail is open, or reloads when returning to a project
    /// whose right rail / Center Stage Diff tab wants Changes.
    pub fn review_follow(&mut self) {
        let Some(pid) = self.active else {
            self.review = None;
            return;
        };
        if self.review.as_ref().is_some_and(|r| r.project == pid) {
            return;
        }
        let prev_rail_changes = self
            .review
            .as_ref()
            .and_then(|r| self.project(r.project))
            .is_some_and(|p| p.panel.rail == Some(crate::project::RightRail::Changes));
        if prev_rail_changes {
            self.review_filter.clear();
            self.review_hunk = 0;
            self.open_review(None);
            return;
        }
        let wants = self.project(pid).is_some_and(|p| {
            p.panel.rail == Some(crate::project::RightRail::Changes)
                || p.stage_view == crate::project::StageView::ChangesDiff
        });
        if !wants {
            self.review = None;
            return;
        }
        self.review_filter.clear();
        self.review_hunk = 0;
        let keep_rail = self.project(pid).and_then(|p| p.panel.rail);
        let keep_stage = self.project(pid).map(|p| p.stage_view.clone());
        self.open_review(None);
        if let Some(p) = self.project_mut(pid) {
            p.panel.rail = keep_rail;
            if let Some(sv) = keep_stage {
                p.stage_view = sv;
            }
        }
    }

    /// Opens the review for the current pane: its agent run when there is a snapshot, else
    /// changes since the last commit.
    /// Review of the active project, in the Code drawer (over the panes from the Grid).
    /// `base`: what to compare with; `None` chooses: a worktree since it branched, else since
    /// the last commit (the count "N changed" shows).
    pub fn open_review(&mut self, base: Option<Base>) {
        self.open_review_with(base, false);
    }

    /// As [`App::open_review`]; `from_agent`: opened from an agent's finished run, whose changes
    /// are shown when it made some (else the changes since the last commit, with a note).
    pub fn open_review_with(&mut self, base: Option<Base>, from_agent: bool) {
        self.open_review_inner(base, from_agent, None);
    }

    /// Opens `Base::Run` focused on a specific per-turn checkpoint (`None` = entire agent run).
    pub fn open_review_checkpoint(&mut self, checkpoint: Option<u64>) {
        self.open_review_inner(Some(Base::Run), false, checkpoint);
    }

    fn open_review_inner(&mut self, base: Option<Base>, from_agent: bool, checkpoint: Option<u64>) {
        let Some(project) = self.active_project() else { return };
        let (folder, project_id) = (project.path.clone(), project.id);
        let pane = self.current_pane();
        let pane_ref = pane.and_then(|id| self.panes.get(&id));
        let run = pane_ref.and_then(|p| {
            p.run_snapshot
                .as_ref()
                .map(|(tree, at, agent)| (agent.label().to_string(), *at, tree.clone()))
                .or_else(|| {
                    p.checkpoints
                        .first()
                        .map(|c| (c.agent.label().to_string(), c.at, c.before_tree.clone()))
                })
        });
        let cp_trees = checkpoint.and_then(|cid| {
            pane_ref
                .and_then(|p| p.checkpoints.iter().find(|c| c.id == cid))
                .map(|c| (c.before_tree.clone(), c.after_tree.clone()))
        });
        let effective_cp = cp_trees.as_ref().and(checkpoint);
        let worktree = project.worktree.as_ref().map(|w| (w.branch.clone(), w.base.clone()));
        self.exit_zen_mode();
        if self.view != tc_core::model::View::Focus {
            self.show_focus();
        }
        // Dock Changes navigator in the slim right rail and show the full-width Diff tab in Center Stage.
        if self.review.as_ref().is_none_or(|r| r.project != project_id) {
            self.review_filter.clear();
            self.review_hunk = 0;
        }
        self.drawer_maximized = false;
        if let Some(p) = self.project_mut(project_id) {
            p.panel.rail = Some(crate::project::RightRail::Changes);
            p.open_stage_tool(crate::project::StageTool::ChangesDiff);
        }
        let load = next_work();
        self.review_close = false;
        self.review = Some(Review {
            needs_git: false,
            project: project_id,
            pane,
            checkpoint: effective_cp,
            load,
            diff_load: 0,
            root: folder.clone(),
            base: base.unwrap_or(Base::Head),
            run: run.clone(),
            worktree: worktree.clone(),
            branch: None,
            loading: true,
            from: None,
            to: None,
            files: Vec::new(),
            selected: 0,
            diff: None,
            error: None,
            diff_error: None,
            want: None,
            expanded: false,
            counts: Vec::new(),
            fell_back: false,
            new_dirs: Vec::new(),
            dir_of: Vec::new(),
            folded: HashSet::new(),
            reviewed: HashSet::new(),
            uncommitted: HashSet::new(),
            head_short: None,
        });
        let tx = self.app_tx.clone();
        let run_tree = run.map(|(_, _, tree)| tree);
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            // Even finding the repository runs git: not on the UI thread.
            let Some(root) = tc_git::repo_root(&folder) else {
                let _ = tx.send(AppMsg::Review(ReviewMsg::NoRepository(load)));
                ctx.request_repaint();
                return;
            };
            let head_short = tc_git::worktree::commit_line(&root, "HEAD").map(|(short, _)| short);
            let result = (|| {
                let root = &root;
                let (head, now) = tc_git::worktree_vs_head(root)?;
                let head_tree = match &head {
                    Some(h) => h.clone(),
                    None => tc_git::empty_tree(root)?,
                };
                // Every base it can be compared with, counted: each is shown with its number.
                let head_files = tc_git::changes(root, &head_tree, &now)?;
                let uncommitted: Vec<String> = head_files.iter().map(|c| c.path.clone()).collect();
                let run_files = match &run_tree {
                    Some(tree) => Some(tc_git::changes(root, tree, &now)?),
                    None => None,
                };
                let mut branch = None;
                let mut fork = None;
                if let Some((wt_branch, wt_base)) = worktree.clone()
                    && let Ok(fork_commit) = tc_git::worktree::merge_base(root, &wt_base, "HEAD")
                    && let Ok(tree) = tc_git::worktree::tree_of(root, &fork_commit)
                    && let Ok(files) = tc_git::changes(root, &tree, &now)
                {
                    let (ahead, behind) = tc_git::worktree::ahead_behind(root, &wt_base, "HEAD").unwrap_or((0, 0));
                    let (fork_short, _) = tc_git::worktree::commit_line(root, &fork_commit).unwrap_or_default();
                    branch = Some(BranchView {
                        fork: fork_short,
                        branch: wt_branch,
                        base: wt_base.clone(),
                        ahead,
                        behind,
                        commits: tc_git::worktree::commits(root, &fork_commit, "HEAD").unwrap_or_default(),
                        by_file: tc_git::worktree::last_commit_by_file(root, &fork_commit, "HEAD").unwrap_or_default(),
                        uncommitted: head_files.iter().map(|c| c.path.clone()).collect(),
                    });
                    fork = Some((tree, files));
                }
                let mut counts = Vec::new();
                if let Some(f) = &run_files {
                    counts.push((Base::Run, f.len()));
                }
                if let Some((_, f)) = &fork {
                    counts.push((Base::Branch, f.len()));
                }
                counts.push((Base::Head, head_files.len()));
                // What is shown: what was asked; else a worktree since it branched; an agent's
                // run when it changed something; else since the last commit.
                let mut fell_back = false;
                let chosen = match base {
                    Some(b) => b,
                    None if fork.is_some() => Base::Branch,
                    None if from_agent && run_files.is_some() => {
                        if run_files.as_ref().is_some_and(|f| f.is_empty()) && !head_files.is_empty() {
                            fell_back = true;
                            Base::Head
                        } else {
                            Base::Run
                        }
                    }
                    None => Base::Head,
                };
                let (from, to, files) = match chosen {
                    Base::Run => {
                        if let Some((cp_from, cp_to)) = cp_trees {
                            let files = tc_git::changes(root, &cp_from, &cp_to)?;
                            (cp_from, cp_to, files)
                        } else {
                            match (run_tree, run_files) {
                                (Some(tree), Some(files)) => (tree, now.clone(), files),
                                _ => return Err(crate::i18n::t("No snapshot of this run.").to_string()),
                            }
                        }
                    }
                    Base::Branch => match fork {
                        Some((tree, files)) => (tree, now.clone(), files),
                        None => (head_tree.clone(), now.clone(), head_files),
                    },
                    Base::Head => (head_tree.clone(), now.clone(), head_files),
                };
                let chosen = if chosen == Base::Branch && branch.is_none() { Base::Head } else { chosen };
                Ok::<_, String>((from, to, files, branch, chosen, counts, fell_back, uncommitted))
            })();
            let msg = match result {
                Ok((from, to, files, branch, base, counts, fell_back, uncommitted)) => {
                    ReviewMsg::Loaded { load, root, from, to, files: Ok(files), branch: branch.map(Box::new), base, counts, fell_back, uncommitted, head_short }
                }
                Err(e) => ReviewMsg::Loaded {
                    load,
                    root,
                    from: String::new(),
                    to: String::new(),
                    files: Err(e),
                    branch: None,
                    base: base.unwrap_or(Base::Head),
                    counts: Vec::new(),
                    fell_back: false,
                    uncommitted: Vec::new(),
                    head_short: None,
                },
            };
            let _ = tx.send(AppMsg::Review(msg));
            ctx.request_repaint();
        });
    }

    /// Review always runs docked inside the Code stage (no duplicate full-screen overlay).
    pub fn review_full(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.expanded)
    }

    pub fn on_review_msg(&mut self, msg: ReviewMsg) {
        let Some(r) = self.review.as_mut() else { return };
        match msg {
            ReviewMsg::NoRepository(load) => {
                if load == r.load {
                    r.loading = false;
                    r.needs_git = true;
                }
            }
            ReviewMsg::Loaded { load, root, from, to, files, branch, base, counts, fell_back, uncommitted, head_short } => {
                if load != r.load {
                    return;
                }
                let project_id = r.project;
                r.loading = false;
                r.head_short = head_short;
                if r.checkpoint.is_none() { r.uncommitted.extend(uncommitted); }
                r.root = root;
                r.branch = branch.map(|b| *b);
                r.base = base;
                r.counts = counts;
                r.fell_back = fell_back;
                match files {
                    Ok(f) => {
                        r.reviewed.clear();
                        r.files = f;
                        r.from = Some(from);
                        r.to = Some(to);
                        // The file asked for (from the Files column), else the first.
                        let want = r.want.take();
                        let root = r.root.clone();
                        r.selected = want
                            .and_then(|w| r.files.iter().position(|f| root.join(&f.path) == w || std::path::Path::new(&f.path) == w))
                            .unwrap_or(0);
                        let first = r.selected;
                        let has_files = !r.files.is_empty();
                        // Folders git status lists as new as a whole: their files are folded under them.
                        let new_folders: Vec<PathBuf> = self
                            .project(project_id)
                            .and_then(|p| p.git.as_ref())
                            .map(|g| {
                                g.changes
                                    .iter()
                                    .filter(|(path, c)| **c == crate::project::Change::Untracked && path.is_dir())
                                    .map(|(path, _)| path.clone())
                                    .collect()
                            })
                            .unwrap_or_default();
                        if let Some(r) = self.review.as_mut() {
                            group_new_folders(r, &new_folders);
                        }
                        if has_files {
                            self.load_review_diff(first);
                        }
                    }
                    Err(e) => r.error = Some(e),
                }
            }
            ReviewMsg::Diff(load, i, d) => {
                if r.selected == i && r.diff_load == load {
                    match d {
                        Ok(d) => r.diff = Some(std::sync::Arc::new(d)),
                        Err(e) => r.diff_error = Some(e),
                    }
                }
            }
        }
    }

    fn load_review_diff(&mut self, i: usize) {
        let Some(r) = self.review.as_mut() else { return };
        let (Some(from), Some(to), Some(file)) = (r.from.clone(), r.to.clone(), r.files.get(i).cloned()) else {
            return;
        };
        r.selected = i;
        r.diff = None;
        r.diff_error = None;
        let load = next_work();
        r.diff_load = load;
        let root = r.root.clone();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let d = tc_git::file_diff(&root, &from, &to, &file.path, file.old_path.as_deref());
            let _ = tx.send(AppMsg::Review(ReviewMsg::Diff(load, i, d)));
            ctx.request_repaint();
        });
    }


    /// The bases Review can show, in order (⇥ goes round them): long and short names, count.
    fn review_bases(&self) -> Vec<(Base, String, String, Option<usize>)> {
        let Some(r) = self.review.as_ref() else { return Vec::new() };
        let count = |b: Base| r.counts.iter().find(|(x, _)| *x == b).map(|(_, n)| *n);
        // Since the last commit counts as "N changed" does (git status: a new folder is one).
        let head = self.project(r.project).and_then(|p| p.git.as_ref()).map(|g| g.changes.len()).or(count(Base::Head));
        let (title, label) = if !r.loading && r.head_short.is_none() {
            (t("First commit"), t("First commit"))
        } else {
            (t("Since last commit"), t("Last commit"))
        };
        let mut out = vec![(Base::Head, title.to_string(), label.to_string(), head)];
        if let Some((_, base)) = &r.worktree {
            out.push((Base::Branch, tf("Since branched from {}", &[base]), base.clone(), count(Base::Branch)));
        }
        if let Some((agent, at, _)) = &r.run {
            let long = if r.worktree.is_some() {
                tf("Since {} started", &[agent])
            } else {
                tf("Since {} started · {}", &[agent, &super::status::age(*at)])
            };
            out.push((Base::Run, long, agent.clone(), count(Base::Run)));
        }
        out
    }

    /// The bases as Changes shows them, in its order (this run, the branch, the last commit):
    /// what each is, a line under it, and how many files.
    fn review_since(&self) -> Vec<Since> {
        let Some(r) = self.review.as_ref() else { return Vec::new() };
        let cp_count = r
            .pane
            .and_then(|id| self.panes.get(&id))
            .map_or(0, |p| p.checkpoints.len());
        let bases = self.review_bases();
        [Base::Run, Base::Branch, Base::Head]
            .iter()
            .filter_map(|b| bases.iter().find(|x| x.0 == *b))
            .map(|(b, long, short, count)| {
                let (title, sub, label) = match b {
                    Base::Run => {
                        let age = r.run.as_ref().map(|(_, at, _)| tf("{} ago", &[&super::status::age(*at)])).unwrap_or_default();
                        let sub = if cp_count > 0 {
                            let turns = crate::i18n::count(cp_count, t("1 turn"), t("{} turns"));
                            if age.is_empty() { turns } else { format!("{turns} · {age}") }
                        } else {
                            age
                        };
                        (tf("Since {} started", &[short]), sub, t("This run").to_string())
                    }
                    Base::Branch => (
                        tf("Since branched from {}", &[short]),
                        r.branch.as_ref().map(|v| crate::i18n::count(v.commits.len(), t("1 commit"), t("{} commits"))).unwrap_or_default(),
                        t("Branch").to_string(),
                    ),
                    Base::Head => (
                        long.clone(),
                        r.head_short.as_ref().map(|s| format!("HEAD {s}")).unwrap_or_default(),
                        short.clone(),
                    ),
                };
                Since { base: *b, title, sub, label, tip: long.clone(), count: *count }
            })
            .collect()
    }

    fn review_git_setup(&mut self, ui: &mut Ui, pid: ProjectId) {
        let Some(project) = self.project(pid) else { return };
        let (title, help, label, action) = if project.missing || project.worktree.is_some() || project.git.is_some() {
            (t("Repository unavailable"), t("Check the project folder and Git installation."), t("Refresh"), Action::Review)
        } else if crate::project::can_init_git(&project.path) {
            (t("Start tracking changes"), t("Initialize Git here, then make your first commit to use worktrees."),
                t("Initialize Git…"), Action::InitGit(pid))
        } else {
            (t("Choose a project folder"), t("Open a specific project to track its changes without including personal files."),
                t("Add project…"), Action::AddProject)
        };
        let Some(button) = kit::empty_state_at(ui, ui.max_rect(), icons::GIT_BRANCH, title, help, Some((None, label, None))) else { return };
        #[cfg(debug_assertions)]
        crate::devtest::record("review-git-setup", button.rect);
        if button.clicked() {
            if matches!(action, Action::Review) { self.open_review(None); }
            else { self.actions.push(action); }
        }
    }

    /// Changes, in the code panel: what the changes are counted since, the files (each in or out
    /// of the commit), the selected file's diff, and the composer that ships them. It lays itself
    /// out for the panel's width: stacked in the panel beside the terminals, and once the panel
    /// is expanded ([`WIDE_W`] and wider) the files in a column at the left, the diff beside them.
    /// j / k change file, n / p hunk, ↵ opens it in the editor, space puts it in or out of the
    /// commit, ⇥ switches the base, Esc returns to the terminal.
    /// Slim Changes navigator inside the far-right rail: base selector, conflict resolver banner,
    /// changed file list (clicking any file opens/focuses the full-width Diff tab in Center Stage),
    /// and the Commit / Ship composer at the bottom.
    pub fn review_navigator(&mut self, ui: &mut Ui) {
        let body = ui.max_rect();
        let Some(r) = self.review.as_ref() else { return };
        let pid = r.project;
        let p = style::pal(ui);
        if r.needs_git {
            if self.project(pid).is_some_and(|p| p.stage_view == crate::project::StageView::ChangesDiff) {
                centered(ui, body, t("No repository connected"), p.text_faint);
            } else {
                self.review_git_setup(ui, pid);
            }
            return;
        }
        let who = r.run.as_ref().map(|(agent, _, _)| agent.clone());
        let base = r.base;
        let branch = r.branch.clone();
        let bases = self.review_bases();
        let since = self.review_since();
        let nfiles = r.files.len();
        let has_box = r.to.is_some() && r.checkpoint.is_none();
        let fell_back = r.fell_back;
        let loading = r.loading;
        let error_msg = r.error.clone();
        let (adds, dels): (u32, u32) = r.files.iter().fold((0, 0), |(a, d), f| (a + f.additions.unwrap_or(0), d + f.deletions.unwrap_or(0)));
        let mut asks = Asks::default();

        // Keyboard navigation once the Changes rail has been clicked.
        let keys_id = egui::Id::new("review-keys");
        let resp = ui.interact(body, keys_id, Sense::click());
        let filter_area = ui.data(|d| d.get_temp::<Rect>(egui::Id::new("review-filter-rect"))).unwrap_or(Rect::NOTHING);
        let ship_area = ui.data(|d| d.get_temp::<Rect>(egui::Id::new("ship-box-rect"))).unwrap_or(Rect::NOTHING);
        let pressed_here = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|pos| {
                    body.contains(pos) && !filter_area.contains(pos) && !ship_area.contains(pos)
                })
        });
        if resp.clicked() || pressed_here {
            ui.memory_mut(|m| m.request_focus(keys_id));
        }
        let has_keys = ui.memory(|m| m.has_focus(keys_id));
        if has_keys {
            ui.memory_mut(|m| m.set_focus_lock_filter(keys_id, egui::EventFilter { escape: true, tab: true, ..Default::default() }));
        }
        let filter_id = egui::Id::new("review-filter");
        let filter_focused = ui.ctx().memory(|m| m.focused().is_some_and(|f| f == filter_id));
        let ship_typing = ui.ctx().memory(|m| m.focused().is_some_and(|f| f == App::ship_message_id(pid) || f == egui::Id::new(("ship-branch", pid))));
        let focused = !self.overlay_open() && !self.updater.dialog_open && has_keys && !ship_typing;
        let to_terminal = asks.navigate(ui, r, &self.review_filter, &bases, focused);
        let close = std::mem::take(&mut self.review_close);
        if let Some(b) = self.review_switch.take() {
            asks.switch = Some(b);
        }

        let margin = 8.0;
        let mut top = body.top() + 8.0;
        if since.len() > 1 {
            let (picked, bottom) = since_well(ui, pos2(body.left() + margin, top), (body.width() - margin * 2.0).max(80.0), &since, base, &p);
            if picked.is_some() {
                asks.switch = picked;
            }
            top = bottom + 8.0;
        } else if let Some(only) = since.first() {
            // Single base: compact 1-line summary header with +adds −dels to maximize file list room.
            let row = Rect::from_min_size(pos2(body.left() + margin + 2.0, top), vec2((body.width() - (margin + 2.0) * 2.0).max(40.0), 22.0));
            #[cfg(debug_assertions)]
            crate::devtest::record(format!("review-base:{:?}", only.base), row);
            let painter = ui.painter();
            let cy = row.center().y;
            let mut right = row.right();
            if !loading && nfiles > 0 {
                let mut job = egui::text::LayoutJob::default();
                job.append(&format!("+{adds}"), 0.0, egui::TextFormat::simple(style::mono(style::DATA), p.ok));
                job.append(&format!("−{dels}"), 5.0, egui::TextFormat::simple(style::mono(style::DATA), p.err));
                let g = painter.layout_job(job);
                right -= g.size().x;
                painter.galley(pos2(right, cy - g.size().y / 2.0), g, p.text_faint);
                right -= 8.0;
            }
            let mut tj = egui::text::LayoutJob::simple_singleline(only.title.clone(), style::medium(style::SMALL), p.text_muted);
            tj.wrap = egui::text::TextWrapping::truncate_at_width((right - row.left()).max(20.0));
            let tg = painter.layout_job(tj);
            painter.galley(pos2(row.left(), cy - tg.size().y / 2.0), tg, p.text_muted);
            top = row.bottom() + 6.0;
        }

        if base == Base::Branch
            && let Some(b) = &branch
        {
            top = branch_summary(ui, body, top + 2.0, b, &p);
        }
        top = self.review_checkpoint_strip(ui, body, top + 2.0, margin, &mut asks);

        // Prominent 1-click AI Merge Conflict Resolver banner whenever unresolved conflicts exist.
        let (conflict_count, resolving_conflicts) = {
            let ship_s = self.ship.get(&pid);
            let cnt = ship_s.and_then(|s| s.facts.as_ref()).map_or(0, |f| f.conflicts.len());
            let busy = ship_s.is_some_and(|s| s.resolving_conflicts);
            (cnt, busy)
        };
        if conflict_count > 0 {
            let dark = ui.visuals().dark_mode;
            let banner_area = Rect::from_min_max(pos2(body.left() + margin, top + 2.0), pos2(body.right() - margin, body.bottom()));
            let mut resolve_clicked = false;
            let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(banner_area), |ui| {
                egui::Frame::new()
                    .fill(style::tint(p.err, dark))
                    .stroke(Stroke::new(1.0, p.err))
                    .corner_radius(CornerRadius::same(style::RADIUS))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((banner_area.width() - 20.0).max(120.0));
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                                kit::icon(ui, icons::WARNING, 14.0, p.err);
                                ui.label(
                                    RichText::new(tf(
                                        "Merge conflicts in {}",
                                        &[&crate::i18n::count(conflict_count, t("1 file"), t("{} files"))],
                                    ))
                                    .font(style::semibold(style::SMALL))
                                    .color(p.text),
                                );
                                let lbl = if resolving_conflicts { t("Reading conflicts…") } else { t("Resolve with Agent") };
                                let btn = kit::button_ex(ui, kit::Kind::Primary, Some(icons::WRENCH), lbl, true);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("review-resolve-conflicts", btn.rect);
                                if btn.clicked() && !resolving_conflicts {
                                    resolve_clicked = true;
                                }
                            });
                        });
                    });
            });
            top = resp.response.rect.bottom() + 6.0;
            if resolve_clicked {
                self.ship_resolve_conflicts(pid);
            }
        }

        // Filter changed files input.
        let mut filter = self.review_filter.clone();
        if nfiles > 0 || !filter.is_empty() || filter_focused {
            let filter_rect = Rect::from_min_size(pos2(body.left() + margin, top), vec2((body.width() - margin * 2.0).max(40.0), 28.0));
            let fresp = ui
                .scope_builder(egui::UiBuilder::new().max_rect(filter_rect), |ui| {
                    kit::filter_field(ui, filter_id, &mut filter, Some(icons::FUNNEL), t("Filter changed files"), filter_rect.width())
                })
                .inner;
            if fresp.has_focus() {
                ui.memory_mut(|m| m.set_focus_lock_filter(filter_id, egui::EventFilter { escape: true, ..Default::default() }));
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                    if !filter.is_empty() {
                        filter.clear();
                    } else {
                        ui.memory_mut(|m| m.request_focus(keys_id));
                    }
                }
            }
            self.review_filter = filter.clone();
            top = filter_rect.bottom() + 6.0;
            ui.data_mut(|d| d.insert_temp(egui::Id::new("review-filter-rect"), filter_rect));
        } else {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("review-filter-rect"), Rect::NOTHING));
        }

        // Bottom: worktree actions + Commit/Ship composer.
        let mut foot_top = body.bottom();
        if base == Base::Branch && branch.is_some() {
            foot_top = self.review_branch_actions(ui, body, branch.as_ref()).top();
        }
        if has_box {
            let limit = (top + 2.0 * (FILE_ROW_H + 1.0)).min(foot_top);
            foot_top = self.ship_box(ui, Rect::from_min_max(pos2(body.left(), limit), pos2(body.right(), foot_top)));
        }
        if fell_back {
            let text = tf("{} changed nothing since it started: these are the changes since the last commit.", &[who.as_deref().unwrap_or("")]);
            let g = ui.painter().layout(text, egui::FontId::proportional(style::SMALL), p.text_faint, (body.width() - 24.0).max(60.0));
            let note_top = foot_top - g.size().y - 16.0;
            if note_top > top + 36.0 {
                ui.painter().hline(body.x_range(), note_top + 0.5, Stroke::new(1.0, p.border));
                ui.painter().galley(pos2(body.left() + 12.0, note_top + 8.0), g, p.text_faint);
                foot_top = note_top;
            }
        }

        let list = Rect::from_min_max(pos2(body.left() + margin, top), pos2(body.right() - margin, foot_top.max(top)));
        if loading {
            centered(ui, list, t("Looking at the working tree…"), p.text_muted);
        } else if let Some(err) = error_msg {
            centered(ui, list, &err, p.err);
        } else if nfiles == 0 {
            let msg = match base {
                Base::Run => t("No files changed in this run yet"),
                Base::Head if self.review.as_ref().is_some_and(|r| r.head_short.is_none()) => t("No files to commit yet"),
                Base::Head => t("No changes since the last commit"),
                Base::Branch => t("Nothing changed on this branch"),
            };
            centered(ui, list, msg, p.text_faint);
        } else {
            self.review_file_rows(ui, list, &filter, has_box, &mut asks);
        }

        let focus_diff = asks.select.is_some();
        self.apply_review_asks(ui, keys_id, asks, to_terminal, close, false);
        if focus_diff && let Some(proj) = self.project_mut(pid) {
            proj.open_stage_tool(crate::project::StageTool::ChangesDiff);
        }
    }

    /// Full-width Changes diff viewer rendered directly inside the unified Center Stage.
    pub fn review_stage_diff(&mut self, ui: &mut Ui, pid: ProjectId) {
        let body = ui.max_rect();
        let p = style::pal(ui);
        if self.review.as_ref().is_none_or(|r| r.project != pid) {
            centered(ui, body, t("Looking at the working tree…"), p.text_muted);
            return;
        }
        let Some(r) = self.review.as_ref() else { return };
        if r.needs_git { return self.review_git_setup(ui, pid); }
        let wide = body.width() >= 640.0;
        let who = r.run.as_ref().map(|(agent, _, _)| agent.clone());
        let run_age = r.run.as_ref().map(|(_, at, _)| super::status::age(*at));
        let base = r.base;
        let bases = self.review_bases();
        let head_count = bases.iter().find(|(b, ..)| *b == Base::Head).and_then(|(.., n)| *n).unwrap_or(0);
        let has_box = r.to.is_some() && r.checkpoint.is_none();
        let mut asks = Asks::default();

        // Keyboard shortcuts when the Center Stage Diff tab is focused (n/p hunk, j/k file, Enter open).
        let keys_id = egui::Id::new("review-stage-keys");
        let comment_area = ui.data(|d| d.get_temp::<Rect>(egui::Id::new("review-comment-rect"))).unwrap_or(Rect::NOTHING);
        let comment_typing = ui.ctx().memory(|m| m.focused().is_some_and(|f| f == egui::Id::new("review-comment-edit")));
        let pressed_here = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|pos| body.contains(pos) && !comment_area.contains(pos))
        });
        if pressed_here {
            ui.memory_mut(|m| m.request_focus(keys_id));
        }
        let has_keys = ui.memory(|m| m.has_focus(keys_id));
        if has_keys {
            ui.memory_mut(|m| m.set_focus_lock_filter(keys_id, egui::EventFilter { escape: true, tab: true, ..Default::default() }));
        }
        let focused = !self.overlay_open() && !self.updater.dialog_open && has_keys && !comment_typing;
        let to_terminal = asks.navigate(ui, r, &self.review_filter, &bases, focused);
        let mut show_head = false;
        if r.loading {
            centered(ui, body, t("Looking at the working tree…"), p.text_muted);
        } else if let Some(e) = &r.error {
            centered(ui, body, e, p.err);
        } else if r.files.is_empty() {
            match base {
                Base::Run => {
                    let title = tf("{} hasn’t changed any files yet", &[who.as_deref().unwrap_or("")]);
                    let age = run_age.as_deref().unwrap_or("");
                    let sub = if head_count > 0 {
                        tf("It started {} ago; its work so far is in the terminal. {} changed since the last commit.", &[age, &crate::i18n::count(head_count, t("1 file"), t("{} files"))])
                    } else {
                        tf("It started {} ago; its work so far is in the terminal.", &[age])
                    };
                    let button = (head_count > 0).then(|| crate::i18n::count(head_count, t("Show the change"), t("Show the {} changes")));
                    show_head = empty_state(ui, body, icons::SPARKLE, &title, &sub, button.as_deref());
                }
                Base::Head if r.head_short.is_none() => {
                    empty_state(ui, body, icons::GIT_BRANCH, t("Ready for your first commit"), t("Add project files, then commit them in Changes to enable worktrees."), None);
                }
                Base::Head => {
                    empty_state(ui, body, icons::CHECK_CIRCLE, t("No changes since the last commit"), t("What agents change shows up here."), None);
                }
                Base::Branch => {
                    empty_state(ui, body, icons::GIT_BRANCH, t("Nothing changed on this branch"), t("Its commits and what is not committed yet show up here."), None);
                }
            }
        } else if r.files.get(r.selected).is_some() {
            self.review_diff(ui, body, wide, false, has_box, bases.len(), &mut asks);
        }
        if show_head {
            asks.switch = Some(Base::Head);
        }
        self.apply_review_asks(ui, keys_id, asks, to_terminal, false, false);
    }

    /// Expanded two-column Changes view (used when `⇧⌘E` expands the right panel to full width).
    pub fn review_drawer(&mut self, ui: &mut Ui) {
        let body = ui.max_rect();
        let Some(r) = self.review.as_ref() else { return };
        let p = style::pal(ui);
        if r.needs_git { return self.review_git_setup(ui, r.project); }
        let wide = body.width() >= WIDE_W;
        let who = r.run.as_ref().map(|(agent, _, _)| agent.clone());
        let run_age = r.run.as_ref().map(|(_, at, _)| super::status::age(*at));
        let base = r.base;
        let branch = r.branch.clone();
        let bases = self.review_bases();
        let since = self.review_since();
        let nfiles = r.files.len();
        let head_count = bases.iter().find(|(b, ..)| *b == Base::Head).and_then(|(.., n)| *n).unwrap_or(0);
        let mut asks = Asks::default();

        // ----- keys: active once the Changes panel is clicked ----------------------------------
        let keys_id = egui::Id::new("review-keys");
        let resp = ui.interact(body, keys_id, Sense::click());
        let filter_area = ui.data(|d| d.get_temp::<Rect>(egui::Id::new("review-filter-rect"))).unwrap_or(Rect::NOTHING);
        let ship_area = ui.data(|d| d.get_temp::<Rect>(egui::Id::new("ship-box-rect"))).unwrap_or(Rect::NOTHING);
        let comment_area = ui.data(|d| d.get_temp::<Rect>(egui::Id::new("review-comment-rect"))).unwrap_or(Rect::NOTHING);
        let pressed_here = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|pos| {
                    body.contains(pos) && !filter_area.contains(pos) && !ship_area.contains(pos) && !comment_area.contains(pos)
                })
        });
        if resp.clicked() || pressed_here {
            ui.memory_mut(|m| m.request_focus(keys_id));
        }
        let has_keys = ui.memory(|m| m.has_focus(keys_id));
        if has_keys {
            ui.memory_mut(|m| m.set_focus_lock_filter(keys_id, egui::EventFilter { escape: true, tab: true, ..Default::default() }));
        }
        let filter_id = egui::Id::new("review-filter");
        let filter_focused = ui.ctx().memory(|m| m.focused().is_some_and(|f| f == filter_id));
        // Typing in the commit box or an inline diff comment: Review's keys leave it alone (Esc too).
        let ship_typing = ui.ctx().memory(|m| m.focused().is_some_and(|f| f == App::ship_message_id(r.project) || f == egui::Id::new(("ship-branch", r.project))));
        let comment_typing = ui.ctx().memory(|m| m.focused().is_some_and(|f| f == egui::Id::new("review-comment-edit")));
        let mut close = false;
        let focused = !self.overlay_open() && !self.updater.dialog_open && has_keys && !ship_typing && !comment_typing;
        let to_terminal = asks.navigate(ui, r, &self.review_filter, &bases, focused);
        if std::mem::take(&mut self.review_close) {
            close = true;
        }
        if let Some(b) = self.review_switch.take() {
            asks.switch = Some(b);
        }

        // ----- the files' side: since when, the files, the composer --------------------------
        let Some(r) = self.review.as_ref() else { return };
        let has_box = r.to.is_some() && r.checkpoint.is_none();
        let fell_back = r.fell_back;
        let loading = r.loading;
        let (adds, dels): (u32, u32) = r.files.iter().fold((0, 0), |(a, d), f| (a + f.additions.unwrap_or(0), d + f.deletions.unwrap_or(0)));
        let wide_collapsed = wide && self.review_files_collapsed && has_box && !r.files.is_empty();
        let col_lo = 200.0_f32.min(body.width() * 0.45);
        let col_hi = (body.width() - 260.0).max(col_lo);
        let col_w = self.review_files_width.clamp(col_lo, col_hi).round();
        let col = if wide {
            Rect::from_min_max(body.min, pos2(body.left() + col_w, body.bottom()))
        } else {
            body
        };
        let mut stacked_split: Option<(f32, f32, f32, f32)> = None;
        let diff_rect = if wide_collapsed {
            body
        } else {
            let margin = if wide { 4.0 } else { 12.0 };
            let mut top;
            if wide {
                // A well of the bases at the top of the column.
                let (picked, bottom) = since_well(ui, pos2(col.left() + margin, col.top() + 12.0), col.width() - margin * 2.0, &since, base, &p);
                if picked.is_some() {
                    asks.switch = picked;
                }
                top = bottom + 10.0;
            } else {
                // A row: the bases as a segmented control, how much changed + collapse toggle at the right.
                let row = Rect::from_min_size(pos2(body.left() + 12.0, body.top() + 10.0), vec2(body.width() - 24.0, kit::SEGMENTED_H));
                let labels: Vec<String> = since.iter().map(|s| match s.count {
                    Some(n) => format!("{}  {n}", s.label),
                    None => s.label.clone(),
                }).collect();
                let options: Vec<kit::Seg> = since
                    .iter()
                    .zip(&labels)
                    .map(|(s, l)| {
                        let seg = kit::Seg::new(l, &s.tip);
                        if s.base == Base::Run { seg.icon(icons::SPARKLE) } else { seg }
                    })
                    .collect();
                let on = since.iter().position(|s| s.base == base).unwrap_or(0);
                let seg_right = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                        let at = ui.cursor().min.x;
                        if let Some(i) = kit::segmented(ui, &options, on) {
                            asks.switch = since.get(i).map(|s| s.base);
                        }
                        #[cfg(debug_assertions)]
                        {
                            let mut x = at + 2.0;
                            for (s, l) in since.iter().zip(&labels) {
                                let w = ui.painter().layout_no_wrap(l.clone(), style::medium(12.0), Color32::PLACEHOLDER).size().x
                                    + if s.base == Base::Run { 13.0 + 5.0 } else { 0.0 }
                                    + 20.0;
                                crate::devtest::record(format!("review-base:{:?}", s.base), Rect::from_min_size(pos2(x, row.top() + 2.0), vec2(w, row.height() - 4.0)));
                                x += w + 2.0;
                            }
                        }
                        let _ = at;
                        ui.min_rect().right()
                    })
                    .inner;
                let mut right_edge = row.right();
                if !loading && has_box && nfiles > 0 {
                    let btn_r = Rect::from_center_size(pos2(right_edge - 11.0, row.center().y), vec2(22.0, 22.0));
                    let cbtn = ui
                        .scope_builder(egui::UiBuilder::new().max_rect(btn_r), |ui| {
                            kit::icon_button_ex(
                                ui,
                                if self.review_files_collapsed { icons::CARET_RIGHT } else { icons::CARET_DOWN },
                                if self.review_files_collapsed { t("Show changed files list") } else { t("Collapse changed files list") },
                                self.review_files_collapsed,
                                22.0,
                            )
                        })
                        .inner;
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-toggle-files", cbtn.rect);
                    if cbtn.clicked() {
                        asks.toggle_files = true;
                    }
                    right_edge = btn_r.left() - 6.0;
                    let text = format!("{} · +{adds} −{dels}", crate::i18n::count(nfiles, t("1 file"), t("{} files")));
                    let g = ui.painter().layout_no_wrap(text, style::mono(style::DATA), p.text_faint);
                    if seg_right + 12.0 + g.size().x <= right_edge {
                        ui.painter().galley(pos2(right_edge - g.size().x, row.center().y - g.size().y / 2.0), g, p.text_faint);
                    }
                }
                top = row.bottom() + 4.0;
            }

            // A worktree's branch summary above its files: where it goes, ahead / behind, its last commits.
            if base == Base::Branch
                && let Some(b) = &branch
            {
                top = branch_summary(ui, col, top + 4.0, b, &p);
            }

            // Per-turn checkpoints strip (when inspecting This run) + restore confirmation / undo banner.
            top = self.review_checkpoint_strip(ui, col, top + 2.0, margin, &mut asks);

            // Prominent 1-click AI Merge Conflict Resolver banner whenever unresolved conflicts exist.
            let (conflict_count, resolving_conflicts, rev_pid) = {
                let rev_pid = self.review.as_ref().map(|r| r.project);
                let ship_s = rev_pid.and_then(|pid| self.ship.get(&pid));
                let cnt = ship_s.and_then(|s| s.facts.as_ref()).map_or(0, |f| f.conflicts.len());
                let busy = ship_s.is_some_and(|s| s.resolving_conflicts);
                (cnt, busy, rev_pid)
            };
            if conflict_count > 0
                && let Some(pid) = rev_pid
            {
                let dark = ui.visuals().dark_mode;
                let banner_area = Rect::from_min_max(pos2(col.left() + margin, top + 2.0), pos2(col.right() - margin, col.bottom()));
                let mut resolve_clicked = false;
                let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(banner_area), |ui| {
                    egui::Frame::new()
                        .fill(style::tint(p.err, dark))
                        .stroke(Stroke::new(1.0, p.err))
                        .corner_radius(CornerRadius::same(style::RADIUS))
                        .inner_margin(egui::Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((banner_area.width() - 20.0).max(120.0));
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                                    kit::icon(ui, icons::WARNING, 14.0, p.err);
                                    ui.label(
                                        RichText::new(tf(
                                            "Merge conflicts in {}",
                                            &[&crate::i18n::count(conflict_count, t("1 file"), t("{} files"))],
                                        ))
                                        .font(style::semibold(style::SMALL))
                                        .color(p.text),
                                    );
                                    let lbl = if resolving_conflicts {
                                        t("Reading conflicts…")
                                    } else {
                                        t("Resolve with Agent")
                                    };
                                    let btn = kit::button_ex(ui, kit::Kind::Primary, Some(icons::WRENCH), lbl, true);
                                    #[cfg(debug_assertions)]
                                    crate::devtest::record("review-resolve-conflicts", btn.rect);
                                    if btn.clicked() && !resolving_conflicts {
                                        resolve_clicked = true;
                                    }
                                });
                            });
                        });
                });
                top = resp.response.rect.bottom() + 6.0;
                if resolve_clicked {
                    self.ship_resolve_conflicts(pid);
                }
            }

            // A filter over the files: always when expanded, else once there are many.
            let mut filter = self.review_filter.clone();
            if !self.review_files_collapsed && (wide || nfiles > FILTER_FROM || !filter.is_empty() || filter_focused) {
                let filter_rect = Rect::from_min_size(pos2(col.left() + margin, top), vec2(col.width() - margin * 2.0, 28.0));
                let fresp = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(filter_rect), |ui| {
                        kit::filter_field(ui, filter_id, &mut filter, Some(icons::FUNNEL), t("Filter changed files"), filter_rect.width())
                    })
                    .inner;
                if fresp.has_focus() {
                    ui.memory_mut(|m| m.set_focus_lock_filter(filter_id, egui::EventFilter { escape: true, ..Default::default() }));
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                        if !filter.is_empty() {
                            filter.clear();
                        } else {
                            ui.memory_mut(|m| m.request_focus(keys_id));
                        }
                    }
                }
                self.review_filter = filter.clone();
                top = filter_rect.bottom() + if wide { 10.0 } else { 4.0 };
                ui.data_mut(|d| d.insert_temp(egui::Id::new("review-filter-rect"), filter_rect));
            } else {
                ui.data_mut(|d| d.insert_temp(egui::Id::new("review-filter-rect"), Rect::NOTHING));
            }

            // The foot: a worktree's Merge and Remove at the bottom, the composer above them; with an
            // error and no composer, how much changed and against what.
            let mut foot_top = col.bottom();
            if base == Base::Branch && branch.is_some() {
                foot_top = self.review_branch_actions(ui, col, branch.as_ref()).top();
            }
            if has_box {
                // The composer may take all but two file rows (and, stacked, a little of the diff).
                let limit = (top + 2.0 * (FILE_ROW_H + 1.0) + if wide { 0.0 } else { 120.0 }).min(foot_top);
                foot_top = self.ship_box(ui, Rect::from_min_max(pos2(col.left(), limit), pos2(col.right(), foot_top)));
            } else if !(base == Base::Branch && branch.is_some()) {
                let note = match base {
                    _ if fell_back => String::new(),
                    Base::Run => tf("since {} started", &[who.as_deref().unwrap_or("")]),
                    _ => t("not committed").to_string(),
                };
                let foot = Rect::from_min_max(pos2(col.left(), col.bottom() - COL_FOOT_H), pos2(col.right(), foot_top));
                let painter = ui.painter();
                painter.hline(foot.x_range(), foot.top() + 0.5, Stroke::new(1.0, p.border));
                let mut job = egui::text::LayoutJob::default();
                job.append(&format!("+{adds}"), 0.0, egui::TextFormat::simple(style::mono(style::DATA), p.ok));
                job.append(&format!("−{dels}"), 6.0, egui::TextFormat::simple(style::mono(style::DATA), p.err));
                if !note.is_empty() {
                    job.append("·", 6.0, egui::TextFormat::simple(egui::FontId::proportional(style::SMALL), p.text_ghost));
                    job.append(&note, 6.0, egui::TextFormat::simple(egui::FontId::proportional(style::SMALL), p.text_faint));
                }
                job.wrap = egui::text::TextWrapping::truncate_at_width(foot.width() - 24.0);
                let g = painter.layout_job(job);
                painter.galley(pos2(foot.left() + 12.0, foot.center().y - g.size().y / 2.0), g, p.text_faint);
                foot_top = foot.top();
            }
            // The agent's run changed nothing: why these are the changes since the last commit.
            if fell_back {
                let text = tf("{} changed nothing since it started: these are the changes since the last commit.", &[who.as_deref().unwrap_or("")]);
                let g = ui.painter().layout(text, egui::FontId::proportional(style::SMALL), p.text_faint, col.width() - 28.0);
                let note_top = foot_top - g.size().y - 20.0;
                if note_top > top + 40.0 {
                    ui.painter().hline(col.x_range(), note_top + 0.5, Stroke::new(1.0, p.border));
                    ui.painter().galley(pos2(col.left() + 14.0, note_top + 10.0), g, p.text_faint);
                    foot_top = note_top;
                }
            }

            // The files, then (stacked) the diff under them.
            let Some(r) = self.review.as_ref() else { return };
            let rows = file_row_count(r, &filter);
            let show_files_list = rows > 0 && (wide || !self.review_files_collapsed);
            let list = if wide {
                Rect::from_min_max(pos2(col.left() + margin, top), pos2(col.right() - margin, foot_top.max(top)))
            } else if !show_files_list {
                Rect::from_min_size(pos2(col.left() + 6.0, top), vec2(col.width() - 12.0, 0.0))
            } else {
                let natural = rows as f32 * (FILE_ROW_H + 1.0) - 1.0;
                let span_top = top + 6.0;
                let room = (foot_top - span_top - 6.0).max(0.0);
                let def_h = natural.min((room * 0.42).max(room.min(2.0 * (FILE_ROW_H + 1.0)))).max(0.0);
                let min_h = FILE_ROW_H.min(room * 0.45);
                let max_h = (room - 48.0).max(min_h);
                let h = if self.review_files_ratio > 0.0 {
                    (room * self.review_files_ratio).clamp(min_h, max_h)
                } else {
                    def_h
                };
                if room >= 64.0 {
                    stacked_split = Some((span_top + h + 3.0, span_top, foot_top, (def_h / room.max(1.0)).clamp(0.10, 0.72)));
                }
                Rect::from_min_size(pos2(col.left() + 6.0, span_top), vec2(col.width() - 12.0, h))
            };
            if show_files_list {
                self.review_file_rows(ui, list, &filter, has_box, &mut asks);
            }
            if wide {
                Rect::from_min_max(pos2(col.right(), body.top()), body.max)
            } else {
                let y = if show_files_list { list.bottom() + 6.0 } else { top };
                if !show_files_list && rows > 0 {
                    ui.painter().hline(body.x_range(), y + 0.5, Stroke::new(1.0, p.border));
                }
                Rect::from_min_max(pos2(body.left(), y + if rows > 0 { 1.0 } else { 0.0 }), pos2(body.right(), foot_top.max(y)))
            }
        };

        // The diff side when there is nothing to show: why.
        let Some(r) = self.review.as_ref() else { return };
        let mut show_head = false;
        if r.loading {
            centered(ui, diff_rect, t("Looking at the working tree…"), p.text_muted);
        } else if let Some(e) = &r.error {
            centered(ui, diff_rect, e, p.err);
        } else if r.files.is_empty() {
            match base {
                Base::Run => {
                    let title = tf("{} hasn’t changed any files yet", &[who.as_deref().unwrap_or("")]);
                    let age = run_age.as_deref().unwrap_or("");
                    let sub = if head_count > 0 {
                        tf("It started {} ago; its work so far is in the terminal. {} changed since the last commit.", &[age, &crate::i18n::count(head_count, t("1 file"), t("{} files"))])
                    } else {
                        tf("It started {} ago; its work so far is in the terminal.", &[age])
                    };
                    let button = (head_count > 0).then(|| crate::i18n::count(head_count, t("Show the change"), t("Show the {} changes")));
                    show_head = empty_state(ui, diff_rect, icons::SPARKLE, &title, &sub, button.as_deref());
                }
                Base::Head if r.head_short.is_none() => {
                    empty_state(ui, diff_rect, icons::GIT_BRANCH, t("Ready for your first commit"), t("Add project files, then commit them in Changes to enable worktrees."), None);
                }
                Base::Head => {
                    empty_state(ui, diff_rect, icons::CHECK_CIRCLE, t("No changes since the last commit"), t("What agents change shows up here."), None);
                }
                Base::Branch => {
                    empty_state(ui, diff_rect, icons::GIT_BRANCH, t("Nothing changed on this branch"), t("Its commits and what is not committed yet show up here."), None);
                }
            }
        } else if r.files.get(r.selected).is_some() {
            self.review_diff(ui, diff_rect, wide, true, has_box, bases.len(), &mut asks);
        }
        if show_head {
            asks.switch = Some(Base::Head);
        }

        // Draggable splitters between the files column/list and the diff.
        if wide && !wide_collapsed {
            #[cfg(debug_assertions)]
            crate::devtest::record("review-vsplit", Rect::from_min_max(pos2(col.right() - 4.0, body.top()), pos2(col.right() + 4.0, body.bottom())));
            kit::vsplit_px(ui, "review-vsplit", col.right(), body.y_range(), body.left(), &mut self.review_files_width, col_lo, col_hi, FILES_COL_W, false);
        } else if let Some((split_y, span_top, span_bottom, def_r)) = stacked_split {
            let prev = self.review_files_ratio;
            let mut cur = if prev > 0.0 { prev } else { def_r };
            #[cfg(debug_assertions)]
            crate::devtest::record("review-hsplit", Rect::from_min_max(pos2(body.left(), split_y - 4.0), pos2(body.right(), split_y + 4.0)));
            let (changed, _) = kit::hsplit_ratio(ui, "review-hsplit", body.x_range(), split_y, span_top, span_bottom, &mut cur, 0.08, 0.84, def_r);
            if changed {
                self.review_files_ratio = if (cur - def_r).abs() < 0.001 && prev > 0.0 { 0.0 } else { cur };
            }
        }

        self.apply_review_asks(ui, keys_id, asks, to_terminal, close, true);
    }

    fn apply_review_asks(
        &mut self,
        ui: &mut Ui,
        keys_id: egui::Id,
        asks: Asks,
        to_terminal: bool,
        close: bool,
        close_review_on_open: bool,
    ) {
        // ----- what was asked -----------------------------------------------------------------
        if asks.toggle_files {
            self.review_files_collapsed = !self.review_files_collapsed;
        }
        if let Some(i) = asks.split {
            self.review_split = i;
        }
        let hunks = self.review.as_ref().and_then(|r| r.diff.as_ref()).map_or(0, |d| d.hunks.len());
        let cur_hunk = self.review_hunk.min(hunks.saturating_sub(1));
        if asks.hunk_step != 0 && hunks > 0 {
            self.review_hunk = (cur_hunk as i32 + asks.hunk_step).clamp(0, hunks as i32 - 1) as usize;
            self.review_scroll = true;
        }
        if asks.open
            && let Some(r) = self.review.as_ref()
            && let Some(f) = r.files.get(r.selected).filter(|f| f.kind != ChangeKind::Deleted && !r.loading && r.error.is_none())
        {
            let line = r.diff.as_ref().and_then(|d| d.hunks.get(cur_hunk)).map(|h| h.new_start as usize);
            let path = r.root.join(&f.path);
            if close_review_on_open {
                self.review = None;
            }
            self.actions.push(Action::OpenFile(path, line));
            return;
        }
        if let Some(d) = asks.fold
            && let Some(r) = self.review.as_mut()
            && !r.folded.remove(&d)
        {
            r.folded.insert(d);
        }
        if let Some(i) = asks.toggle_reviewed
            && let Some(r) = self.review.as_mut()
            && i < r.files.len() && !r.loading && !r.reviewed.remove(&i)
        {
            r.reviewed.insert(i);
        }
        if let Some(i) = asks.toggle_in
            && let Some(r) = self.review.as_ref()
            && let Some(f) = r.files.get(i)
            && r.uncommitted.contains(&f.path)
        {
            let (project, path) = (r.project, f.path.clone());
            let s = self.ship_mut(project);
            if !s.out.remove(&path) {
                s.out.insert(path);
            }
        }
        if let Some(i) = asks.select {
            // A file chosen with j / k inside a folded folder: the folder opens.
            if let Some(r) = self.review.as_mut()
                && let Some(d) = r.dir_of.get(i).copied().flatten()
            {
                r.folded.remove(&d);
            }
            self.review_hunk = 0;
            self.load_review_diff(i);
        }
        if let Some(b) = asks.switch {
            self.open_review(Some(b));
        }
        if let Some(cp) = asks.checkpoint {
            self.open_review_checkpoint(cp);
        }
        if to_terminal {
            ui.memory_mut(|m| m.surrender_focus(keys_id));
            if let Some(pid) = self.active
                && let Some(p) = self.project_mut(pid)
            {
                p.stage_view = crate::project::StageView::Terminal;
                p.prune_inactive_stage_tools();
            }
            self.focus_request = self.current_pane();
        }
        if close {
            if let Some(pid) = self.active {
                self.close_panel(pid);
            }
            self.review = None;
            self.focus_request = self.current_pane();
        }
    }

    /// The changed files as rows in `rect` (scrolling), each with its box (in or out of the
    /// commit), change, name and folder, the agent that changed it, + and −. A folder new as a
    /// whole is one row its files fold under.
    fn review_file_rows(&self, ui: &mut Ui, rect: Rect, filter: &str, has_box: bool, asks: &mut Asks) {
        let Some(r) = self.review.as_ref() else { return };
        let p = style::pal(ui);
        let base = r.base;
        let q = filter.trim().to_lowercase();
        let filtering = !q.is_empty();
        let shown: Vec<usize> = r.files.iter().enumerate().filter(|(_, f)| !filtering || f.path.to_lowercase().contains(&q)).map(|(i, _)| i).collect();
        let run_kind = r.run.as_ref().and_then(|(a, _, _)| tc_core::agent::AgentKind::ALL.iter().copied().find(|k| k.label() == a));
        // The commit box takes the files not committed yet: a box before each says in or out.
        let ship_out = self.ship.get(&r.project).map(|s| &s.out);
        let cb_col = has_box && r.files.iter().any(|f| r.uncommitted.contains(&f.path));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical().id_salt("review-files").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let mut last_dir: Option<usize> = None;
                for i in &shown {
                    let f = &r.files[*i];
                    // A folder new as a whole: one row for it (folded or not), its files under.
                    let dir = if filtering { None } else { r.dir_of.get(*i).copied().flatten() };
                    let indent = if dir.is_some() { 14.0 } else { 0.0 };
                    if let Some(d) = dir
                        && last_dir != Some(d)
                    {
                        let (name, count) = &r.new_dirs[d];
                        let folded = r.folded.contains(&d);
                        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), FILE_ROW_H), Sense::click());
                        paint_folder_row(ui.painter(), row, name, *count, folded, resp.hovered(), cb_col, &p);
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("review-dir:{name}"), row);
                        if resp.clicked() {
                            asks.fold = Some(d);
                        }
                    }
                    last_dir = dir;
                    if dir.is_some_and(|d| r.folded.contains(&d)) {
                        continue;
                    }
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), FILE_ROW_H), Sense::click());
                    #[cfg(debug_assertions)]
                    crate::devtest::record(format!("review-file:{}", f.path), row);
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let mut check = None;
                    if cb_col && r.uncommitted.contains(&f.path) {
                        let cb = checkbox_rect(row, indent);
                        let cb_resp = ui.interact(cb.expand(4.0), egui::Id::new(("review-in", &f.path)), Sense::click());
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("review-in:{}", f.path), cb);
                        let in_commit = ship_out.is_none_or(|o| !o.contains(&f.path));
                        let hovered = cb_resp.hovered();
                        if cb_resp.on_hover_text(if in_commit { t("In the commit: click to leave it out") } else { t("Left out of the commit: click to put it in") }).clicked() {
                            asks.toggle_in = Some(*i);
                        }
                        check = Some((in_commit, hovered));
                    }
                    // The name, and its folder after it (under a new folder: within it).
                    let rel = match dir {
                        Some(d) => f.path.strip_prefix(&format!("{}/", r.new_dirs[d].0)).unwrap_or(&f.path).to_string(),
                        None => f.path.clone(),
                    };
                    let (folder, name) = match rel.rsplit_once('/') {
                        Some((d, n)) => (d.to_string(), n.to_string()),
                        None => (String::new(), rel.clone()),
                    };
                    let reviewed = r.reviewed.contains(i);
                    let name = if reviewed { format!("✓ {name}") } else { name };
                    resp.context_menu(|ui| {
                        if ui.button(if reviewed { t("Mark unread") } else { t("Mark reviewed") }).clicked() {
                            asks.toggle_reviewed = Some(*i);
                            ui.close();
                        }
                    });
                    let sub = match &f.old_path {
                        Some(old) => format!("← {old}"),
                        None => folder,
                    };
                    let agent = (base == Base::Run).then_some(run_kind).flatten()
                        .filter(|k| super::agent_logo::has(*k));
                    // A worktree's file not committed yet: a dot after its name.
                    let loose = base == Base::Branch && r.branch.as_ref().is_some_and(|b| b.uncommitted.contains(&f.path));
                    let file_comments = self
                        .diff_comments
                        .get(&r.project)
                        .map_or(0, |list| list.iter().filter(|c| c.path == f.path).count());
                    paint_file_row(
                        ui.painter(),
                        row,
                        &FileRow {
                            kind: f.kind,
                            name: &name,
                            sub: &sub,
                            adds: f.additions,
                            dels: f.deletions,
                            binary: f.binary,
                            check,
                            box_slot: cb_col,
                            agent,
                            comments: file_comments,
                            selected: *i == r.selected,
                            hovered: resp.hovered(),
                            loose,
                            indent,
                        },
                        &p,
                    );
                    if resp.clicked() {
                        asks.select = Some(*i);
                    }
                }
            });
        });
    }

    /// The selected file's diff in `rect`: its head (change, path, + −, the hunk shown, Open),
    /// the names of Split's sides, the hunks; expanded/wide, Unified | Split and the keys at the foot.
    #[allow(clippy::too_many_arguments)]
    fn review_diff(&mut self, ui: &mut Ui, rect: Rect, wide: bool, show_files_toggle: bool, has_box: bool, nbases: usize, asks: &mut Asks) {
        let p = style::pal(ui);
        let Some(r) = self.review.as_ref() else { return };
        let Some(f) = r.files.get(r.selected) else { return };
        let project = r.project;
        let file_path = f.path.clone();
        let base = r.base;
        let deleted = f.kind == ChangeKind::Deleted;
        let hunks = r.diff.as_ref().map_or(0, |d| d.hunks.len());
        let cur_hunk = self.review_hunk.min(hunks.saturating_sub(1));
        let split = wide && self.review_split;
        let comment_total = self.diff_comments.get(&project).map_or(0, Vec::len);
        let comment_bar_h = if comment_total > 0 { 36.0 } else { 0.0 };
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), if wide { 44.0 } else { 36.0 }));
        let comment_bar = Rect::from_min_size(pos2(rect.left(), head.bottom()), vec2(rect.width(), comment_bar_h));
        let hints_h = if wide { HINTS_H } else { 0.0 };
        let foot = Rect::from_min_max(pos2(rect.left(), rect.bottom() - hints_h), rect.max);
        let sides = Rect::from_min_size(pos2(rect.left(), comment_bar.bottom()), vec2(rect.width(), if split { SIDES_H } else { 0.0 }));
        let lines_rect = Rect::from_min_max(pos2(rect.left(), sides.bottom()), pos2(rect.right(), foot.top()));
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, p.border));
        let cy = head.center().y;

        // Right: Open, the hunk shown, Unified | Split (expanded), where the file is from (a worktree).
        let inner = Rect::from_min_max(pos2(head.left() + 12.0, head.top()), pos2(head.right() - if wide { 12.0 } else { 8.0 }, head.bottom()));
        let review_split = self.review_split;
        let left_end = ui
            .scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = if wide { 10.0 } else { 8.0 };
                if !deleted {
                    let open = if wide {
                        kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_SQUARE_OUT), t("Open in editor"), true)
                    } else {
                        kit::button_ex(ui, kit::Kind::Ghost, Some(icons::ARROW_SQUARE_OUT), t("Open"), true)
                    };
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-open", open.rect);
                    if open.on_hover_text(format!("{}   ↵", t("Open in editor"))).clicked() {
                        asks.open = true;
                    }
                }
                if inner.width() > if wide { 500.0 } else { 240.0 } {
                    let checked = r.reviewed.contains(&r.selected);
                    let count = format!("{}/{}", r.reviewed.len(), r.files.len());
                    let tip = if checked { t("Mark unread") } else { t("Mark reviewed") };
                    let mark = kit::icon_button_ex(ui, icons::CHECK_CIRCLE, &format!("{tip} · {count}"), checked, 26.0);
                    #[cfg(debug_assertions)]
                    crate::devtest::record(if checked { "review-marked" } else { "review-mark" }, mark.rect);
                    if mark.clicked() {
                        asks.toggle_reviewed = Some(r.selected);
                    }
                    if inner.width() > 700.0 {
                        ui.label(RichText::new(count).font(style::mono(style::DATA)).color(p.text_muted));
                    }
                }
                if hunks > 1 {
                    ui.label(RichText::new(tf("hunk {} of {}", &[&(cur_hunk + 1).to_string(), &hunks.to_string()])).font(style::mono(style::DATA)).color(p.text_faint));
                }
                if wide {
                    let options = [kit::Seg::new(t("Unified"), ""), kit::Seg::new(t("Split"), "")];
                    let w = kit::segmented_width(ui, &options);
                    let (sr, _) = ui.allocate_exact_size(vec2(w, kit::SEGMENTED_H), Sense::hover());
                    #[cfg(debug_assertions)]
                    for (r, name) in kit::segment_rects(sr, 2).into_iter().zip(["review-unified", "review-split"]) {
                        crate::devtest::record(name, r);
                    }
                    if let Some(i) = kit::segmented_in(ui, sr, egui::Id::new("review-split-drawer"), &options, review_split as usize) {
                        asks.split = Some(i == 1);
                    }
                    if base == Base::Branch
                        && let Some(b) = &r.branch
                    {
                        if b.uncommitted.contains(&f.path) {
                            ui.label(RichText::new(t("not committed")).size(style::SMALL).color(p.warn));
                        } else if let Some(c) = b.by_file.get(&f.path) {
                            ui.label(RichText::new(tf("in {}", &[c])).font(style::mono(style::DATA)).color(p.text_faint));
                        }
                    }
                }
                ui.min_rect().left()
            })
            .inner;

        // Left: optional Hide/Show files toggle (expanded two-column only), then the change, path, + −.
        let mut x = head.left() + 12.0;
        if wide && show_files_toggle {
            let tb = Rect::from_center_size(pos2(x + 11.0, cy), vec2(22.0, 22.0));
            let tbtn = ui
                .scope_builder(egui::UiBuilder::new().max_rect(tb), |ui| {
                    kit::icon_button_ex(
                        ui,
                        icons::SIDEBAR_SIMPLE,
                        if self.review_files_collapsed { t("Show changed files") } else { t("Hide changed files") },
                        self.review_files_collapsed,
                        22.0,
                    )
                })
                .inner;
            #[cfg(debug_assertions)]
            crate::devtest::record("review-toggle-files", tbtn.rect);
            if tbtn.clicked() {
                asks.toggle_files = true;
            }
            x = tb.right() + 8.0;
        }
        let (letter, lcolor) = change_letter(f.kind, &p);
        let painter = ui.painter();
        let gap = if wide { 10.0 } else { 8.0 };
        let lg = painter.layout_no_wrap(letter.to_string(), style::mono_semibold(style::DATA), lcolor);
        let lw = lg.size().x;
        painter.galley(pos2(x, cy - lg.size().y / 2.0), lg, lcolor);
        x += lw + gap;
        let a = f.additions.unwrap_or(0);
        let d = f.deletions.unwrap_or(0);
        let counts = (!f.binary).then(|| painter.layout_no_wrap(format!("+{a} −{d}"), style::mono(style::DATA), p.text_faint));
        let cw = counts.as_ref().map_or(0.0, |g| g.size().x + gap);
        let bars_w = if wide && !f.binary { BARS_W + gap } else { 0.0 };
        let path = match &f.old_path {
            Some(old) => format!("{old} → {}", f.path),
            None => f.path.clone(),
        };
        let avail = (left_end - 12.0 - x).max(0.0);
        let show_bars = bars_w > 0.0 && avail >= cw + bars_w + 80.0;
        let show_counts = avail >= cw + 60.0;
        let reserved = if show_bars { cw + bars_w } else if show_counts { cw } else { 0.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(path, style::mono(style::MONO), p.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width((avail - reserved).max(16.0));
        let g = painter.layout_job(job);
        let gw = g.size().x;
        let head_clip = painter.with_clip_rect(Rect::from_min_max(pos2(x, head.top()), pos2(left_end.max(x), head.bottom())).intersect(painter.clip_rect()));
        head_clip.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
        x += gw + gap;
        if show_counts && let Some(c) = counts {
            let w = c.size().x;
            head_clip.galley(pos2(x, cy - c.size().y / 2.0), c, p.text_faint);
            x += w + gap;
        }
        if show_bars {
            paint_bars(&head_clip, pos2(x, cy), a, d, &p);
        }

        // Inline review comments action bar (Send all pending comments to agent / Insert / Clear).
        let mut send_comments: Option<bool> = None;
        let mut clear_comments = false;
        if comment_total > 0 {
            let dark = ui.visuals().dark_mode;
            ui.painter().rect_filled(comment_bar, CornerRadius::ZERO, style::tint(p.accent, dark));
            ui.painter().hline(comment_bar.x_range(), comment_bar.bottom() - 0.5, Stroke::new(1.0, p.border));
            #[cfg(debug_assertions)]
            crate::devtest::record("review-comments-bar", comment_bar);
            let comment_files = self
                .diff_comments
                .get(&project)
                .map_or(0, |v| v.iter().map(|c| c.path.as_str()).collect::<HashSet<_>>().len());
            let inner = Rect::from_min_max(pos2(comment_bar.left() + 12.0, comment_bar.top()), pos2(comment_bar.right() - 10.0, comment_bar.bottom()));
            let right_edge = ui
                .scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let compact = inner.width() < 430.0;
                    let send = if compact {
                        kit::icon_button_ex(ui, icons::PAPER_PLANE_TILT, t("Send to agent"), false, 26.0)
                    } else {
                        kit::button_ex(ui, kit::Kind::Primary, Some(icons::PAPER_PLANE_TILT), t("Send to agent"), true)
                    };
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-comments-send", send.rect);
                    if send.on_hover_text(t("Send all review comments to the active agent")).clicked() {
                        send_comments = Some(true);
                    }
                    let insert = kit::button_ex(ui, kit::Kind::Secondary, None, t("Insert"), true);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-comments-insert", insert.rect);
                    if insert.on_hover_text(t("Insert review comments into the agent without sending")).clicked() {
                        send_comments = Some(false);
                    }
                    let copy = kit::icon_button_ex(ui, icons::COPY, t("Copy all review comments"), false, 26.0);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-comments-copy", copy.rect);
                    if copy.clicked() && let Some(list) = self.diff_comments.get(&project) {
                        ui.ctx().copy_text(format_diff_comments_prompt(list));
                    }
                    let clear = kit::icon_button_ex(ui, icons::TRASH, t("Clear all comments"), false, 26.0);
                    if clear.clicked() {
                        clear_comments = true;
                    }
                    ui.min_rect().left()
                })
                .inner;
            let summary = if comment_files > 1 {
                format!(
                    "{} · {}",
                    crate::i18n::count(comment_total, t("1 review comment"), t("{} review comments")),
                    crate::i18n::count(comment_files, t("1 file"), t("{} files")),
                )
            } else {
                crate::i18n::count(comment_total, t("1 review comment"), t("{} review comments"))
            };
            ui.painter().text(pos2(inner.left() + 7.0, comment_bar.center().y), Align2::CENTER_CENTER, icons::CHAT_CENTERED_TEXT, style::icon_font(14.0), p.accent_text);
            let mut job = egui::text::LayoutJob::simple_singleline(summary, style::medium(style::SMALL), p.text);
            job.wrap = egui::text::TextWrapping::truncate_at_width((right_edge - 8.0 - (inner.left() + 20.0)).max(30.0));
            let g = ui.painter().layout_job(job);
            ui.painter().galley(pos2(inner.left() + 20.0, comment_bar.center().y - g.size().y / 2.0), g, p.text);
        }

        // Split: what each side is (following the draggable split ratio).
        if split {
            let half = (sides.width() * self.diff_split_ratio.clamp(0.20, 0.80)).floor();
            let (l, rt) = side_names(base, r.branch.as_ref(), r.run.as_ref().map(|(a, ..)| a.as_str()));
            ui.painter().hline(sides.x_range(), sides.bottom() - 0.5, Stroke::new(1.0, p.border));
            ui.painter().vline(sides.left() + half, sides.y_range(), Stroke::new(1.0, p.border));
            let font = style::medium(style::SMALL);
            for (text, x0, w) in [(l, sides.left(), half), (rt, sides.left() + half, sides.width() - half)] {
                let mut job = egui::text::LayoutJob::simple_singleline(text, font.clone(), p.text_muted);
                job.wrap = egui::text::TextWrapping::truncate_at_width((w - 24.0).max(10.0));
                let g = ui.painter().layout_job(job);
                ui.painter().galley(pos2(x0 + 12.0, sides.center().y - g.size().y / 2.0), g, p.text_muted);
            }
        }

        // The hunks (with inline comment cards and click-to-comment composer).
        let mut comment_actions: Vec<CommentAction> = Vec::new();
        let mut draft_rect = Rect::NOTHING;
        let diff_clone = r.diff.clone();
        let diff_err = r.diff_error.clone();
        let selected_idx = r.selected;
        match (&diff_clone, &diff_err) {
            (_, Some(e)) => centered(ui, lines_rect, e, p.err),
            (None, None) => centered(ui, lines_rect, t("Loading the diff…"), p.text_muted),
            (Some(d), None) if d.binary => centered(ui, lines_rect, t("Binary file: no text diff."), p.text_muted),
            (Some(d), None) => {
                let scroll_to = std::mem::take(&mut self.review_scroll).then_some(cur_hunk);
                let empty: [DiffComment; 0] = [];
                let proj_comments = self.diff_comments.get(&project).map_or(&empty[..], Vec::as_slice);
                let mut comments_ui = DiffCommentsUi {
                    project,
                    path: &file_path,
                    comments: proj_comments,
                    draft: &mut self.diff_draft,
                    actions: Vec::new(),
                    draft_rect: Rect::NOTHING,
                };
                let step = diff_view(
                    ui,
                    lines_rect,
                    ("review-diff", selected_idx),
                    d,
                    &file_path,
                    split,
                    Some(&mut self.diff_split_ratio),
                    Some(cur_hunk),
                    scroll_to,
                    Some(&mut comments_ui),
                );
                comment_actions = comments_ui.actions;
                draft_rect = comments_ui.draft_rect;
                if step != 0 {
                    asks.hunk_step = step;
                }
            }
        }
        ui.data_mut(|d| d.insert_temp(egui::Id::new("review-comment-rect"), draft_rect));

        // Expanded: the keys at the foot.
        if wide {
            let uncommitted_empty = self.review.as_ref().is_none_or(|r| r.uncommitted.is_empty());
            ui.painter().hline(foot.x_range(), foot.top() + 0.5, Stroke::new(1.0, p.border));
            let mut hints: Vec<(&str, &str)> = vec![("j k", t("file")), ("n p", t("hunk")), ("click", t("comment"))];
            if has_box && !uncommitted_empty {
                hints.push(("space", t("in commit")));
            }
            if !deleted {
                hints.push(("↵", t("open")));
            }
            if nbases > 1 {
                hints.push(("⇥", t("since")));
            }
            let clip = ui.painter().with_clip_rect(foot.intersect(ui.clip_rect()));
            paint_hints(&clip, pos2(foot.left() + 12.0, foot.center().y), &hints, &p);
        }

        // Apply comment mutations and send actions after drawing.
        for act in comment_actions {
            match act {
                CommentAction::Start { side, line, snippet } => {
                    self.diff_draft = Some((
                        project,
                        DiffDraft {
                            editing: None,
                            path: file_path.clone(),
                            side,
                            line,
                            snippet,
                            text: String::new(),
                            focus: true,
                        },
                    ));
                }
                CommentAction::Edit(cid) => {
                    if let Some(c) = self.diff_comments.get(&project).and_then(|v| v.iter().find(|c| c.id == cid)).cloned() {
                        self.diff_draft = Some((
                            project,
                            DiffDraft {
                                editing: Some(cid),
                                path: c.path,
                                side: c.side,
                                line: c.line,
                                snippet: c.snippet,
                                text: c.body,
                                focus: true,
                            },
                        ));
                    }
                }
                CommentAction::Delete(cid) => {
                    if let Some(v) = self.diff_comments.get_mut(&project) {
                        v.retain(|c| c.id != cid);
                    }
                    if self.diff_draft.as_ref().is_some_and(|(pid, d)| *pid == project && d.editing == Some(cid)) {
                        self.diff_draft = None;
                    }
                }
                CommentAction::Save { editing, side, line, snippet, body } => {
                    let body = body.trim().to_string();
                    if !body.is_empty() {
                        let list = self.diff_comments.entry(project).or_default();
                        if let Some(cid) = editing {
                            if let Some(existing) = list.iter_mut().find(|c| c.id == cid) {
                                existing.body = body;
                            }
                        } else {
                            self.diff_comment_seq = self.diff_comment_seq.wrapping_add(1).max(1);
                            list.push(DiffComment {
                                id: self.diff_comment_seq,
                                path: file_path.clone(),
                                side,
                                line,
                                snippet,
                                body,
                            });
                        }
                    }
                    self.diff_draft = None;
                }
                CommentAction::Cancel => {
                    self.diff_draft = None;
                }
            }
        }
        if clear_comments {
            self.diff_comments.remove(&project);
            if self.diff_draft.as_ref().is_some_and(|(pid, _)| *pid == project) {
                self.diff_draft = None;
            }
        }
        if let Some(submit) = send_comments {
            self.send_diff_comments(ui.ctx(), project, submit);
        }
    }

    /// Formats all inline diff comments for `project` and sends (or inserts) them into the
    /// project's active agent/terminal pane.
    fn send_diff_comments(&mut self, ctx: &egui::Context, project: ProjectId, submit: bool) {
        let Some(comments) = self.diff_comments.get(&project).filter(|v| !v.is_empty()).cloned() else {
            return;
        };
        let target = self
            .ship_agent_pane(project)
            .map(|(id, _)| id);
        let Some(target) = target else {
            self.toast_err(t("Open an agent to receive review comments, or copy them to the clipboard.").to_string());
            return;
        };
        let prompt = format_diff_comments_prompt(&comments);
        if self.send_prompt_to_pane(ctx, target, &prompt, submit) {
            let count = comments.len();
            self.diff_comments.remove(&project);
            if self.diff_draft.as_ref().is_some_and(|(pid, _)| *pid == project) {
                self.diff_draft = None;
            }
            let target_name = self.panes.get(&target).map(crate::pane::Pane::label).unwrap_or_else(|| t("terminal").to_string());
            let what = crate::i18n::count(count, t("1 review comment"), t("{} review comments"));
            self.toast_ok(if submit {
                tf("Sent {} to {}", &[&what, &target_name])
            } else {
                tf("Inserted {} into {}", &[&what, &target_name])
            });
        } else {
            self.toast_err(t("Select an available agent and try again.").to_string());
        }
    }

    /// Renders per-turn checkpoint pills (in `Base::Run`) plus restore confirmation and undo bars.
    /// Returns the new `top` y-coordinate below everything drawn.
    fn review_checkpoint_strip(&mut self, ui: &mut Ui, col: Rect, mut top: f32, margin: f32, asks: &mut Asks) -> f32 {
        let p = style::pal(ui);
        let dark = ui.visuals().dark_mode;
        let Some(r) = self.review.as_ref().filter(|r| r.to.is_some()) else { return top };
        let project = r.project;
        let root = r.root.clone();
        let base = r.base;
        let selected_cp = r.checkpoint;
        let run_start_tree = r.run.as_ref().map(|(_, _, t)| t.clone());
        let checkpoints: Vec<crate::pane::TurnCheckpoint> = r
            .pane
            .and_then(|id| self.panes.get(&id))
            .map(|pane| pane.checkpoints.clone())
            .unwrap_or_default();

        if base == Base::Run && (!checkpoints.is_empty() || run_start_tree.is_some()) {
            let inner = Rect::from_min_max(pos2(col.left() + margin, top), pos2(col.right() - margin, col.bottom()));
            let mut restore_req: Option<(String, String)> = None;
            let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    let all_on = selected_cp.is_none();
                    let all_btn = kit::button_full(ui, kit::Kind::Secondary, None, t("All run"), true, all_on);
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-turn:all", all_btn.rect);
                    if all_btn.clicked() && !all_on {
                        asks.checkpoint = Some(None);
                    }
                    for cp in &checkpoints {
                        let on = selected_cp == Some(cp.id);
                        let chip_text = format!("T{} +{} −{}", cp.turn, cp.additions, cp.deletions);
                        let tip = if cp.label.is_empty() {
                            format!(
                                "Turn {} · {} (+{} −{}) · {} ago",
                                cp.turn,
                                crate::i18n::count(cp.files, t("1 file"), t("{} files")),
                                cp.additions,
                                cp.deletions,
                                super::status::age(cp.at),
                            )
                        } else {
                            format!(
                                "Turn {}: {}\n{} (+{} −{}) · {} ago",
                                cp.turn,
                                cp.label,
                                crate::i18n::count(cp.files, t("1 file"), t("{} files")),
                                cp.additions,
                                cp.deletions,
                                super::status::age(cp.at),
                            )
                        };
                        let btn = kit::button_full(ui, kit::Kind::Secondary, None, &chip_text, true, on).on_hover_text(tip);
                        #[cfg(debug_assertions)]
                        crate::devtest::record(format!("review-turn:{}", cp.turn), btn.rect);
                        if btn.clicked() && !on {
                            asks.checkpoint = Some(Some(cp.id));
                        }
                    }
                    // Restore button: restores working tree to before the selected turn, or run start.
                    let restore_target = if let Some(cid) = selected_cp {
                        checkpoints
                            .iter()
                            .find(|c| c.id == cid)
                            .map(|c| (c.before_tree.clone(), format!("before Turn {}", c.turn)))
                    } else {
                        run_start_tree.clone().map(|tree| (tree, t("run start").to_string()))
                    };
                    if let Some((target_tree, label)) = restore_target {
                        let btn_text = if selected_cp.is_some() {
                            tf("Restore {}", &[&label])
                        } else {
                            t("Restore run start").to_string()
                        };
                        let rbtn = kit::button_ex(ui, kit::Kind::Ghost, Some(icons::CLOCK_COUNTER_CLOCKWISE), &btn_text, true)
                            .on_hover_text(t("Revert tracked & untracked files to this checkpoint (gitignored files stay untouched)"));
                        #[cfg(debug_assertions)]
                        crate::devtest::record("review-restore-btn", rbtn.rect);
                        if rbtn.clicked() {
                            restore_req = Some((target_tree, label));
                        }
                    }
                });
            });
            top = resp.response.rect.bottom() + 6.0;
            if let Some((tree, label)) = restore_req {
                self.pending_restore = Some((project, root.clone(), tree, label));
            }
        }

        // Pending restore confirmation banner.
        if let Some((pid, r_root, target_tree, label)) = self.pending_restore.clone()
            && pid == project
        {
            let card = Rect::from_min_max(pos2(col.left() + margin, top), pos2(col.right() - margin, col.bottom()));
            let mut confirm = false;
            let mut cancel = false;
            let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(card), |ui| {
                egui::Frame::new()
                    .fill(style::tint(p.warn, dark))
                    .stroke(Stroke::new(1.0, p.warn))
                    .corner_radius(CornerRadius::same(style::RADIUS))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(tf(
                                "Restore working tree to {}? Gitignored files (.env, node_modules, target) stay untouched.",
                                &[&label],
                            ))
                            .size(style::SMALL)
                            .color(p.text),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let ok = kit::button_ex(ui, kit::Kind::DangerFilled, Some(icons::CLOCK_COUNTER_CLOCKWISE), t("Restore"), true);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("review-restore-confirm", ok.rect);
                            if ok.clicked() {
                                confirm = true;
                            }
                            let no = kit::button_ex(ui, kit::Kind::Ghost, None, t("Cancel"), true);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("review-restore-cancel", no.rect);
                            if no.clicked() {
                                cancel = true;
                            }
                        });
                    });
            });
            top = resp.response.rect.bottom() + 6.0;
            if confirm {
                self.pending_restore = None;
                self.spawn_restore_checkpoint(project, r_root, target_tree, label);
            } else if cancel {
                self.pending_restore = None;
            }
        } else if let Some((pid, u_root, safety_tree, label)) = self.last_restore_undo.clone()
            && pid == project
        {
            // Quiet 1-click Undo banner right after a restore.
            let card = Rect::from_min_max(pos2(col.left() + margin, top), pos2(col.right() - margin, col.bottom()));
            let mut do_undo = false;
            let mut dismiss = false;
            let resp = ui.scope_builder(egui::UiBuilder::new().max_rect(card), |ui| {
                egui::Frame::new()
                    .fill(style::tint(p.accent, dark))
                    .stroke(Stroke::new(1.0, p.accent))
                    .corner_radius(CornerRadius::same(style::RADIUS))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tf("Restored to {}", &[&label])).size(style::SMALL).color(p.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if kit::icon_button_ex(ui, icons::X, t("Dismiss"), false, 20.0).clicked() {
                                    dismiss = true;
                                }
                                let undo = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::ARROW_COUNTER_CLOCKWISE), t("Undo restore"), true);
                                #[cfg(debug_assertions)]
                                crate::devtest::record("review-restore-undo", undo.rect);
                                if undo.clicked() {
                                    do_undo = true;
                                }
                            });
                        });
                    });
            });
            top = resp.response.rect.bottom() + 6.0;
            if do_undo {
                self.last_restore_undo = None;
                self.spawn_restore_checkpoint(project, u_root, safety_tree, t("pre-restore state").to_string());
            } else if dismiss {
                self.last_restore_undo = None;
            }
        }

        top
    }

    /// The foot of a worktree's file list: Merge into its base, Remove. Returns where it is (the
    /// list ends above it).
    fn review_branch_actions(&mut self, ui: &mut Ui, col: Rect, branch: Option<&BranchView>) -> Rect {
        // What is not committed is the composer's (above): here Merge and Remove only.
        let p = style::pal(ui);
        let base = branch.map(|b| b.base.clone()).unwrap_or_default();
        let rect = Rect::from_min_max(pos2(col.left(), col.bottom() - 10.0 - 24.0 - 10.0), col.max);
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, p.border));
        let y = rect.top() + 10.0;
        let row = Rect::from_min_max(pos2(rect.left() + 14.0, y), pos2(rect.right() - 14.0, y + 24.0));
        let id = self.active;
        ui.scope_builder(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let title = tf("Merge into {}…", &[&base]);
            let available = row.width() - 6.0 - kit::button_width(ui, Some(icons::TRASH), t("Remove…"), None, true);
            let label = if kit::button_width(ui, Some(icons::GIT_MERGE), &title, None, true) <= available {
                title.as_str()
            } else { t("Merge…") };
            let merge = kit::button_ex(ui, kit::Kind::Secondary, Some(icons::GIT_MERGE), label, true).on_hover_text(title);
            #[cfg(debug_assertions)]
            crate::devtest::record("review-merge", merge.rect);
            if merge.clicked()
                && let Some(id) = id
            {
                self.actions.push(Action::MergeWorktree(id));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let remove = kit::button_ex(ui, kit::Kind::Ghost, Some(icons::TRASH), t("Remove…"), true);
                #[cfg(debug_assertions)]
                crate::devtest::record("review-remove", remove.rect);
                if remove.on_hover_text(t("Remove Worktree…")).clicked()
                    && let Some(id) = id
                {
                    self.actions.push(Action::RemoveWorktree(id));
                }
            });
        });
        rect
    }
}

/// From this width on, Changes (and History) lay themselves out expanded: a column at the left,
/// the diff beside it; narrower, they stack.
pub const WIDE_W: f32 = 900.0;
/// The expanded panel's column of files.
const FILES_COL_W: f32 = 380.0;
/// From this many changed files on, a filter over them (always, expanded).
const FILTER_FROM: usize = 12;
/// The column's foot without a composer (how much changed), a file's row, the expanded diff's
/// key hints and the names of Split's sides.
const COL_FOOT_H: f32 = 30.0;
pub(super) const FILE_ROW_H: f32 = 30.0;
const HINTS_H: f32 = 36.0;
const SIDES_H: f32 = 30.0;
/// A hunk's header.
pub(super) const HUNK_H: f32 = 28.0;
/// The five boxes that show the share of added and removed lines.
pub(super) const BARS_W: f32 = 5.0 * 6.0 + 4.0 * 2.0;

/// What a frame of Changes asked for (done once drawing is over).
#[derive(Default)]
struct Asks {
    select: Option<usize>,
    toggle_in: Option<usize>,
    toggle_reviewed: Option<usize>,
    fold: Option<usize>,
    switch: Option<Base>,
    checkpoint: Option<Option<u64>>,
    hunk_step: i32,
    toggle_files: bool,
    open: bool,
    split: Option<bool>,
}

impl Asks {
    /// Keep selection and keyboard commands on the same filtered list in all three layouts.
    fn navigate(&mut self, ui: &Ui, r: &Review, filter: &str, bases: &[(Base, String, String, Option<usize>)], focused: bool) -> bool {
        let mut to_terminal = false;
        let filter_q = filter.trim().to_lowercase();
        let visible: Vec<usize> = r
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| filter_q.is_empty() || f.path.to_lowercase().contains(&filter_q))
            .map(|(i, _)| i)
            .collect();
        if !visible.is_empty() && !visible.contains(&r.selected) {
            self.select = Some(visible[0]);
        }
        if focused {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, Key::Escape) {
                    to_terminal = true;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::Tab) && bases.len() > 1 {
                    let at = bases.iter().position(|(b, ..)| *b == r.base).unwrap_or(0);
                    self.switch = Some(bases[(at + 1) % bases.len()].0);
                }
                if visible.is_empty() { return; }
                let sel = self.select.unwrap_or(r.selected);
                if i.consume_key(egui::Modifiers::NONE, Key::J)
                    && let Some(&next) = visible.iter().find(|&&idx| idx > sel)
                {
                    self.select = Some(next);
                }
                if i.consume_key(egui::Modifiers::NONE, Key::K)
                    && let Some(&prev) = visible.iter().rev().find(|&&idx| idx < sel)
                {
                    self.select = Some(prev);
                }
                if i.consume_key(egui::Modifiers::NONE, Key::N) {
                    self.hunk_step = 1;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::P) {
                    self.hunk_step = -1;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::Enter) {
                    self.open = true;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::Space) && visible.contains(&sel) && r.to.is_some() && r.checkpoint.is_none() {
                    self.toggle_in = Some(sel);
                }
            });
        }
        to_terminal
    }
}

/// A base as Changes shows it: the well's title and line, the segment's word, a tooltip, files.
struct Since {
    base: Base,
    title: String,
    sub: String,
    label: String,
    tip: String,
    count: Option<usize>,
}

/// How long ago a Unix time was ("6 min", "2 h", "3 d").
pub(super) fn unix_age(t: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let s = (now - t).max(0);
    if s < 60 {
        tf("{} s", &[&s.to_string()])
    } else if s < 3600 {
        tf("{} min", &[&(s / 60).to_string()])
    } else if s < 86_400 {
        tf("{} h", &[&(s / 3600).to_string()])
    } else {
        tf("{} d", &[&(s / 86_400).to_string()])
    }
}

/// The bases as a well (the expanded panel's column): an icon, what it is with a mono line
/// under it, how many files; the one shown raised. Returns the base clicked and the well's
/// bottom.
fn since_well(ui: &mut Ui, at: egui::Pos2, width: f32, opts: &[Since], on: Base, p: &style::Palette) -> (Option<Base>, f32) {
    const ROW: f32 = 48.0;
    let n = opts.len() as f32;
    let well = Rect::from_min_size(at, vec2(width, 8.0 + n * ROW + (n - 1.0).max(0.0) * 2.0));
    ui.painter().rect_filled(well, CornerRadius::same(style::RADIUS_CARD), p.inset);
    let mut picked = None;
    let mut y = well.top() + 4.0;
    for s in opts {
        let row = Rect::from_min_size(pos2(well.left() + 4.0, y), vec2(well.width() - 8.0, ROW));
        y += ROW + 2.0;
        let sel = s.base == on;
        let resp = ui.interact(row, egui::Id::new(("review-scope", s.base as u8)), Sense::click());
        #[cfg(debug_assertions)]
        crate::devtest::record(format!("review-base:{:?}", s.base), row);
        let painter = ui.painter();
        if sel {
            painter.rect(row, CornerRadius::same(8), p.surface, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        } else if resp.hovered() {
            painter.rect_filled(row, CornerRadius::same(8), p.hover);
        }
        let icon = match s.base {
            Base::Run => icons::SPARKLE,
            Base::Branch => icons::GIT_BRANCH,
            Base::Head => icons::GIT_COMMIT,
        };
        painter.text(pos2(row.left() + 10.0 + 7.0, row.center().y), Align2::CENTER_CENTER, icon, style::icon_font(14.0), if sel { p.accent_text } else { p.text_muted });
        let count = s.count.map(|c| painter.layout_no_wrap(c.to_string(), style::mono(style::DATA), p.text_faint));
        let cw = count.as_ref().map_or(0.0, |g| g.size().x + 10.0);
        let x = row.left() + 10.0 + 14.0 + 10.0;
        let w = (row.right() - 10.0 - cw - x).max(20.0);
        let (font, color) = if sel { (style::medium(style::SMALL), p.text) } else { (egui::FontId::proportional(style::SMALL), p.text_muted) };
        let mut job = egui::text::LayoutJob::simple_singleline(s.title.clone(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(w);
        let g = painter.layout_job(job);
        let has_sub = !s.sub.is_empty();
        let ty = if has_sub { row.top() + 8.0 } else { row.center().y - g.size().y / 2.0 };
        painter.galley(pos2(x, ty), g, color);
        if has_sub {
            let mut job = egui::text::LayoutJob::simple_singleline(s.sub.clone(), style::mono(style::DATA), p.text_faint);
            job.wrap = egui::text::TextWrapping::truncate_at_width(w);
            let g = painter.layout_job(job);
            painter.galley(pos2(x, row.top() + 8.0 + 16.0 + 2.0), g, p.text_faint);
        }
        if let Some(g) = count {
            painter.galley(pos2(row.right() - 10.0 - g.size().x, row.center().y - g.size().y / 2.0), g, p.text_faint);
        }
        let resp = resp.on_hover_text(&s.tip);
        if resp.hovered() && !sel {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() && !sel {
            picked = Some(s.base);
        }
    }
    (picked, well.bottom())
}

/// The keys of the expanded diff's foot: each key cap, then what it does; returns where they end.
fn paint_hints(painter: &egui::Painter, left_center: egui::Pos2, hints: &[(&str, &str)], p: &style::Palette) -> f32 {
    let mut x = left_center.x;
    for (keys, what) in hints {
        x += kit::paint_kbd_text(painter, pos2(x, left_center.y), keys, p) + 6.0;
        let g = painter.layout_no_wrap(what.to_string(), egui::FontId::proportional(style::SMALL), p.text_faint);
        let w = g.size().x;
        painter.galley(pos2(x, left_center.y - g.size().y / 2.0), g, p.text_faint);
        x += w + 14.0;
    }
    x
}

/// How many rows the file list has (a folder new as a whole is one, its files when open).
fn file_row_count(r: &Review, filter: &str) -> usize {
    let q = filter.trim().to_lowercase();
    if !q.is_empty() {
        return r.files.iter().filter(|f| f.path.to_lowercase().contains(&q)).count();
    }
    let dirs = r.new_dirs.len();
    let files = r.files.iter().enumerate().filter(|(i, _)| r.dir_of.get(*i).copied().flatten().is_none_or(|d| !r.folded.contains(&d))).count();
    dirs + files
}

/// The box of a file row (in or out of the commit).
fn checkbox_rect(row: Rect, indent: f32) -> Rect {
    Rect::from_center_size(pos2(row.left() + 10.0 + indent + 7.0, row.center().y), vec2(14.0, 14.0))
}

/// A changed file's row, as [`paint_file_row`] draws it.
pub(super) struct FileRow<'a> {
    pub kind: ChangeKind,
    pub name: &'a str,
    /// Its folder, or where it was renamed from.
    pub sub: &'a str,
    pub adds: Option<u32>,
    pub dels: Option<u32>,
    pub binary: bool,
    /// Its box: in the commit, hovered (`None`: no box).
    pub check: Option<(bool, bool)>,
    /// Room for a box (rows line up when some have one).
    pub box_slot: bool,
    /// The agent that changed it.
    pub agent: Option<tc_core::agent::AgentKind>,
    /// Number of pending inline review comments on this file.
    pub comments: usize,
    pub selected: bool,
    pub hovered: bool,
    /// A worktree's file not committed yet: a dot after its name.
    pub loose: bool,
    pub indent: f32,
}

/// One changed file (30 high, radius 7): its box, the change's letter, the name, its folder in
/// mono, the agent's tile, + and −; selected on the accent's tint.
pub(super) fn paint_file_row(painter: &egui::Painter, rect: Rect, row: &FileRow, p: &style::Palette) {
    if row.selected {
        painter.rect_filled(rect, CornerRadius::same(style::RADIUS_ROW), p.accent_tint);
    } else if row.hovered {
        painter.rect_filled(rect, CornerRadius::same(style::RADIUS_ROW), p.hover);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + 10.0 + row.indent;
    if row.box_slot {
        if let Some((on, hovered)) = row.check {
            kit::paint_checkbox(painter, checkbox_rect(rect, row.indent), on, hovered, p);
        }
        x += 14.0 + 9.0;
    }
    let (letter, color) = change_letter(row.kind, p);
    painter.text(pos2(x, cy), Align2::LEFT_CENTER, letter, style::mono_semibold(style::DATA), color);
    x += 10.0 + 9.0;
    // From the right: − and +, then the agent.
    let mut right = rect.right() - 10.0;
    let small = style::mono(style::DATA);
    if row.binary {
        let g = painter.layout_no_wrap(t("binary").to_string(), small.clone(), p.text_faint);
        right -= g.size().x;
        painter.galley(pos2(right, cy - g.size().y / 2.0), g, p.text_faint);
        right -= 9.0;
    } else if let (Some(a), Some(d)) = (row.adds, row.dels) {
        for (text, c) in [(format!("−{d}"), p.err), (format!("+{a}"), p.ok)] {
            let g = painter.layout_no_wrap(text, small.clone(), c);
            right -= g.size().x;
            painter.galley(pos2(right, cy - g.size().y / 2.0), g, c);
            right -= 9.0;
        }
    }
    if let Some(k) = row.agent {
        right -= 16.0;
        kit::paint_agent_badge(painter, Rect::from_min_size(pos2(right, cy - 8.0), vec2(16.0, 16.0)), k, p);
        right -= 9.0;
    }
    if row.comments > 0 {
        let label = format!("{} {}", icons::CHAT_CENTERED_TEXT, row.comments);
        let g = painter.layout_no_wrap(label, style::mono(style::DATA), p.accent_text);
        let bw = g.size().x + 8.0;
        right -= bw;
        let br = Rect::from_min_size(pos2(right, cy - 8.5), vec2(bw, 17.0));
        painter.rect_filled(br, CornerRadius::same(4), p.accent_tint);
        painter.galley(pos2(br.left() + 4.0, cy - g.size().y / 2.0), g, p.accent_text);
        right -= 7.0;
    }
    let room = (right - x).max(10.0);
    let font = if row.selected { style::medium(style::BODY) } else { egui::FontId::proportional(style::BODY) };
    let dot = if row.loose { 10.0 } else { 0.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(row.name.to_string(), font, p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((room - dot).max(10.0));
    let g = painter.layout_job(job);
    let nw = g.size().x;
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
    x += nw;
    if row.loose {
        painter.circle_filled(pos2(x + 6.0, cy), 3.0, p.warn);
        x += dot;
    }
    if !row.sub.is_empty() && right - x - 9.0 > 24.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(row.sub.to_string(), small, p.text_faint);
        job.wrap = egui::text::TextWrapping::truncate_at_width(right - x - 9.0);
        let g = painter.layout_job(job);
        painter.galley(pos2(x + 9.0, cy - g.size().y / 2.0 + 0.5), g, p.text_faint);
    }
}

/// A folder new as a whole, in the file list: its caret, the folder, how many files, A.
#[allow(clippy::too_many_arguments)]
fn paint_folder_row(painter: &egui::Painter, rect: Rect, name: &str, count: usize, folded: bool, hovered: bool, box_slot: bool, p: &style::Palette) {
    if hovered {
        painter.rect_filled(rect, CornerRadius::same(style::RADIUS_ROW), p.hover);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + 10.0;
    if box_slot {
        x += 14.0 + 9.0;
    }
    painter.text(pos2(x + 5.0, cy), Align2::CENTER_CENTER, if folded { icons::CARET_RIGHT } else { icons::CARET_DOWN }, style::icon_font(10.0), p.text_faint);
    x += 10.0 + 6.0;
    painter.text(pos2(x + 7.0, cy), Align2::CENTER_CENTER, if folded { icons::FOLDER_SIMPLE } else { icons::FOLDER_OPEN }, style::icon_font(14.0), p.folder);
    x += 14.0 + 8.0;
    let a = painter.layout_no_wrap("A".to_string(), style::mono_semibold(style::DATA), p.ok);
    let right = rect.right() - 10.0 - a.size().x;
    painter.galley(pos2(right, cy - a.size().y / 2.0), a, p.ok);
    let mut job = egui::text::LayoutJob::simple_singleline(format!("{name}/"), egui::FontId::proportional(style::BODY), p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - 40.0 - x).max(20.0));
    let g = painter.layout_job(job);
    let nw = g.size().x;
    painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
    painter.text(pos2(x + nw + 8.0, cy), Align2::LEFT_CENTER, count.to_string(), style::mono(style::DATA), p.text_faint);
}

pub fn paint_share(painter: &egui::Painter, left_center: egui::Pos2, a: u32, d: u32, p: &style::Palette) {
    paint_bars(painter, left_center, a, d, p);
}

/// Five boxes: the share of added (green) and removed (red) lines, starting at `left_center`.
pub(super) fn paint_bars(painter: &egui::Painter, left_center: egui::Pos2, a: u32, d: u32, p: &style::Palette) {
    let total = (a + d).max(1) as f32;
    let na = ((a as f32 / total) * 5.0).round() as usize;
    let nd = (((d as f32 / total) * 5.0).round() as usize).min(5 - na.min(5));
    for i in 0..5 {
        let c = if i < na {
            p.ok
        } else if i < na + nd {
            p.err
        } else {
            p.subtle
        };
        let r = Rect::from_min_size(pos2(left_center.x + i as f32 * 8.0, left_center.y - 3.0), vec2(6.0, 6.0));
        painter.rect_filled(r, CornerRadius::same(2), c);
    }
}

/// What the two sides of Split are.
fn side_names(base: Base, branch: Option<&BranchView>, who: Option<&str>) -> (String, String) {
    let (before, now) = match base {
        Base::Branch => match branch {
            Some(b) if !b.fork.is_empty() => (format!("{} · {}", b.base, b.fork), Some(b.branch.clone())),
            Some(b) => (b.base.clone(), Some(b.branch.clone())),
            None => ("HEAD".to_string(), Some(t("not committed").to_string())),
        },
        Base::Run => (tf("when {} started", &[who.unwrap_or("")]), None),
        Base::Head => ("HEAD".to_string(), Some(t("not committed").to_string())),
    };
    let now = match now {
        Some(n) => tf("Now · {}", &[&n]),
        None => t("Now").to_string(),
    };
    (tf("Before · {}", &[&before]), now)
}

/// A worktree's branch above its files: where it goes, ahead / behind, its last commits.
/// Returns where the files start.
fn branch_summary(ui: &Ui, col: Rect, top: f32, b: &BranchView, p: &style::Palette) -> f32 {
    let x = col.left() + 14.0;
    let mut y = top + 2.0;
    let small = egui::FontId::proportional(style::SMALL);
    let painter = ui.painter();
    painter.text(pos2(x + 6.0, y + 9.0), Align2::CENTER_CENTER, icons::GIT_FORK, style::icon_font(13.0), p.text_faint);
    let mut job = egui::text::LayoutJob::default();
    job.append(&b.branch, 0.0, egui::TextFormat::simple(style::mono(style::MONO), p.text));
    job.append("→", 6.0, egui::TextFormat::simple(egui::FontId::proportional(style::SMALL), p.text_faint));
    job.append(&b.base, 6.0, egui::TextFormat::simple(style::mono(style::MONO), p.text));
    let counts = painter.layout_no_wrap(format!("↑{} ↓{}", b.ahead, b.behind), style::mono(style::DATA), if b.ahead > 0 { p.warn } else { p.text_faint });
    let cw = counts.size().x;
    job.wrap = egui::text::TextWrapping::truncate_at_width((col.right() - 14.0 - cw - 8.0 - (x + 18.0)).max(20.0));
    let g = painter.layout_job(job);
    painter.galley(pos2(x + 18.0, y + 9.0 - g.size().y / 2.0), g, p.text);
    let cc = if b.ahead > 0 { p.warn } else { p.text_faint };
    painter.galley(pos2(col.right() - 14.0 - cw, y + 9.0 - counts.size().y / 2.0), counts, cc);
    y += 18.0 + 6.0;
    const SHOWN: usize = 3;
    for c in b.commits.iter().take(SHOWN) {
        let hash = painter.layout_no_wrap(c.short.clone(), style::mono(style::DATA), p.accent_text);
        let hw = hash.size().x;
        painter.galley(pos2(x, y + 8.5 - hash.size().y / 2.0), hash, p.accent_text);
        let mut job = egui::text::LayoutJob::simple_singleline(c.subject.clone(), small.clone(), p.text_muted);
        job.wrap = egui::text::TextWrapping::truncate_at_width((col.right() - 14.0 - (x + hw + 7.0)).max(20.0));
        let g = painter.layout_job(job);
        painter.galley(pos2(x + hw + 7.0, y + 8.5 - g.size().y / 2.0), g, p.text_muted);
        y += 17.0;
    }
    if b.commits.len() > SHOWN {
        painter.text(pos2(x, y + 8.5), Align2::LEFT_CENTER, tf("{} more", &[&(b.commits.len() - SHOWN).to_string()]), small.clone(), p.text_faint);
        y += 17.0;
    }
    if b.commits.is_empty() {
        painter.text(pos2(x, y + 8.5), Align2::LEFT_CENTER, t("No commits yet."), small, p.text_faint);
        y += 17.0;
    }
    y += 6.0;
    painter.hline(col.x_range(), y + 0.5, Stroke::new(1.0, p.border));
    y + 8.0
}

/// How a diff's lines are set: their height, the size of their code, a line number's width.
pub(super) struct LineLook {
    pub(super) h: f32,
    pub(super) font: f32,
    pub(super) num_w: f32,
}

impl LineLook {
    /// Lines 20 high, Mono 12, numbers 30 wide.
    pub(super) const DIFF: LineLook = LineLook { h: 20.0, font: style::MONO, num_w: 30.0 };
}

/// For each line of a hunk, the line it replaced or that replaced it (a removed line and the
/// added line in the same place of the run that follows), for marking the words that changed.
pub(super) fn word_pairs(lines: &[tc_git::DiffLine]) -> Vec<Option<usize>> {
    let mut out = vec![None; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != LineKind::Removed {
            i += 1;
            continue;
        }
        let dels = lines[i..].iter().take_while(|l| l.kind == LineKind::Removed).count();
        let adds = lines[i + dels..].iter().take_while(|l| l.kind == LineKind::Added).count();
        for k in 0..dels.min(adds) {
            out[i + k] = Some(i + dels + k);
            out[i + dels + k] = Some(i + k);
        }
        i += dels + adds;
    }
    out
}

/// The part of `text` that differs from `other` (from the first difference to the last, out to
/// whole words), as a byte range; none when the lines have too little in common for it to help.
pub(super) fn changed_part(text: &str, other: &str) -> Option<std::ops::Range<usize>> {
    let text = text.trim_end_matches(['\n', '\r']);
    let other = other.trim_end_matches(['\n', '\r']);
    // Avoid multi-MB per-frame `Vec<char>` diff allocations on minified single-line files.
    if text.len() > 8_192 || other.len() > 8_192 {
        return None;
    }
    let a: Vec<(usize, char)> = text.char_indices().collect();
    let b: Vec<char> = other.chars().collect();
    let prefix = a.iter().zip(&b).take_while(|((_, x), y)| x == *y).count();
    let max_suffix = a.len().min(b.len()) - prefix;
    let suffix = a.iter().rev().zip(b.iter().rev()).take(max_suffix).take_while(|((_, x), y)| x == *y).count();
    let same = prefix + suffix;
    if a.is_empty() || same * 4 < a.len().max(b.len()) {
        return None;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut start = prefix;
    while start > 0 && word(a[start - 1].1) && start < a.len() && word(a[start].1) {
        start -= 1;
    }
    let mut end = a.len() - suffix;
    while end < a.len() && end > 0 && word(a[end].1) && word(a[end - 1].1) {
        end += 1;
    }
    if end <= start {
        return None;
    }
    let byte = |i: usize| a.get(i).map_or(text.len(), |(b, _)| *b);
    Some(byte(start)..byte(end))
}

/// A line of text in the middle of `rect`.
fn centered(ui: &Ui, rect: Rect, text: &str, color: Color32) {
    let g = ui.painter().layout(text.to_string(), egui::FontId::proportional(style::BODY), color, (rect.width() - 32.0).max(40.0));
    let sz = g.size();
    ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(pos2(rect.center().x - sz.x / 2.0, rect.center().y - sz.y / 2.0), g, color);
}

/// Why there is nothing to show: the empty state (an icon tile, a sentence, a line under it and
/// maybe a button with ⇥). Returns whether the button was clicked.
fn empty_state(ui: &mut Ui, rect: Rect, icon: &str, title: &str, sub: &str, button: Option<&str>) -> bool {
    let r = kit::empty_state_at(ui, rect, icon, title, sub, button.map(|b| (None, b, Some("⇥"))));
    #[cfg(debug_assertions)]
    if let Some(r) = &r {
        crate::devtest::record("review-show-head", r.rect);
    }
    r.is_some_and(|r| r.clicked())
}

/// Files under folders new as a whole are listed under one line per folder, folded away except
/// the one holding the selected file.
fn group_new_folders(r: &mut Review, folders: &[PathBuf]) {
    r.new_dirs.clear();
    r.dir_of = vec![None; r.files.len()];
    r.folded.clear();
    for (i, f) in r.files.iter().enumerate() {
        if f.kind != ChangeKind::Added {
            continue;
        }
        let full = r.root.join(&f.path);
        let Some(dir) = folders.iter().filter(|d| full.starts_with(d)).max_by_key(|d| d.as_os_str().len()) else { continue };
        let Ok(rel) = dir.strip_prefix(&r.root) else { continue };
        let name = rel.to_string_lossy().replace('\\', "/");
        let at = match r.new_dirs.iter().position(|(n, _)| *n == name) {
            Some(at) => at,
            None => {
                r.new_dirs.push((name, 0));
                r.new_dirs.len() - 1
            }
        };
        r.new_dirs[at].1 += 1;
        r.dir_of[i] = Some(at);
    }
    let open = r.dir_of.get(r.selected).copied().flatten();
    r.folded = (0..r.new_dirs.len()).filter(|d| Some(*d) != open).collect();
}

pub(super) fn change_letter(kind: ChangeKind, p: &style::Palette) -> (&'static str, Color32) {
    match kind {
        ChangeKind::Added => ("A", p.ok),
        ChangeKind::Modified => ("M", p.accent_text),
        ChangeKind::Deleted => ("D", p.err),
        ChangeKind::Renamed => ("R", p.info),
    }
}

/// The tints of a diff: added and removed rows, and the words that changed in them.
fn diff_tints(p: &style::Palette, dark: bool) -> [Color32; 4] {
    [
        style::soft(p.ok, if dark { 0.09 } else { 0.07 }),
        style::soft(p.err, if dark { 0.09 } else { 0.06 }),
        style::soft(p.ok, if dark { 0.20 } else { 0.15 }),
        style::soft(p.err, if dark { 0.20 } else { 0.14 }),
    ]
}

/// A hunk's header (28 high, on the accent's tint): its line ranges, then the function it is in;
/// the hunk in view (`nav`: the right edge in view) has ↑ ↓ at its right. Returns the step asked
/// for.
pub(super) fn paint_hunk_header(ui: &Ui, r: Rect, header: &str, p: &style::Palette, nav: Option<(f32, usize)>) -> Option<i32> {
    if !ui.is_rect_visible(r) {
        return None;
    }
    let painter = ui.painter();
    painter.rect_filled(r, CornerRadius::ZERO, p.accent_tint);
    let (ranges, context) = match header.match_indices("@@").nth(1) {
        Some((i, _)) => (&header[..i + 2], header[i + 2..].trim()),
        None => (header, ""),
    };
    let g = painter.layout_no_wrap(ranges.to_string(), style::mono(style::DATA), p.text_faint);
    let gw = g.size().x;
    painter.galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, p.text_faint);
    let ctx_right = nav.map_or(r.right() - 8.0, |(right, _)| right - 42.0);
    let ctx_x = r.left() + 12.0 + gw + 10.0;
    if !context.is_empty() && ctx_right > ctx_x + 20.0 {
        let mut cj = egui::text::LayoutJob::simple_singleline(context.to_string(), style::mono(style::DATA), p.text_muted);
        cj.wrap = egui::text::TextWrapping::truncate_at_width(ctx_right - ctx_x);
        let cg = painter.layout_job(cj);
        painter.galley(pos2(ctx_x, r.center().y - cg.size().y / 2.0), cg, p.text_muted);
    }
    let (right, hi) = nav?;
    let mut step = None;
    for (k, (icon, s, tip)) in [(icons::CARET_DOWN, 1, t("Next hunk   n")), (icons::CARET_UP, -1, t("Previous hunk   p"))].into_iter().enumerate() {
        let b = Rect::from_center_size(pos2(right - 8.0 - k as f32 * 18.0, r.center().y), vec2(16.0, 18.0));
        let resp = ui.interact(b, egui::Id::new(("review-hunk-nav", hi, k)), Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(b, CornerRadius::same(4), p.hover);
        }
        ui.painter().text(b.center(), Align2::CENTER_CENTER, icon, style::icon_font(12.0), if resp.hovered() { p.text } else { p.text_faint });
        if resp.on_hover_text(tip).clicked() {
            step = Some(s);
        }
    }
    step
}

/// Interactive inline-comment state passed into [`diff_view`] by the Changes review panel.
pub(super) struct DiffCommentsUi<'a> {
    pub project: ProjectId,
    pub path: &'a str,
    pub comments: &'a [DiffComment],
    pub draft: &'a mut Option<(ProjectId, DiffDraft)>,
    pub actions: Vec<CommentAction>,
    pub draft_rect: Rect,
}

pub(super) enum CommentAction {
    Start { side: DiffSide, line: u32, snippet: String },
    Edit(u64),
    Delete(u64),
    Save { editing: Option<u64>, side: DiffSide, line: u32, snippet: String, body: String },
    Cancel,
}

/// A diff's hunks in `rect`, scrolling (both ways when unified): each hunk's header (↑ ↓ on
/// hunk `nav` when there are several), then its lines, unified or side by side; `scroll_to`
/// brings a hunk into view. Returns the hunk step asked for with ↑ ↓ (0 for none).
#[allow(clippy::too_many_arguments)]
pub(super) fn diff_view(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    d: &FileDiff,
    path: &str,
    split: bool,
    split_ratio: Option<&mut f32>,
    nav: Option<usize>,
    scroll_to: Option<usize>,
    mut comments: Option<&mut DiffCommentsUi<'_>>,
) -> i32 {
    let p = style::pal(ui);
    let dark = ui.visuals().dark_mode;
    let syntax = crate::editor::syntax_for(std::path::Path::new(path));
    let look = LineLook::DIFF;
    let char_w = ui.fonts_mut(|f| f.glyph_width(&style::mono(look.font), '0'));
    let cur_split_ratio = split_ratio.as_deref().copied().unwrap_or(0.5).clamp(0.20, 0.80);
    let max_cols = if split {
        0
    } else {
        d.hunks.iter().flat_map(|h| h.lines.iter()).map(|l| l.text.chars().take(2_000).count()).max().unwrap_or(0)
    };
    let content_w = if split { rect.width() } else { rect.width().max(UNIFIED_CODE_X + max_cols as f32 * char_w + 16.0) };
    let card_w = (rect.width() - 28.0).max(200.0);
    let hunks = d.hunks.len();
    let mut step = 0;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        egui::ScrollArea::both().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let w = ui.available_width().max(content_w);
            for (hi, h) in d.hunks.iter().enumerate() {
                let (hr, _) = ui.allocate_exact_size(vec2(w, HUNK_H), Sense::hover());
                if scroll_to == Some(hi) {
                    ui.scroll_to_rect(hr, Some(egui::Align::Min));
                }
                // The hunk in view: ↑ ↓ to the one before and after.
                let here = nav.filter(|c| *c == hi && hunks > 1).map(|_| (hr.right().min(rect.right()) - 12.0, hi));
                if let Some(s) = paint_hunk_header(ui, hr, &h.header, &p, here) {
                    step = s;
                }
                if split {
                    paint_split(ui, w, card_w, cur_split_ratio, &h.lines, &syntax, dark, &p, &look, comments.as_deref_mut());
                } else {
                    let pairs = word_pairs(&h.lines);
                    for (li, l) in h.lines.iter().enumerate() {
                        let sense = if comments.is_some() { Sense::click() } else { Sense::hover() };
                        let (lr, resp) = ui.allocate_exact_size(vec2(w, look.h), sense);
                        let (side, line_no) = if l.kind == LineKind::Removed {
                            (DiffSide::Old, l.old_no.unwrap_or(1))
                        } else {
                            (DiffSide::New, l.new_no.or(l.old_no).unwrap_or(1))
                        };
                        if ui.is_rect_visible(lr) {
                            let hl = pairs[li].and_then(|o| changed_part(&l.text, &h.lines[o].text));
                            paint_line(ui, lr, l.kind, l.old_no, l.new_no, &l.text, &syntax, dark, &p, true, hl, &look);
                            if comments.is_some() {
                                #[cfg(debug_assertions)]
                                {
                                    let sc = if side == DiffSide::Old { "old" } else { "new" };
                                    crate::devtest::record(format!("diff-line:{sc}:{line_no}"), lr);
                                }
                                if resp.hovered() {
                                    let plus = Rect::from_min_size(pos2(lr.left() + 2.0, lr.center().y - 7.5), vec2(15.0, 15.0));
                                    ui.painter().rect_filled(plus, CornerRadius::same(4), p.accent);
                                    ui.painter().text(plus.center(), Align2::CENTER_CENTER, icons::PLUS, style::icon_font(10.0), Color32::WHITE);
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                            }
                        }
                        if let Some(c) = comments.as_deref_mut() {
                            if resp.clicked() {
                                let snippet: String = l.text.trim().chars().take(160).collect();
                                c.actions.push(CommentAction::Start { side, line: line_no, snippet });
                            }
                            paint_line_comments(ui, card_w, c, side, line_no, dark, &p);
                        }
                    }
                }
            }
            ui.add_space(12.0);
        });
    });
    if split
        && let Some(ratio) = split_ratio
        && rect.width() > 80.0
    {
        let div_x = rect.left() + (rect.width() * cur_split_ratio).floor();
        kit::vsplit_ratio(ui, ("diff-split-divider", path), div_x, rect.y_range(), rect.left(), rect.right(), ratio, 0.20, 0.80, 0.5);
    }
    step
}

/// Renders saved review comments and any active inline composer anchored at `(path, side, line)`.
fn paint_line_comments(
    ui: &mut Ui,
    card_w: f32,
    c: &mut DiffCommentsUi<'_>,
    side: DiffSide,
    line: u32,
    dark: bool,
    p: &style::Palette,
) {
    let matching: Vec<&DiffComment> = c
        .comments
        .iter()
        .filter(|item| item.path == c.path && item.side == side && item.line == line)
        .collect();
    let has_draft = c.draft.as_ref().is_some_and(|(pid, d)| {
        *pid == c.project && d.path == c.path && d.side == side && d.line == line
    });
    if matching.is_empty() && !has_draft {
        return;
    }
    ui.add_space(4.0);
    for item in matching {
        // Hide the read-only card while this comment is being edited inline right below.
        if c.draft.as_ref().is_some_and(|(pid, d)| *pid == c.project && d.editing == Some(item.id)) {
            continue;
        }
        egui::Frame::new()
            .fill(style::tint(p.accent, dark))
            .stroke(Stroke::new(1.0, p.accent))
            .corner_radius(CornerRadius::same(style::RADIUS))
            .outer_margin(egui::Margin { left: 12, right: 12, top: 3, bottom: 3 })
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((card_w - 20.0).max(180.0));
                    ui.horizontal(|ui| {
                        let tag = if side == DiffSide::Old {
                            format!("L{} (old)", item.line)
                        } else {
                            format!("L{}", item.line)
                        };
                        ui.label(RichText::new(icons::CHAT_CENTERED_TEXT).font(style::icon_font(12.0)).color(p.accent_text));
                        ui.label(RichText::new(tag).font(style::mono(style::DATA)).color(p.accent_text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kit::icon_button_ex(ui, icons::TRASH, t("Delete comment"), false, 20.0).clicked() {
                                c.actions.push(CommentAction::Delete(item.id));
                            }
                            if kit::icon_button_ex(ui, icons::PENCIL_SIMPLE, t("Edit comment"), false, 20.0).clicked() {
                                c.actions.push(CommentAction::Edit(item.id));
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.label(RichText::new(&item.body).size(style::SMALL).color(p.text));
                });
            });
    }
    if has_draft
        && let Some((_, d)) = c.draft.as_mut()
    {
        let mut do_save = false;
        let mut do_cancel = false;
        let card_resp = egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(1.0, p.accent))
            .corner_radius(CornerRadius::same(style::RADIUS))
            .outer_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 6 })
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    let inner_w = (card_w - 20.0).max(180.0);
                    ui.set_width(inner_w);
                    let heading = if side == DiffSide::Old {
                        tf("Comment on removed line {}", &[&line.to_string()])
                    } else {
                        tf("Comment on line {}", &[&line.to_string()])
                    };
                    ui.label(RichText::new(heading).font(style::medium(style::DATA)).color(p.accent_text));
                    ui.add_space(4.0);
                    let eid = egui::Id::new("review-comment-edit");
                    if d.focus {
                        d.focus = false;
                        ui.memory_mut(|m| m.request_focus(eid));
                    }
                    let edit = ui.add(
                        egui::TextEdit::multiline(&mut d.text)
                            .id(eid)
                            .desired_rows(2)
                            .desired_width(inner_w)
                            .hint_text(t("Write feedback for the agent… (⌘↵ save · Esc cancel)")),
                    );
                    #[cfg(debug_assertions)]
                    crate::devtest::record("review-comment-input", edit.rect);
                    let focused = edit.has_focus() || ui.memory(|m| m.has_focus(eid));
                    if focused {
                        let (cmd_enter, esc) = ui.input(|i| {
                            (
                                i.key_pressed(Key::Enter) && (i.modifiers.command || i.modifiers.ctrl),
                                i.key_pressed(Key::Escape),
                            )
                        });
                        if esc {
                            do_cancel = true;
                        } else if cmd_enter && !d.text.trim().is_empty() {
                            do_save = true;
                        }
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let can_save = !d.text.trim().is_empty();
                        ui.add_enabled_ui(can_save, |ui| {
                            let label = if d.editing.is_some() { t("Update") } else { t("Add comment") };
                            let save = kit::button_ex(ui, kit::Kind::Primary, None, label, true);
                            #[cfg(debug_assertions)]
                            crate::devtest::record("review-comment-save", save.rect);
                            if save.clicked() {
                                do_save = true;
                            }
                        });
                        let cancel = kit::button_ex(ui, kit::Kind::Ghost, None, t("Cancel"), true);
                        #[cfg(debug_assertions)]
                        crate::devtest::record("review-comment-cancel", cancel.rect);
                        if cancel.clicked() {
                            do_cancel = true;
                        }
                    });
                });
            });
        c.draft_rect = card_resp.response.rect;
        if do_save {
            c.actions.push(CommentAction::Save {
                editing: d.editing,
                side: d.side,
                line: d.line,
                snippet: d.snippet.clone(),
                body: d.text.clone(),
            });
        } else if do_cancel {
            c.actions.push(CommentAction::Cancel);
        }
    }
}

/// Where a unified line's code starts: 4, the old and new numbers (30 each, 8 apart), the sign.
const UNIFIED_CODE_X: f32 = 4.0 + 30.0 + 8.0 + 30.0 + 8.0 + 12.0 + 8.0;

/// One line of a diff (20 high): its numbers (old and new, or one in a split half), its sign
/// (unified), its code in syntax colours, on green or red when added or removed; `hl`: the words
/// that changed, on a stronger tint.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_line(ui: &Ui, r: Rect, kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str, syntax: &str, dark: bool, p: &style::Palette, both: bool, hl: Option<std::ops::Range<usize>>, look: &LineLook) {
    let painter = ui.painter_at(r.intersect(ui.clip_rect()));
    let [add_bg, del_bg, add_hl, del_hl] = diff_tints(p, dark);
    let (bg, hl_bg, sign, sc) = match kind {
        LineKind::Added => (add_bg, add_hl, "+", p.ok),
        LineKind::Removed => (del_bg, del_hl, "-", p.err),
        LineKind::Context => (Color32::TRANSPARENT, Color32::TRANSPARENT, "", p.text_faint),
    };
    painter.rect_filled(r, CornerRadius::ZERO, bg);
    let mono = style::mono(look.font);
    let num = style::mono(style::DATA);
    let mut x = r.left() + 4.0;
    if both {
        for n in [old, new] {
            if let Some(n) = n {
                painter.text(pos2(x + look.num_w, r.center().y), Align2::RIGHT_CENTER, n.to_string(), num.clone(), p.text_faint);
            }
            x += look.num_w + 8.0;
        }
        painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, sign, mono.clone(), sc);
        x += 12.0 + 8.0;
    } else {
        if let Some(n) = new.or(old) {
            painter.text(pos2(x + look.num_w, r.center().y), Align2::RIGHT_CENTER, n.to_string(), num, p.text_faint);
        }
        x += look.num_w + 10.0;
    }
    let plain = p.text;
    let mut job = egui::text::LayoutJob::default();
    let full_text = text.trim_end_matches(['\n', '\r']);
    // Guard against multi-MB minified diff lines (e.g. Draw.io HTML / bundled JS) that would
    // otherwise exceed wgpu's 256 MB vertex buffer limit and crash the app.
    const MAX_DIFF_CHARS: usize = 2_000;
    let (text, omitted_chars) = if full_text.len() > MAX_DIFF_CHARS {
        match full_text.char_indices().nth(MAX_DIFF_CHARS) {
            Some((cut, _)) => (&full_text[..cut], full_text[cut..].chars().count()),
            None => (full_text, 0),
        }
    } else {
        (full_text, 0)
    };
    let mut at = 0;
    for (c, piece) in crate::editor::line_colors(text, syntax, dark, plain).iter() {
        // A piece split where the changed words begin and end.
        let end = at + piece.len();
        let mut cuts = vec![at, end];
        if let Some(h) = &hl {
            for b in [h.start, h.end] {
                if b > at && b < end && piece.is_char_boundary(b - at) {
                    cuts.push(b);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let (s, e) = (w[0], w[1]);
            let on = hl.as_ref().is_some_and(|h| s >= h.start && e <= h.end);
            let format = egui::TextFormat { font_id: mono.clone(), color: *c, background: if on { hl_bg } else { Color32::TRANSPARENT }, ..Default::default() };
            job.append(&piece[s - at..e - at], 0.0, format);
        }
        at = end;
    }
    if omitted_chars > 0 {
        job.append(
            &format!("  … (+{omitted_chars} chars)"),
            0.0,
            egui::TextFormat::simple(mono, p.text_faint),
        );
    }
    let g = painter.layout_job(job);
    painter.galley(pos2(x, r.center().y - g.size().y / 2.0), g, plain);
}

/// A hunk side by side: removed lines at the left beside what replaced them at the right (the
/// words that changed marked), the side with no line on the hover fill.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_split(
    ui: &mut Ui,
    w: f32,
    card_w: f32,
    split_ratio: f32,
    lines: &[tc_git::DiffLine],
    syntax: &str,
    dark: bool,
    p: &style::Palette,
    look: &LineLook,
    mut comments: Option<&mut DiffCommentsUi<'_>>,
) {
    let mut rows: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        match lines[i].kind {
            LineKind::Context => {
                rows.push((Some(i), Some(i)));
                i += 1;
            }
            _ => {
                let dels = lines[i..].iter().take_while(|l| l.kind == LineKind::Removed).count();
                let adds = lines[i + dels..].iter().take_while(|l| l.kind == LineKind::Added).count();
                let n = dels.max(adds).max(1);
                for k in 0..n {
                    rows.push(((k < dels).then_some(i + k), (k < adds).then_some(i + dels + k)));
                }
                i += (dels + adds).max(1);
            }
        }
    }
    let half = (w * split_ratio.clamp(0.20, 0.80)).floor();
    for (ri, (l, rgt)) in rows.into_iter().enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(w, look.h), Sense::hover());
        let left = Rect::from_min_size(row.min, vec2(half, row.height()));
        let right = Rect::from_min_max(pos2(row.left() + half, row.top()), row.max);
        if ui.is_rect_visible(row) {
            let changed = |a: usize, b: Option<usize>| match b {
                Some(b) if lines[a].kind != LineKind::Context => changed_part(&lines[a].text, &lines[b].text),
                _ => None,
            };
            match l {
                Some(a) => {
                    let kind = if lines[a].kind == LineKind::Context { LineKind::Context } else { LineKind::Removed };
                    paint_line(ui, left, kind, lines[a].old_no, None, &lines[a].text, syntax, dark, p, false, changed(a, rgt), look);
                }
                None => {
                    ui.painter().rect_filled(left, CornerRadius::ZERO, p.hover);
                }
            }
            match rgt {
                Some(b) => {
                    let kind = if lines[b].kind == LineKind::Context { LineKind::Context } else { LineKind::Added };
                    paint_line(ui, right, kind, None, lines[b].new_no, &lines[b].text, syntax, dark, p, false, changed(b, l), look);
                }
                None => {
                    ui.painter().rect_filled(right, CornerRadius::ZERO, p.hover);
                }
            }
            ui.painter().vline(right.left(), row.y_range(), Stroke::new(1.0, p.border));
        }
        if let Some(c) = comments.as_deref_mut() {
            if let Some(a) = l
                && lines[a].kind == LineKind::Removed
                && let Some(old_no) = lines[a].old_no
            {
                let resp = ui.interact(left, egui::Id::new(("diff-split-l", ri, old_no)), Sense::click());
                if ui.is_rect_visible(left) && resp.hovered() {
                    let plus = Rect::from_min_size(pos2(left.left() + 2.0, left.center().y - 7.5), vec2(15.0, 15.0));
                    ui.painter().rect_filled(plus, CornerRadius::same(4), p.accent);
                    ui.painter().text(plus.center(), Align2::CENTER_CENTER, icons::PLUS, style::icon_font(10.0), Color32::WHITE);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    c.actions.push(CommentAction::Start {
                        side: DiffSide::Old,
                        line: old_no,
                        snippet: lines[a].text.trim().chars().take(160).collect(),
                    });
                }
                paint_line_comments(ui, card_w, c, DiffSide::Old, old_no, dark, p);
            }
            if let Some(b) = rgt
                && let Some(new_no) = lines[b].new_no
            {
                let resp = ui.interact(right, egui::Id::new(("diff-split-r", ri, new_no)), Sense::click());
                if ui.is_rect_visible(right) && resp.hovered() {
                    let plus = Rect::from_min_size(pos2(right.left() + 2.0, right.center().y - 7.5), vec2(15.0, 15.0));
                    ui.painter().rect_filled(plus, CornerRadius::same(4), p.accent);
                    ui.painter().text(plus.center(), Align2::CENTER_CENTER, icons::PLUS, style::icon_font(10.0), Color32::WHITE);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    c.actions.push(CommentAction::Start {
                        side: DiffSide::New,
                        line: new_no,
                        snippet: lines[b].text.trim().chars().take(160).collect(),
                    });
                }
                paint_line_comments(ui, card_w, c, DiffSide::New, new_no, dark, p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_inline_diff_comments_for_agent() {
        let comments = vec![
            DiffComment {
                id: 1,
                path: "src/auth.rs".into(),
                side: DiffSide::New,
                line: 42,
                snippet: "let tok = header.unwrap();".into(),
                body: "Avoid unwrap here.\nReturn Result instead.".into(),
            },
            DiffComment {
                id: 2,
                path: "src/session.rs".into(),
                side: DiffSide::Old,
                line: 18,
                snippet: "cleanup(`tmp`);".into(),
                body: "Make sure cleanup still runs on error.".into(),
            },
        ];
        let prompt = format_diff_comments_prompt(&comments);
        assert!(prompt.starts_with("Please address these code review comments:\n"));
        assert!(prompt.contains("1. `src/auth.rs:42`\n"));
        assert!(prompt.contains("   > `let tok = header.unwrap();`\n"));
        assert!(prompt.contains("   Avoid unwrap here.\n   Return Result instead.\n"));
        assert!(prompt.contains("2. `src/session.rs:18` (removed line)\n"));
        assert!(prompt.contains("   > `cleanup('tmp');`\n"));
    }
}
