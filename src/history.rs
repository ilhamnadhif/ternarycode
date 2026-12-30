//! Commit history browsing and GitHub/GitLab forge integration for the active project:
//! paginated `git log`, per-commit changed files and diffs, non-interactive `git fetch`,
//! and live open Pull Request / Merge Request listing via `gh` and `glab`.

pub(crate) mod ci;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tc_core::ProjectId;
use tc_git::history::{CommitEntry, LogPage};
use tc_git::ship::{GhError, IssueDetail, PrDetail, PushError, RemoteIssue, RemotePr};
use tc_git::{FileChange, FileDiff};

use crate::actions::Action;
use crate::app::{App, AppMsg};
use crate::i18n::{t, tf};

/// Active tab inside the History panel (`Commits | PRs | Issues`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryTab {
    #[default]
    Commits,
    PullRequests,
    Issues,
    Ci,
}

/// How many commits each page of `git log` loads.
pub const PAGE_SIZE: usize = 50;

/// Numbers background history jobs so stale responses from earlier projects/commits are dropped.
static WORK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_work() -> u64 {
    WORK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Active Commit History state for one project (shown inside the Code Editor stage).
pub struct History {
    pub project: ProjectId,
    pub root: PathBuf,
    pub commits: Vec<CommitEntry>,
    pub has_more: bool,
    pub branch: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
    /// Commit search is sent to Git. The other two tabs only filter their own lists.
    pub query: String,
    pr_query: String,
    issue_query: String,
    ci_query: String,
    pub(crate) ci: ci::Monitor,
    pub(crate) setup_terminal: Option<(tc_core::PaneId, Instant)>,
    /// Query that was sent to `git log` (empty = full branch history).
    pub active_query: String,
    pub selected: usize,
    pub files_loading: bool,
    pub files_error: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub files: Vec<FileChange>,
    pub selected_file: usize,
    pub diff: Option<FileDiff>,
    pub diff_error: Option<String>,
    pub split: bool,
    pub fetching: bool,
    pub tab: HistoryTab,
    pub open_prs: Vec<RemotePr>,
    pub prs_loading: bool,
    pub prs_signed_out: bool,
    pub selected_pr: usize,
    pub pr_detail: Option<PrDetail>,
    pub pr_detail_loading: bool,
    pub pr_detail_error: Option<String>,
    pub open_issues: Vec<RemoteIssue>,
    pub issues_loading: bool,
    pub issues_signed_out: bool,
    pub selected_issue: usize,
    pub issue_detail: Option<IssueDetail>,
    pub issue_detail_loading: bool,
    pub issue_detail_error: Option<String>,
    pub loaded_at: Option<Instant>,
    /// Resizable & collapsible History sub-pane layout state.
    pub list_width: f32,
    pub list_ratio: f32,
    /// Pixel width of the left changed-files column inside Commit Detail when wide enough.
    pub files_width: f32,
    /// `0.0` = auto-fit natural height up to 30% of available height; `> 0.0` = user-dragged ratio.
    pub files_ratio: f32,
    pub list_collapsed: bool,
    pub detail_collapsed: bool,
    pub files_collapsed: bool,
    load: u64,
    files_load: u64,
    diff_load: u64,
    prs_load: u64,
    pr_detail_load: u64,
    issues_load: u64,
    issue_detail_load: u64,
}

impl History {
    pub fn filter_text(&self) -> &str {
        match self.tab {
            HistoryTab::Commits => &self.query,
            HistoryTab::PullRequests => &self.pr_query,
            HistoryTab::Issues => &self.issue_query,
            HistoryTab::Ci => &self.ci_query,
        }
    }

    pub fn set_filter_text(&mut self, query: String) {
        match self.tab {
            HistoryTab::Commits => self.query = query,
            HistoryTab::PullRequests => self.pr_query = query,
            HistoryTab::Issues => self.issue_query = query,
            HistoryTab::Ci => self.ci_query = query,
        }
    }

    /// Responses from before setup must never supersede a fresh login check.
    pub(crate) fn invalidate_forge_requests(&mut self) {
        self.prs_load = next_work();
        self.issues_load = next_work();
        self.prs_loading = false;
        self.issues_loading = false;
        self.prs_signed_out = false;
        self.issues_signed_out = false;
        if self.ci.signed_out || self.ci.loading.is_some() {
            self.ci = Default::default();
        }
    }

    fn new(project: ProjectId, root: PathBuf, split: bool) -> Self {
        Self {
            project,
            root,
            commits: Vec::new(),
            has_more: false,
            branch: None,
            loading: true,
            loading_more: false,
            error: None,
            query: String::new(),
            pr_query: String::new(),
            issue_query: String::new(),
            ci_query: String::new(),
            ci: Default::default(),
            setup_terminal: None,
            active_query: String::new(),
            selected: 0,
            files_loading: false,
            files_error: None,
            from: None,
            to: None,
            files: Vec::new(),
            selected_file: 0,
            diff: None,
            diff_error: None,
            split,
            fetching: false,
            tab: HistoryTab::Commits,
            open_prs: Vec::new(),
            prs_loading: false,
            prs_signed_out: false,
            selected_pr: 0,
            pr_detail: None,
            pr_detail_loading: false,
            pr_detail_error: None,
            open_issues: Vec::new(),
            issues_loading: false,
            issues_signed_out: false,
            selected_issue: 0,
            issue_detail: None,
            issue_detail_loading: false,
            issue_detail_error: None,
            loaded_at: None,
            list_width: 380.0,
            list_ratio: 0.42,
            files_width: 240.0,
            files_ratio: 0.0,
            list_collapsed: false,
            detail_collapsed: false,
            files_collapsed: false,
            load: 0,
            files_load: 0,
            diff_load: 0,
            prs_load: 0,
            pr_detail_load: 0,
            issues_load: 0,
            issue_detail_load: 0,
        }
    }
}

/// Background messages delivered back to the UI thread for Commit History & Forge PRs/MRs.
pub enum HistoryMsg {
    Ci { load: u64, id: Option<u64>, result: Result<ci::Response, GhError> },
    Log {
        load: u64,
        root: PathBuf,
        append: bool,
        result: Result<LogPage, String>,
    },
    Files {
        load: u64,
        result: Result<(String, String, Vec<FileChange>), String>,
    },
    Diff {
        load: u64,
        file_idx: usize,
        result: Result<FileDiff, String>,
    },
    Fetched {
        project: ProjectId,
        remote: String,
        result: Result<(), PushError>,
    },
    OpenPrs {
        load: u64,
        result: Result<Vec<RemotePr>, GhError>,
    },
    PrDetail {
        load: u64,
        result: Result<PrDetail, GhError>,
    },
    OpenIssues {
        load: u64,
        result: Result<Vec<RemoteIssue>, GhError>,
    },
    IssueDetail {
        load: u64,
        result: Result<IssueDetail, GhError>,
    },
}

impl App {
    /// Opens Commit History in the Code Editor stage for the active project.
    pub fn open_history(&mut self) {
        let Some(pid) = self.active else { return };
        let Some(folder) = self.project(pid).map(|p| p.path.clone()) else { return };
        self.exit_zen_mode();
        self.review_close = false;
        self.drawer_maximized = false;
        if let Some(p) = self.project_mut(pid) {
            p.panel.rail = Some(crate::project::RightRail::History);
            p.open_stage_tool(crate::project::StageTool::HistoryDetail);
        }
        self.show_focus();
        self.ship_want_facts(pid);

        let same = self.history.as_ref().is_some_and(|h| h.project == pid);
        if !same {
            self.history = Some(History::new(pid, folder, self.review_split));
        }
        self.history_reload(false);
        self.history_load_open_prs();
        self.history_load_open_issues();
    }

    /// Refreshes open Commit History when terminal git operations change the repository (throttled).
    pub fn history_git_changed(&mut self, project: ProjectId) {
        let should_reload = self.history.as_ref().is_some_and(|h| {
            h.project == project
                && !h.loading
                && !h.loading_more
                && h.loaded_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        });
        if should_reload {
            self.history_reload(false);
        }
    }

    // Watch the dedicated shell, never its text (login may contain secrets).
    // Shells without OSC 133 marks fall back to foreground process detection.
    fn history_setup_tick(&mut self) {
        let Some(h) = self.history.as_mut() else { return };
        let Some((id, started)) = h.setup_terminal else { return };
        if let Some(pane) = self.panes.get(&id).filter(|p| p.project == h.project && p.alive()) {
            let elapsed = started.elapsed();
            let finished = !pane.has_pending_command() && (pane.cmd_done_seq != pane.typed_cmd_seq
                || (!pane.tracker.shell_marks && elapsed >= Duration::from_secs(3)
                    && matches!(pane.tracker.fg, tc_core::status::Foreground::Shell)));
            if !finished && elapsed < Duration::from_secs(600) {
                self.ctx.request_repaint_after(Duration::from_secs(1));
                return;
            }
        }
        h.setup_terminal = None;
        let pid = h.project;
        self.ship_probe(pid, true);
    }

    /// Keeps Commit History synced with the active project: follows automatically when switching
    /// projects while the History right rail is open, or reloads when returning to a project
    /// whose right rail / Center Stage History tab wants History.
    pub fn history_follow(&mut self) {
        let Some(pid) = self.active else {
            self.history = None;
            return;
        };
        if self.history.as_ref().is_some_and(|h| h.project == pid) {
            self.history_setup_tick();
            return;
        }
        let prev_rail_history = self
            .history
            .as_ref()
            .and_then(|h| self.project(h.project))
            .is_some_and(|p| p.panel.rail == Some(crate::project::RightRail::History));
        if prev_rail_history {
            self.open_history();
            return;
        }
        let wants = self.project(pid).is_some_and(|p| {
            p.panel.rail == Some(crate::project::RightRail::History)
                || p.stage_view == crate::project::StageView::HistoryDetail
        });
        if !wants {
            self.history = None;
            return;
        }
        let Some(folder) = self.project(pid).map(|p| p.path.clone()) else { return };
        self.ship_want_facts(pid);
        self.history = Some(History::new(pid, folder, self.review_split));
        self.history_reload(false);
        self.history_load_open_prs();
        self.history_load_open_issues();
    }

    /// Loads (or appends the next page of) git commits off the UI thread.
    pub fn history_reload(&mut self, append: bool) {
        let Some((pid, fallback_root)) = self.history.as_ref().map(|h| (h.project, h.root.clone())) else {
            return;
        };
        let folder = self.project(pid).map(|p| p.path.clone()).unwrap_or(fallback_root);
        let remote = self
            .ship
            .get(&pid)
            .and_then(|s| s.facts.as_ref())
            .and_then(|f| f.remote.as_ref())
            .map(|r| r.name.clone());
        let Some(h) = self.history.as_mut() else { return };
        if append && (h.loading || h.loading_more) {
            return;
        }
        let skip = if append { h.commits.len() } else { 0 };
        let query = if append { h.active_query.clone() } else { h.query.trim().to_string() };
        let load = next_work();
        h.load = load;
        if !append {
            h.active_query = query.clone();
        }
        if append {
            h.loading_more = true;
        } else {
            h.loading = true;
            h.error = None;
        }
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let result = match tc_git::repo_root(&folder) {
                Some(root) => {
                    let q = (!query.is_empty()).then_some(query.as_str());
                    let r = tc_git::history::log(&root, PAGE_SIZE, skip, q, remote.as_deref());
                    (root, r)
                }
                None => (folder, Err(t("Not a git repository.").to_string())),
            };
            let _ = tx.send(AppMsg::History(HistoryMsg::Log {
                load,
                root: result.0,
                append,
                result: result.1,
            }));
            ctx.request_repaint();
        });
    }

    /// Selects commit `idx` and loads its changed files off the UI thread.
    pub fn history_select_commit(&mut self, idx: usize) {
        let Some(h) = self.history.as_mut() else { return };
        let Some(commit) = h.commits.get(idx) else { return };
        let hash = commit.hash.clone();
        let root = h.root.clone();
        let load = next_work();
        h.selected = idx;
        h.files_load = load;
        h.diff_load = 0;
        h.files_loading = true;
        h.files_error = None;
        h.from = None;
        h.to = None;
        h.files.clear();
        h.selected_file = 0;
        h.diff = None;
        h.diff_error = None;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let result = tc_git::history::commit_files(&root, &hash);
            let _ = tx.send(AppMsg::History(HistoryMsg::Files { load, result }));
            ctx.request_repaint();
        });
    }

    /// Selects file `idx` inside the currently inspected commit and loads its diff off-thread.
    pub fn history_select_file(&mut self, idx: usize) {
        let Some(h) = self.history.as_mut() else { return };
        let (Some(from), Some(to), Some(file)) = (h.from.clone(), h.to.clone(), h.files.get(idx).cloned()) else {
            return;
        };
        let root = h.root.clone();
        let load = next_work();
        h.selected_file = idx;
        h.diff_load = load;
        h.diff = None;
        h.diff_error = None;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let result = tc_git::history::commit_file_diff(&root, &from, &to, &file.path, file.old_path.as_deref());
            let _ = tx.send(AppMsg::History(HistoryMsg::Diff {
                load,
                file_idx: idx,
                result,
            }));
            ctx.request_repaint();
        });
    }

    /// Runs `git fetch --prune` for the project's configured remote off the UI thread.
    pub fn history_fetch(&mut self) {
        let Some(h) = self.history.as_mut() else { return };
        if h.fetching {
            return;
        }
        let project = h.project;
        let root = h.root.clone();
        let remote = self
            .ship
            .get(&project)
            .and_then(|s| s.facts.as_ref())
            .and_then(|f| f.remote.as_ref())
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "origin".into());
        let path = self.lsp.path_env.clone();
        h.fetching = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let result = tc_git::history::fetch(&root, &remote, path.as_deref());
            let _ = tx.send(AppMsg::History(HistoryMsg::Fetched { project, remote, result }));
            ctx.request_repaint();
        });
    }

    /// Loads open Pull Requests (GitHub via `gh`) or Merge Requests (GitLab via `glab`).
    pub fn history_load_open_prs(&mut self) {
        let Some(h) = self.history.as_mut() else { return };
        let pid = h.project;
        let Some(s) = self.ship.get(&pid) else { return };
        let Some(web) = s.facts.as_ref().and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone()) else {
            return;
        };
        let Some(cli) = crate::ship::cli_for(Some(&web), &s.gh, &s.glab).cloned() else {
            return;
        };
        let root = s.root.clone().unwrap_or_else(|| h.root.clone());
        let path = self.lsp.path_env.clone();
        let load = next_work();
        h.prs_load = load;
        h.prs_loading = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let result = tc_git::ship::list_requests(&cli, &root, &web, 15, path.as_deref());
            let _ = tx.send(AppMsg::History(HistoryMsg::OpenPrs { load, result }));
            ctx.request_repaint();
        });
    }

    /// Loads open Issues (GitHub via `gh` or GitLab via `glab`).
    pub fn history_load_open_issues(&mut self) {
        let Some(h) = self.history.as_mut() else { return };
        let pid = h.project;
        let Some(s) = self.ship.get(&pid) else { return };
        let Some(web) = s.facts.as_ref().and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone()) else {
            return;
        };
        let Some(cli) = crate::ship::cli_for(Some(&web), &s.gh, &s.glab).cloned() else {
            return;
        };
        let root = s.root.clone().unwrap_or_else(|| h.root.clone());
        let path = self.lsp.path_env.clone();
        let load = next_work();
        h.issues_load = load;
        h.issues_loading = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let result = tc_git::ship::list_issues(&cli, &root, &web, 25, path.as_deref());
            let _ = tx.send(AppMsg::History(HistoryMsg::OpenIssues { load, result }));
            ctx.request_repaint();
        });
    }

    /// Selects open PR `idx` and loads its description + inline review comments off-thread.
    pub fn history_select_pr(&mut self, idx: usize) {
        let Some((pid, number, root_fallback)) = self.history.as_ref().and_then(|h| Some((h.project, h.open_prs.get(idx)?.number, h.root.clone()))) else {
            return;
        };
        let Some(s) = self.ship.get(&pid) else { return };
        let Some(web) = s.facts.as_ref().and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone()) else {
            return;
        };
        let Some(cli) = crate::ship::cli_for(Some(&web), &s.gh, &s.glab).cloned() else {
            return;
        };
        let root = s.root.clone().unwrap_or(root_fallback);
        let path = self.lsp.path_env.clone();
        let load = next_work();
        if let Some(h) = self.history.as_mut() {
            h.selected_pr = idx;
            h.pr_detail_load = load;
            h.pr_detail = None;
            h.pr_detail_loading = true;
            h.pr_detail_error = None;
        }
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let result = tc_git::ship::pr_detail(&cli, &root, &web, number, path.as_deref());
            let _ = tx.send(AppMsg::History(HistoryMsg::PrDetail { load, result }));
            ctx.request_repaint();
        });
    }

    /// Selects open Issue `idx` and loads its body + comments off-thread.
    pub fn history_select_issue(&mut self, idx: usize) {
        let Some((pid, number, root_fallback)) = self.history.as_ref().and_then(|h| Some((h.project, h.open_issues.get(idx)?.number, h.root.clone()))) else {
            return;
        };
        let Some(s) = self.ship.get(&pid) else { return };
        let Some(web) = s.facts.as_ref().and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone()) else {
            return;
        };
        let Some(cli) = crate::ship::cli_for(Some(&web), &s.gh, &s.glab).cloned() else {
            return;
        };
        let root = s.root.clone().unwrap_or(root_fallback);
        let path = self.lsp.path_env.clone();
        let load = next_work();
        if let Some(h) = self.history.as_mut() {
            h.selected_issue = idx;
            h.issue_detail_load = load;
            h.issue_detail = None;
            h.issue_detail_loading = true;
            h.issue_detail_error = None;
        }
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let result = tc_git::ship::issue_detail(&cli, &root, &web, number, path.as_deref());
            let _ = tx.send(AppMsg::History(HistoryMsg::IssueDetail { load, result }));
            ctx.request_repaint();
        });
    }

    /// Launches a fresh git worktree + preferred AI agent pre-seeded with `prompt` (for 1-click
    /// "Fix in worktree" on GitHub/GitLab Issues and PR review comments).
    pub fn history_fix_in_worktree(&mut self, project: ProjectId, slug: String, preferred_base: Option<String>, prompt: String) {
        let Some(root_id) = self.root_project(project).map(|p| p.id) else { return };
        let Some(root_proj) = self.project(root_id) else { return };
        let root_path = root_proj.path.clone();
        let preset_id = root_proj
            .preset
            .clone()
            .filter(|id| self.run_agent_presets().iter().any(|p| p.id == *id))
            .or_else(|| self.run_agent_presets().into_iter().next().map(|p| p.id));
        let Some(preset_id) = preset_id else {
            self.toast_err(t("Configure an agent preset first.").to_string());
            return;
        };
        // Pick a non-colliding worktree slug (`issue-42-fix-login`, `issue-42-fix-login-2`…).
        let name = if self.worktree_name_problem(root_id, &slug).is_none() {
            slug
        } else {
            (2..1000)
                .map(|n| format!("{slug}-{n}"))
                .find(|cand| self.worktree_name_problem(root_id, cand).is_none())
                .unwrap_or_else(|| self.suggest_worktree_name(root_id, &slug))
        };
        // PR heads may be from a fork. Never substitute a local namesake or default branch.
        let base = match preferred_base {
            Some(oid) if matches!(oid.len(), 40 | 64) && oid.bytes().all(|c| c.is_ascii_hexdigit()) => oid,
            Some(_) => {
                self.toast_err(t("Cannot identify the pull request commit. Refresh and try again.").into());
                return;
            }
            None => {
                let configured = self.worktree_facts.get(&root_path).and_then(Option::as_ref)
                    .and_then(|f| f.repo_config.as_ref()?.base.as_ref().filter(|b| f.branches.contains(*b)).cloned());
                let Some(branch) = configured.or_else(|| tc_git::worktree::current_branch(&root_path)) else {
                    self.toast_err(t("Check out a branch first.").into());
                    return;
                };
                branch
            }
        };
        self.create_worktree(root_id, Some(preset_id), name, base, None, None, Some(prompt), None);
    }

    /// Handles background messages from [`HistoryMsg`].
    pub fn on_history_msg(&mut self, msg: HistoryMsg) {
        match msg {
            HistoryMsg::Ci { load, id, result } => {
                if let Some(h) = self.history.as_mut() { h.ci.receive(load,id,result); }
            }
            HistoryMsg::Log { load, root, append, result } => {
                let Some(h) = self.history.as_mut() else { return };
                if h.load != load {
                    return;
                }
                h.root = root;
                h.loading = false;
                h.loading_more = false;
                h.loaded_at = Some(Instant::now());
                match result {
                    Ok(page) => {
                        h.error = None;
                        h.branch = page.branch;
                        h.has_more = page.has_more;
                        if append {
                            h.commits.extend(page.commits);
                        } else {
                            let prev_hash = h.commits.get(h.selected).map(|c| c.hash.clone());
                            let had_files = !h.files.is_empty() && h.files_error.is_none();
                            h.commits = page.commits;
                            let next_sel = prev_hash
                                .as_deref()
                                .and_then(|hash| h.commits.iter().position(|c| c.hash == hash))
                                .unwrap_or(0);
                            if !h.commits.is_empty() {
                                let same_commit = prev_hash.as_deref() == Some(h.commits[next_sel].hash.as_str());
                                if same_commit && had_files {
                                    h.selected = next_sel;
                                } else {
                                    self.history_select_commit(next_sel);
                                }
                            } else {
                                h.selected = 0;
                                h.files_load = 0;
                                h.diff_load = 0;
                                h.from = None;
                                h.to = None;
                                h.files.clear();
                                h.selected_file = 0;
                                h.files_error = None;
                                h.diff = None;
                                h.diff_error = None;
                                h.files_loading = false;
                            }
                        }
                    }
                    Err(e) => {
                        if !append {
                            h.commits.clear();
                            h.selected = 0;
                            h.files_load = 0;
                            h.diff_load = 0;
                            h.from = None;
                            h.to = None;
                            h.files.clear();
                            h.selected_file = 0;
                            h.files_error = None;
                            h.diff = None;
                            h.diff_error = None;
                            h.files_loading = false;
                        }
                        h.error = Some(e);
                    }
                }
            }
            HistoryMsg::Files { load, result } => {
                let Some(h) = self.history.as_mut() else { return };
                if h.files_load != load {
                    return;
                }
                h.files_loading = false;
                match result {
                    Ok((from, to, files)) => {
                        h.from = Some(from);
                        h.to = Some(to);
                        h.files = files;
                        h.files_error = None;
                        if !h.files.is_empty() {
                            self.history_select_file(0);
                        }
                    }
                    Err(e) => {
                        h.files_error = Some(e);
                    }
                }
            }
            HistoryMsg::Diff { load, file_idx, result } => {
                let Some(h) = self.history.as_mut() else { return };
                if h.diff_load != load || h.selected_file != file_idx {
                    return;
                }
                match result {
                    Ok(d) => {
                        h.diff = Some(d);
                        h.diff_error = None;
                    }
                    Err(e) => {
                        h.diff = None;
                        h.diff_error = Some(e);
                    }
                }
            }
            HistoryMsg::Fetched { project, remote, result } => {
                if let Some(h) = self.history.as_mut().filter(|h| h.project == project) {
                    h.fetching = false;
                }
                match result {
                    Ok(()) => {
                        self.toast_ok(t("Fetched latest changes from remote.").to_string());
                        self.ship_load(project);
                        self.refresh_git(project);
                        if self.history.as_ref().is_some_and(|h| h.project == project) {
                            self.history_reload(false);
                            self.history_load_open_prs();
                            self.history_load_open_issues();
                        }
                    }
                    Err(PushError::Credentials(_)) => {
                        let Some(p) = self.project(project) else { return };
                        let cmd = format!("git -C {} fetch --prune {}", crate::ship::quote(&p.path.to_string_lossy()), crate::ship::quote(&remote));
                        self.toast_with(
                            crate::app::ToastKind::Warn,
                            t("Fetch needs credentials — run git fetch in a terminal.").to_string(),
                            Some((t("Run in Terminal").to_string(), Action::TypeInTerminal(cmd))),
                        );
                    }
                    Err(e) => {
                        self.toast_err(tf("Fetch failed: {}", &[&crate::ship::last_lines(e.output(), 2)]));
                    }
                }
            }
            HistoryMsg::OpenPrs { load, result } => {
                let mut auto_select_pr = false;
                if let Some(h) = self.history.as_mut() {
                    if h.prs_load != load {
                        return;
                    }
                    h.prs_loading = false;
                    h.prs_signed_out = matches!(result, Err(GhError::SignedOut(_)));
                    if !matches!(result, Err(GhError::Failed(_))) {
                        h.pr_detail_load = 0;
                        h.pr_detail = None;
                        h.pr_detail_error = None;
                        h.pr_detail_loading = false;
                    }
                    match result {
                        Ok(prs) => {
                            let old = h.open_prs.get(h.selected_pr).map(|v| v.number);
                            h.selected_pr = prs.iter().position(|v| Some(v.number) == old).unwrap_or(0);
                            h.open_prs = prs;
                            if h.tab == HistoryTab::PullRequests && !h.open_prs.is_empty() && h.pr_detail.is_none() {
                                auto_select_pr = true;
                            }
                        }
                        Err(GhError::SignedOut(_)) => {
                            h.open_prs.clear();
                        }
                        Err(GhError::Failed(e)) => self.toast_err(tf("PR refresh failed: {}", &[&crate::ship::last_lines(&e, 2)])),
                    }
                }
                if auto_select_pr
                    && let Some(idx) = self.history.as_ref().map(|h| h.selected_pr)
                {
                    self.history_select_pr(idx);
                }
            }
            HistoryMsg::PrDetail { load, result } => {
                let Some(h) = self.history.as_mut() else { return };
                if h.pr_detail_load != load {
                    return;
                }
                h.pr_detail_loading = false;
                match result {
                    Ok(detail) => {
                        h.pr_detail = Some(detail);
                        h.pr_detail_error = None;
                    }
                    Err(GhError::SignedOut(s) | GhError::Failed(s)) => {
                        h.pr_detail = None;
                        h.pr_detail_error = Some(crate::ship::last_lines(&s, 2));
                    }
                }
            }
            HistoryMsg::OpenIssues { load, result } => {
                let mut auto_select_issue = false;
                if let Some(h) = self.history.as_mut() {
                    if h.issues_load != load {
                        return;
                    }
                    h.issues_loading = false;
                    h.issues_signed_out = matches!(result, Err(GhError::SignedOut(_)));
                    if !matches!(result, Err(GhError::Failed(_))) {
                        h.issue_detail_load = 0;
                        h.issue_detail = None;
                        h.issue_detail_error = None;
                        h.issue_detail_loading = false;
                    }
                    match result {
                        Ok(issues) => {
                            let old = h.open_issues.get(h.selected_issue).map(|v| v.number);
                            h.selected_issue = issues.iter().position(|v| Some(v.number) == old).unwrap_or(0);
                            h.open_issues = issues;
                            if h.tab == HistoryTab::Issues && !h.open_issues.is_empty() && h.issue_detail.is_none() {
                                auto_select_issue = true;
                            }
                        }
                        Err(GhError::SignedOut(_)) => {
                            h.open_issues.clear();
                        }
                        Err(GhError::Failed(e)) => self.toast_err(tf("Issue refresh failed: {}", &[&crate::ship::last_lines(&e, 2)])),
                    }
                }
                if auto_select_issue
                    && let Some(idx) = self.history.as_ref().map(|h| h.selected_issue)
                {
                    self.history_select_issue(idx);
                }
            }
            HistoryMsg::IssueDetail { load, result } => {
                let Some(h) = self.history.as_mut() else { return };
                if h.issue_detail_load != load {
                    return;
                }
                h.issue_detail_loading = false;
                match result {
                    Ok(detail) => {
                        h.issue_detail = Some(detail);
                        h.issue_detail_error = None;
                    }
                    Err(GhError::SignedOut(s) | GhError::Failed(s)) => {
                        h.issue_detail = None;
                        h.issue_detail_error = Some(crate::ship::last_lines(&s, 2));
                    }
                }
            }
        }
    }
}

/// Builds a valid, compact worktree slug from an issue/PR prefix, number, and title
/// (e.g. `issue-42-fix-login-crash`).
pub fn slugify_worktree_topic(prefix: &str, number: u64, title: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            dash = false;
            if slug.len() >= 28 {
                break;
            }
        } else if !slug.is_empty() && !dash {
            slug.push('-');
            dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("{prefix}-{number}")
    } else {
        format!("{prefix}-{number}-{slug}")
    }
}

/// Formats a GitHub/GitLab issue into a self-contained prompt for a new agent worktree.
pub fn format_issue_worktree_prompt(issue: &IssueDetail) -> String {
    let mut out = format!("Please investigate and fix issue #{}: {}\n", issue.number, issue.title);
    if !issue.url.is_empty() {
        out.push_str(&format!("URL: {}\n", issue.url));
    }
    if !issue.labels.is_empty() {
        out.push_str(&format!("Labels: {}\n", issue.labels.join(", ")));
    }
    let body = issue.body.trim();
    if !body.is_empty() {
        out.push_str("\n## Description\n");
        let clipped: String = body.chars().take(6_000).collect();
        out.push_str(&clipped);
        out.push('\n');
    }
    if !issue.comments.is_empty() {
        out.push_str("\n## Comments\n");
        for c in issue.comments.iter().take(12) {
            let who = if c.author.is_empty() { "commenter" } else { c.author.as_str() };
            let text: String = c.body.trim().chars().take(1_200).collect();
            out.push_str(&format!("\n- @{who}:\n  {}\n", text.replace('\n', "\n  ")));
        }
    }
    out.push_str("\nInspect the codebase, implement a clean fix with tests, and verify everything passes.\n");
    out
}

/// Formats a Pull Request's review comments and discussion into an agent prompt for a new worktree.
pub fn format_pr_comments_worktree_prompt(pr: &PrDetail) -> String {
    let mut out = format!("Please address the review feedback on PR #{}: {}\n", pr.number, pr.title);
    if !pr.url.is_empty() {
        out.push_str(&format!("URL: {}\n", pr.url));
    }
    if !pr.branch.is_empty() {
        out.push_str(&format!("Branch: {} -> {}\n", pr.branch, pr.base));
    }
    if !pr.review_comments.is_empty() {
        out.push_str("\n## Inline Review Comments\n");
        for (i, c) in pr.review_comments.iter().take(25).enumerate() {
            let loc = match c.line {
                Some(n) => format!("{}:{n}", c.path),
                None => c.path.clone(),
            };
            let who = if c.author.is_empty() { "reviewer" } else { c.author.as_str() };
            let text: String = c.body.trim().chars().take(1_200).collect();
            out.push_str(&format!("\n{}. `{loc}` (@{who}):\n   {}\n", i + 1, text.replace('\n', "\n   ")));
        }
    }
    if !pr.comments.is_empty() {
        out.push_str("\n## PR Discussion Comments\n");
        for c in pr.comments.iter().take(10) {
            let who = if c.author.is_empty() { "reviewer" } else { c.author.as_str() };
            let text: String = c.body.trim().chars().take(1_000).collect();
            out.push_str(&format!("\n- @{who}:\n  {}\n", text.replace('\n', "\n  ")));
        }
    }
    if pr.review_comments.is_empty() && pr.comments.is_empty() && !pr.body.trim().is_empty() {
        out.push_str("\n## PR Description\n");
        let clipped: String = pr.body.trim().chars().take(4_000).collect();
        out.push_str(&clipped);
        out.push('\n');
    }
    out.push_str("\nImplement the requested changes, run tests, and verify everything passes.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_git::ship::{IssueComment, PrReviewComment};

    #[test]
    fn setup_invalidates_inflight_lists_so_refresh_can_start() {
        let mut h = History::new(1, PathBuf::new(), false);
        h.prs_load = next_work();
        h.issues_load = next_work();
        h.prs_loading = true;
        h.issues_loading = true;
        h.prs_signed_out = true;
        h.issues_signed_out = true;
        h.ci.loading = Some(next_work());
        let old = (h.prs_load, h.issues_load);
        h.invalidate_forge_requests();
        assert_ne!(h.prs_load, old.0);
        assert_ne!(h.issues_load, old.1);
        assert!(!h.prs_loading && !h.issues_loading && h.ci.loading.is_none());
        assert!(!h.prs_signed_out && !h.issues_signed_out);
    }

    #[test]
    fn history_filters_are_local_to_each_tab() {
        let mut h = History::new(1, PathBuf::new(), false);
        h.set_filter_text("subject".into());
        h.tab = HistoryTab::Issues;
        assert!(h.filter_text().is_empty());
        h.set_filter_text("issue".into());
        h.tab = HistoryTab::PullRequests;
        assert!(h.filter_text().is_empty());
        h.set_filter_text("review".into());
        h.tab = HistoryTab::Commits;
        assert_eq!(h.filter_text(), "subject");
    }

    #[test]
    fn slugifies_issue_and_pr_worktree_names() {
        assert_eq!(slugify_worktree_topic("issue", 42, "Fix: Login crash (OAuth)!"), "issue-42-fix-login-crash-oauth");
        assert_eq!(slugify_worktree_topic("pr", 7, "   "), "pr-7");
        let long = slugify_worktree_topic("issue", 100, "A very long issue title that exceeds twenty eight characters easily");
        assert!(tc_git::worktree::valid_branch(&long), "{long}");
    }

    #[test]
    fn formats_issue_and_pr_worktree_prompts() {
        let issue = IssueDetail {
            number: 42,
            title: "Crash on empty token".into(),
            url: "https://github.com/acme/app/issues/42".into(),
            author: "ada".into(),
            labels: vec!["bug".into()],
            body: "Repro steps here.".into(),
            comments: vec![IssueComment {
                author: "bob".into(),
                body: "Confirmed on macOS.".into(),
                created_at: String::new(),
            }],
        };
        let ip = format_issue_worktree_prompt(&issue);
        assert!(ip.contains("issue #42: Crash on empty token"));
        assert!(ip.contains("Labels: bug"));
        assert!(ip.contains("@bob:\n  Confirmed on macOS."));

        let pr = PrDetail {
            head_oid: String::new(),
            number: 19,
            title: "Refactor auth".into(),
            url: "https://github.com/acme/app/pull/19".into(),
            branch: "feat/auth".into(),
            base: "main".into(),
            author: "ada".into(),
            body: String::new(),
            comments: vec![],
            review_comments: vec![PrReviewComment {
                author: "lead".into(),
                path: "src/auth.rs".into(),
                line: Some(88),
                body: "Use `?` instead of unwrap.".into(),
                created_at: String::new(),
            }],
        };
        let pp = format_pr_comments_worktree_prompt(&pr);
        assert!(pp.contains("PR #19: Refactor auth"));
        assert!(pp.contains("`src/auth.rs:88` (@lead)"));
        assert!(pp.contains("Use `?` instead of unwrap."));
    }
}
