//! Commit, push and pull request with one button: the commit box under Review's file list.
//!
//! [`plan`] reads what the button does from the branch as it is (what is left to commit, where
//! the branch goes, whether a pull request is open); [`App::ship_run`] runs its steps one after
//! the other off the UI thread, each reported as it ends. git runs without prompts (see
//! `tc_git::ship`): a step that needs a password stops at once, and the box offers a terminal.
//! What is done stays done: a failed push never undoes the commit.
//!
//! The default subject describes the selected changes. ✦ uses their diff and the agent's account.
//! Never send the conversation or use its last reply as a commit message.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use tc_core::agent::AgentKind;
use tc_core::model::{ShipAction, ShipPrefs};
use tc_core::{PaneId, ProjectId};
use tc_git::ship::{Busy, Checks, Facts, Forge, GhError, Pr, PrState, PushError, Web};

use crate::actions::Action;
use crate::app::{App, AppMsg};
use crate::i18n::{t, tf};

/// One step of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// A branch for the pull request, made first (the user was on the base branch).
    Branch(String),
    Commit,
    Push,
    /// With gh the pull request is made; without, its form opens in the Browser panel.
    PullRequest { gh: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepState {
    Todo,
    Running,
    Done,
    Failed(Failure),
}

/// Why a step stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The remote has commits the branch has not (someone pushed first).
    Rejected(String),
    /// A password, token or passphrase is needed: only a terminal can ask for it.
    Credentials(String),
    /// gh is not signed in.
    SignedOut(String),
    /// What git (or a hook, or gh) printed.
    Output(String),
}

#[derive(Clone, Debug)]
pub struct Step {
    pub kind: StepKind,
    pub state: StepState,
    /// What it made: the commit's id, where it pushed, the pull request.
    pub detail: String,
    pub took: Option<Duration>,
}

/// A run of the button: its steps, then the pull request it made or the form it opened.
#[derive(Clone, Debug)]
pub struct Run {
    pub id: u64,
    pub title: String,
    pub steps: Vec<Step>,
    pub pr: Option<Pr>,
    /// The pull request form opened in the browser (no gh).
    pub form: Option<String>,
    /// Every step ended (done or one failed).
    pub finished: bool,
    /// What the run was asked to do, kept for Run in Terminal and the fixes.
    pub req: RunReq,
}

impl Run {
    pub fn failed(&self) -> Option<(usize, &Failure)> {
        self.steps.iter().enumerate().find_map(|(i, s)| match &s.state {
            StepState::Failed(f) => Some((i, f)),
            _ => None,
        })
    }
}

/// The commit box of one project: the branch's facts, its pull request, the message being
/// written, the files left out, and the run in progress or just finished.
#[derive(Default)]
pub struct Ship {
    pub facts: Option<Facts>,
    /// The folder the facts are of (a worktree has its own).
    pub root: Option<PathBuf>,
    pub loading: bool,
    load: u64,
    pub loaded_at: Option<Instant>,
    /// gh, when it is installed (found on the user's PATH).
    pub gh: Option<PathBuf>,
    /// glab (GitLab CLI), when it is installed (found on the user's PATH).
    pub glab: Option<PathBuf>,
    pub pr: Option<Pr>,
    /// The message (subject, blank line, body).
    pub message: String,
    /// Manual drafts, including a deliberately cleared field, survive review refreshes.
    pub edited: bool,
    selection: Option<(String, Vec<String>)>,
    pub undo: Option<(String, bool)>,
    /// ✦ is writing (the agent that does it).
    pub writing: Option<AgentKind>,
    /// Generation counter for in-flight ✦ write requests (drops stale answers after commit).
    write_load: u64,
    pub written_by: Option<AgentKind>,
    /// Why ✦ could not write it.
    pub write_error: Option<String>,
    /// Files (paths) left out of the commit.
    pub out: HashSet<String>,
    /// "Commit to a New Branch…": the branch's name being typed.
    pub new_branch: Option<String>,
    pub show_commands: bool,
    pub run: Option<Run>,
    /// True while fetching failing CI logs off the UI thread.
    pub ci_fixing: bool,
    /// True while reading git conflict hunks off the UI thread.
    pub resolving_conflicts: bool,
}

/// Extracted conflict markers from one conflicted working-tree file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictFile {
    pub path: String,
    pub hunks: Vec<String>,
}

/// What the button does now.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub steps: Vec<StepKind>,
    /// Why nothing can be done now (a merge in progress, conflicts, a detached HEAD).
    pub blocked: Option<String>,
    /// The branch it commits on and pushes (a new one, when one is made first).
    pub branch: String,
    pub remote: Option<String>,
    /// Where a pull request goes.
    pub base: Option<String>,
    /// The open pull request a push adds to.
    pub updates: Option<u64>,
    /// Commits made before this one that the remote does not have.
    pub unpushed: usize,
    /// On the branch a pull request would go into: a new branch can be made for one.
    pub can_branch: bool,
    /// The remote has no pages TernaryCode knows (a folder, a server of its own).
    pub no_pages: bool,
    /// Which forge the remote belongs to (GitHub vs GitLab), for PR / MR wording.
    pub forge: Option<Forge>,
}

/// Picks the CLI binary (`gh` or `glab`) matching `web`'s forge.
pub fn cli_for<'a>(web: Option<&Web>, gh: &'a Option<PathBuf>, glab: &'a Option<PathBuf>) -> Option<&'a PathBuf> {
    match web.map(|w| w.forge) {
        Some(Forge::GitHub) => gh.as_ref(),
        Some(Forge::GitLab) => glab.as_ref(),
        None => None,
    }
}

impl Plan {
    pub fn has(&self, k: &StepKind) -> bool {
        self.steps.contains(k)
    }
    pub fn pr_step(&self) -> Option<bool> {
        self.steps.iter().find_map(|s| match s {
            StepKind::PullRequest { gh } => Some(*gh),
            _ => None,
        })
    }
    pub fn idle(&self) -> bool {
        self.blocked.is_none() && self.steps.is_empty()
    }
}

/// What [`plan`] reads.
pub struct Inputs<'a> {
    pub facts: &'a Facts,
    /// Files checked to go into the commit (not committed yet).
    pub files: usize,
    pub prefs: ShipPrefs,
    pub new_branch: Option<&'a str>,
    /// A worktree's base: its pull request goes there.
    pub base: Option<&'a str>,
    pub pr: Option<&'a Pr>,
    pub gh: bool,
}

/// What the button does for the branch as it is: commit what is checked, push what the remote
/// lacks, open a pull request into the base (not from the base itself: there it pushes).
pub fn plan(i: &Inputs) -> Plan {
    let f = i.facts;
    let base = i.base.map(String::from).or_else(|| f.default_branch.clone());
    let mut p = Plan {
        steps: Vec::new(),
        blocked: None,
        branch: f.branch.clone().unwrap_or_default(),
        remote: f.remote.as_ref().map(|r| r.name.clone()),
        base,
        updates: None,
        unpushed: f.unpushed,
        can_branch: false,
        no_pages: f.remote.as_ref().is_some_and(|r| r.web.is_none()),
        forge: f.remote.as_ref().and_then(|r| r.web.as_ref()).map(|w| w.forge),
    };
    if let Some(b) = f.busy {
        p.blocked = Some(match b {
            Busy::Merge if !f.conflicts.is_empty() => conflicts_note(&f.conflicts),
            Busy::Merge => t("A merge is in progress: commit it in the terminal (git commit), then come back.").to_string(),
            Busy::Rebase => t("A rebase is in progress: finish it in the terminal first.").to_string(),
            Busy::CherryPick => t("A cherry-pick is in progress: finish it in the terminal first.").to_string(),
            Busy::Revert => t("A revert is in progress: finish it in the terminal first.").to_string(),
        });
        return p;
    }
    if !f.conflicts.is_empty() {
        p.blocked = Some(conflicts_note(&f.conflicts));
        return p;
    }
    let Some(branch) = f.branch.clone() else {
        p.blocked = Some(t("HEAD is detached: switch to a branch to commit here.").to_string());
        return p;
    };
    let web = f.remote.as_ref().and_then(|r| r.web.as_ref());
    let new = i.new_branch.map(str::trim).filter(|n| !n.is_empty() && *n != branch);
    let on_base = p.base.as_deref() == Some(branch.as_str());
    p.can_branch = on_base && new.is_none() && web.is_some() && i.prefs.action == ShipAction::PullRequest && (i.files > 0 || f.unpushed > 0);
    if let Some(n) = new {
        p.steps.push(StepKind::Branch(n.to_string()));
        p.branch = n.to_string();
    }
    if i.files > 0 {
        p.steps.push(StepKind::Commit);
    }
    let open_pr = i.pr.filter(|pr| new.is_none() && matches!(pr.state, PrState::Open | PrState::Draft));
    p.updates = open_pr.map(|pr| pr.number);
    let wants_push = i.prefs.action != ShipAction::Commit && f.remote.is_some();
    // What a push carries: the new commit, earlier ones, or a branch the remote has never seen.
    let pushes = wants_push && (i.files > 0 || f.unpushed > 0 || new.is_some() || (f.upstream.is_none() && f.has_commits));
    if pushes {
        p.steps.push(StepKind::Push);
    }
    // A pull request from a branch with something of its own (not one whose request was merged
    // or closed with nothing new since), into a base that is another branch.
    let pr_over = i.pr.is_some_and(|pr| matches!(pr.state, PrState::Merged | PrState::Closed)) && i.files == 0 && f.unpushed == 0 && new.is_none();
    let wants_pr = i.prefs.action == ShipAction::PullRequest
        && web.is_some()
        && (new.is_some() || !on_base)
        && open_pr.is_none()
        && !pr_over
        && p.base.as_deref().is_some_and(|b| b != p.branch);
    if wants_pr && (pushes || f.upstream.is_some()) {
        p.steps.push(StepKind::PullRequest { gh: i.gh });
    }
    p
}

fn conflicts_note(files: &[String]) -> String {
    let names: Vec<&str> = files.iter().take(2).map(|f| f.rsplit('/').next().unwrap_or(f)).collect();
    let mut list = names.join(", ");
    if files.len() > 2 {
        list.push_str(", …");
    }
    tf("Finish the merge first: {} still have conflicts ({}).", &[&crate::i18n::count(files.len(), t("1 file"), t("{} files")), &list])
}

/// The button's words: the whole of what it will do.
pub fn label(p: &Plan) -> String {
    let commit = p.has(&StepKind::Commit);
    let push = p.has(&StepKind::Push);
    let pr = p.pr_step();
    let n = p.unpushed;
    let gitlab = p.forge == Some(Forge::GitLab);
    match (commit, push, pr, gitlab) {
        (true, true, Some(true), true) => t("Commit, Push & Create MR").to_string(),
        (true, true, Some(false), true) => t("Commit, Push & Open MR Form").to_string(),
        (true, true, Some(true), false) => t("Commit, Push & Create PR").to_string(),
        (true, true, Some(false), false) => t("Commit, Push & Open PR Form").to_string(),
        (true, true, None, _) => t("Commit & Push").to_string(),
        (true, false, _, _) => t("Commit").to_string(),
        (false, true, Some(true), true) if n > 0 => crate::i18n::count(n, t("Push 1 Commit & Create MR"), t("Push {} Commits & Create MR")),
        (false, true, Some(false), true) if n > 0 => crate::i18n::count(n, t("Push 1 Commit & Open MR Form"), t("Push {} Commits & Open MR Form")),
        (false, true, Some(true), false) if n > 0 => crate::i18n::count(n, t("Push 1 Commit & Create PR"), t("Push {} Commits & Create PR")),
        (false, true, Some(false), false) if n > 0 => crate::i18n::count(n, t("Push 1 Commit & Open PR Form"), t("Push {} Commits & Open PR Form")),
        (false, true, Some(true), true) => t("Push & Create MR").to_string(),
        (false, true, Some(false), true) => t("Push & Open MR Form").to_string(),
        (false, true, Some(true), false) => t("Push & Create PR").to_string(),
        (false, true, Some(false), false) => t("Push & Open PR Form").to_string(),
        (false, true, None, _) if n > 0 => crate::i18n::count(n, t("Push 1 Commit"), t("Push {} Commits")),
        (false, true, None, _) => t("Push").to_string(),
        (false, false, Some(true), true) => t("Create MR").to_string(),
        (false, false, Some(false), true) => t("Open MR Form").to_string(),
        (false, false, Some(true), false) => t("Create PR").to_string(),
        (false, false, Some(false), false) => t("Open PR Form").to_string(),
        (false, false, None, _) => String::new(),
    }
}

/// A local fallback for the selection, independent of any agent's conversation.
fn selection_title(files: &[tc_git::FileChange], selected: &HashSet<String>, out: &HashSet<String>) -> String {
    use tc_git::ChangeKind;
    let mut changes = files.iter().filter(|f| selected.contains(&f.path) && !out.contains(&f.path));
    let Some(first) = changes.next() else { return String::new() };
    let name = first.path.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = changes.count() + 1;
    if count > 1 {
        let first = name.rsplit('/').next().unwrap_or(&name);
        let others = crate::i18n::count(count - 1, t("1 other file"), t("{} other files"));
        let title = tf("Update {} and {}", &[first, &others]);
        return if title.chars().count() <= 72 { title } else { tf("Update {} files", &[&count.to_string()]) };
    }
    let title = match first.kind {
        ChangeKind::Added => tf("Add {}", &[&name]),
        ChangeKind::Deleted => tf("Remove {}", &[&name]),
        ChangeKind::Renamed => tf("Rename file to {}", &[&name]),
        ChangeKind::Modified => tf("Update {}", &[&name]),
    };
    if title.chars().count() > 72 {
        format!("{}…", title.chars().take(71).collect::<String>())
    } else {
        title
    }
}

impl Ship {
    pub fn sync_selection(&mut self, tree: &str, paths: &[String], files: &[tc_git::FileChange], selected: &HashSet<String>) {
        if self.selection.as_ref().is_some_and(|(t, p)| t == tree && p == paths) {
            return;
        }
        self.selection = Some((tree.to_owned(), paths.to_vec()));
        // A delayed response must never describe a different selection.
        self.write_load = next_work();
        self.writing = None;
        self.write_error = None;
        self.written_by = None;
        if let Some((before, true)) = self.undo.take() {
            self.message = before;
            self.edited = true;
        }
        if !self.edited {
            self.message = selection_title(files, selected, &self.out);
        }
    }
}

/// What ✦ asks the agent.
const WRITE_PROMPT: &str = "Write a git commit message for the change below. First line: a summary in the imperative mood, at most 72 characters, no period at the end. Then a blank line and one to three short sentences on what changed and why. Plain text only: no quotes, no markdown, no code fences. Answer with the message and nothing else.";

/// The agents ✦ can ask (they answer once, without tools, from a prompt).
pub fn can_write(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Claude | AgentKind::Codex)
}

/// Asks `agent` (its program found on `path`) to write a commit message from `diff`. Blocking.
fn write_message(agent: AgentKind, profile: Option<&tc_core::model::AgentProfile>, root: &Path, data: &Path, diff: &str, path: Option<&OsString>) -> Result<String, String> {
    let path = tc_git::ship::path_or_env(path);
    let program = match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        _ => return Err(t("This agent can’t write messages yet.").to_string()),
    };
    let bin = path
        .as_ref()
        .and_then(|p| tc_lsp::servers::resolve(program, p))
        .ok_or_else(|| tf("{} isn’t on your PATH.", &[program]))?;
    let mut cmd = std::process::Command::new(&bin);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    cmd.current_dir(root);
    if let Some(p) = &path {
        cmd.env("PATH", p);
    }
    if let Some(prof) = profile {
        for key in crate::profiles::profile_unset_env(prof) {
            cmd.env_remove(key);
        }
        cmd.envs(crate::profiles::profile_env(prof, &crate::paths::home_dir(), data));
    }
    // Not a pane's agent: no hook of TernaryCode's reports it.
    for var in [tc_agent::ENV_SOCK, tc_agent::ENV_PANE, tc_agent::ENV_TOKEN] {
        cmd.env_remove(var);
    }
    let out_dir = data;
    if agent == AgentKind::Codex {
        crate::paths::ensure_private_dir(out_dir).map_err(|e| e.to_string())?;
    }
    let out_file = out_dir.join(format!("tc-message-{}-{}.txt", std::process::id(), next_work()));
    match agent {
        AgentKind::Claude => {
            cmd.args(["-p", "--output-format", "text", "--no-session-persistence", "--tools", "", "--strict-mcp-config", WRITE_PROMPT]);
        }
        _ => {
            cmd.args(["exec", "--ephemeral", "--skip-git-repo-check", "--sandbox", "read-only", "--color", "never", "-o"]);
            cmd.arg(&out_file);
            cmd.arg(WRITE_PROMPT);
        }
    }
    let result = run_with_input(&mut cmd, diff.as_bytes(), Duration::from_secs(120));
    let text = match (agent, result) {
        (AgentKind::Codex, Ok(_)) => {
            let text = std::fs::read_to_string(&out_file).map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&out_file);
            text?
        }
        (_, Ok(out)) => out,
        (_, Err(e)) => {
            let _ = std::fs::remove_file(&out_file);
            return Err(e);
        }
    };
    validate_message(&text)
}

fn validate_message(text: &str) -> Result<String, String> {
    let message = clean_message(text);
    let title = message.lines().next().unwrap_or_default();
    let is_diff = |line: &str| {
        ["diff --git ", "@@ ", "+++ ", "--- ", "<stdin>", "</stdin>"]
            .iter().any(|prefix| line.trim_start().starts_with(prefix))
    };
    if title.is_empty() || title.chars().count() > 72 || message.chars().count() > 2000
        || message.chars().any(|c| c.is_control() && c != '\n')
        || message.lines().any(is_diff)
        || title.starts_with(['+', '-']) || crate::profiles::detect_rate_limit(&message).is_some()
    {
        return Err(t("Invalid commit message. Edit the draft or try again.").to_string());
    }
    Ok(message)
}

/// An agent's answer as a message: no fences, no quotes around it, no blank lines piled up.
pub fn clean_message(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
    let mut out = lines.join("\n").trim().trim_matches(['"', '\'', '`']).trim().to_string();
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    let (title, body) = tc_git::ship::split_message(&out);
    let title = title.trim_start_matches(['#', '*', ' ']).trim_end_matches('.').trim().to_string();
    if body.is_empty() { title } else { format!("{title}\n\n{body}") }
}

fn writer_failure(stderr: &str) -> String {
    let diagnostic = stderr.rsplit("</stdin>").next().unwrap_or_default();
    if crate::profiles::detect_rate_limit(diagnostic).is_some() {
        return t("Account limit reached. Switch accounts and retry.").into();
    }
    let lower = diagnostic.to_ascii_lowercase();
    if ["unauthorized", "not logged in", "authentication failed", "401 unauthorized", "please log in"]
        .iter().any(|s| lower.contains(s))
    {
        return t("Sign in to the agent and try again.").into();
    }
    t("Could not generate a message. Edit the draft or retry.").into()
}

fn run_with_input(cmd: &mut std::process::Command, input: &[u8], timeout: Duration) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = out_t.join().unwrap_or_default();
                let stderr = err_t.join().unwrap_or_default();
                if status.success() {
                    return Ok(stdout);
                }
                // Codex stderr can include the entire prompt, diff and terminal control codes.
                return Err(writer_failure(&stderr));
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(t("It took too long and was stopped.").to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// The last `n` lines of `text` that say something.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Words a shell takes as one argument.
pub fn quote(s: &str) -> String {
    let safe = if cfg!(windows) { "-_./:+=" } else { "-_./:@+=,%" };
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || safe.contains(c)) {
        return s.to_string();
    }
    if cfg!(windows) {
        return format!("'{}'", s.replace('\'', "''"));
    }
    if !s.contains('\'') {
        return format!("'{s}'");
    }
    if s.contains('!') {
        return format!("'{}'", s.replace('\'', "'\\''"));
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Commands joined so each runs only if the one before succeeded (PowerShell 5 has no `&&`).
pub fn chain(cmds: &[String]) -> String {
    if cfg!(windows) {
        let mut out = cmds.first().cloned().unwrap_or_default();
        for c in &cmds[1.min(cmds.len())..] {
            out.push_str(&format!("; if ($?) {{ {c} }}"));
        }
        out
    } else {
        cmds.join(" && ")
    }
}

/// What a run asks for.
#[derive(Clone, Debug)]
pub struct RunReq {
    pub project: ProjectId,
    pub root: PathBuf,
    pub steps: Vec<StepKind>,
    /// Paths to commit (a renamed file's old path too).
    pub paths: Vec<String>,
    pub message: String,
    pub remote: Option<String>,
    pub branch: String,
    pub base: Option<String>,
    /// The branch tracks nothing on the remote yet.
    pub set_upstream: bool,
    pub draft: bool,
    pub web: Option<Web>,
    pub gh: Option<PathBuf>,
    pub glab: Option<PathBuf>,
    pub path: Option<OsString>,
}

impl RunReq {
    /// The same steps as shell commands, for a terminal (from `from`: the steps not done yet).
    /// Writes the commit message and PR body files into the git directory.
    pub fn commands(&self, from: usize) -> Vec<String> {
        self.build_commands(from, true)
    }

    /// Preview of the shell commands for rendering (no git subprocesses or disk writes).
    pub fn preview_commands(&self, from: usize) -> Vec<String> {
        self.build_commands(from, false)
    }

    fn build_commands(&self, from: usize, write: bool) -> Vec<String> {
        let mut out = Vec::new();
        let paths: Vec<String> = self
            .paths
            .iter()
            .map(|p| quote(&format!(":(top,literal){p}")))
            .collect();
        for step in self.steps.iter().skip(from) {
            match step {
                StepKind::Branch(name) => out.push(format!("git switch -c {}", quote(name))),
                StepKind::Commit => {
                    out.push(format!("git add --intent-to-add --ignore-removal -- {}", paths.join(" ")));
                    let file = if write {
                        message_file(&self.root, &self.message).map(|p| p.display().to_string()).unwrap_or_default()
                    } else {
                        ".git/TC_COMMIT_MSG".to_string()
                    };
                    out.push(format!("git commit --cleanup=whitespace -F {} -- {}", quote(&file), paths.join(" ")));
                }
                StepKind::Push => {
                    let remote = self.remote.clone().unwrap_or_else(|| "origin".into());
                    out.push(format!("git push{} {} {}", if self.set_upstream { " -u" } else { "" }, quote(&remote), quote(&self.branch)));
                }
                StepKind::PullRequest { gh: true } => {
                    let (mut title, desc) = tc_git::ship::split_message(&self.message);
                    if title.is_empty() {
                        title = self.branch.clone();
                    }
                    let body = if write {
                        body_file(&self.root, &self.message).map(|p| p.display().to_string()).unwrap_or_default()
                    } else {
                        ".git/TC_PR_BODY".to_string()
                    };
                    if self.web.as_ref().is_some_and(|w| w.forge == Forge::GitLab) {
                        let repo = self.web.as_ref().map(|w| w.glab_repo()).unwrap_or_default();
                        let desc_arg = if desc.trim().is_empty() {
                            "''".to_string()
                        } else if cfg!(windows) {
                            format!("(Get-Content -Raw {})", quote(&body))
                        } else {
                            format!("\"$(cat {})\"", quote(&body))
                        };
                        out.push(format!(
                            "glab mr create -R {} --source-branch {} --target-branch {} --title {}{} --description {} --no-editor --yes",
                            quote(&repo),
                            quote(&self.branch),
                            quote(self.base.as_deref().unwrap_or("main")),
                            quote(&title),
                            if self.draft { " --draft" } else { "" },
                            desc_arg
                        ));
                    } else {
                        let repo = self.web.as_ref().map(|w| w.gh_repo()).unwrap_or_default();
                        out.push(format!(
                            "gh pr create -R {} --base {} --head {} --title {}{} --body-file {}",
                            quote(&repo),
                            quote(self.base.as_deref().unwrap_or("main")),
                            quote(&self.branch),
                            quote(&title),
                            if self.draft { " --draft" } else { "" },
                            quote(&body)
                        ));
                    }
                }
                StepKind::PullRequest { gh: false } => {}
            }
        }
        out
    }
}

/// The message in a file inside the repository's git folder, for `git commit -F`.
fn message_file(root: &Path, message: &str) -> Option<PathBuf> {
    let path = tc_git::git_path(root, "TC_COMMIT_MSG").ok()?;
    std::fs::write(&path, message).ok()?;
    Some(path)
}

fn body_file(root: &Path, message: &str) -> Option<PathBuf> {
    let path = tc_git::git_path(root, "TC_PR_BODY").ok()?;
    std::fs::write(&path, tc_git::ship::split_message(message).1).ok()?;
    Some(path)
}

/// Results of ship work off the UI thread.
pub enum ShipMsg {
    Facts { project: ProjectId, load: u64, root: PathBuf, facts: Box<Facts>, gh: Option<PathBuf>, glab: Option<PathBuf>, pr: Option<Pr> },
    /// A step ended (or started: `Running`).
    Step { project: ProjectId, run: u64, index: usize, state: StepState, detail: String, took: Duration },
    /// The pull request made, or the form to open.
    Pr { project: ProjectId, run: u64, pr: Option<Pr>, form: Option<String> },
    Finished { project: ProjectId, run: u64 },
    Written { project: ProjectId, load: u64, agent: AgentKind, result: Result<String, String> },
    /// A pull request's state read again (its checks).
    PrState { project: ProjectId, branch: String, pr: Option<Pr> },
    /// Failing CI logs fetched off-thread for 1-click "Fix failing CI".
    FailedCiLoaded {
        project: ProjectId,
        branch: String,
        pr_worktree: Option<(u64, String, String)>,
        result: Result<tc_git::ship::FailedCiReport, GhError>,
    },
    /// Conflict hunks collected off-thread for AI Merge Conflict Resolver.
    ConflictsCollected {
        project: ProjectId,
        busy: Option<Busy>,
        result: Result<Vec<ConflictFile>, String>,
    },
}

/// Numbers runs and loads, so a late answer of an earlier one is told apart.
static WORK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn next_work() -> u64 {
    WORK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// How often a pull request's checks are read again while they run.
pub const CHECKS_EVERY: Duration = Duration::from_secs(60);
/// How long a project's facts are trusted before the box reads them again by itself.
const FACTS_FRESH: Duration = Duration::from_secs(300);

impl App {
    /// ⇧⌘C: the commit box of the project in view, its message taking the keyboard.
    pub fn ship_open(&mut self) {
        let Some(project) = self.active else { return };
        self.exit_zen_mode();
        if self.view != tc_core::model::View::Focus {
            self.actions.push(Action::SetView(tc_core::model::View::Focus));
            self.actions.push(Action::Commit);
            return;
        }
        if self.panel_tab(project) != Some(crate::ui::panel::PanelTab::Changes) {
            self.history = None;
            self.open_review(None);
        }
        self.ship_focus = true;
        self.ship_load(project);
    }

    /// The project's commit box.
    pub fn ship_mut(&mut self, project: ProjectId) -> &mut Ship {
        self.ship.entry(project).or_default()
    }

    /// Reads the branch's facts (and its pull request, with gh) again, off the UI thread.
    pub fn ship_load(&mut self, project: ProjectId) {
        self.ship_probe(project, false);
    }

    pub(crate) fn ship_probe(&mut self, project: ProjectId, refresh_path: bool) {
        let Some(p) = self.project(project) else { return };
        let folder = p.path.clone();
        if refresh_path && let Some(h) = self.history.as_mut().filter(|h| h.project == project) {
            h.invalidate_forge_requests();
        }
        let path = if refresh_path { None } else { self.lsp.path_env.clone() };
        let load = next_work();
        let s = self.ship_mut(project);
        s.loading = true;
        s.load = load;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let root = tc_git::repo_root(&folder).unwrap_or(folder);
            let facts = tc_git::ship::facts(&root);
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            // The end-to-end tests give stand-in `gh` / `glab` binaries (no network reached).
            let find = |name: &str, key: &str| {
                if cfg!(debug_assertions) && let Some(bin) = std::env::var_os(key) {
                    // A fixture can simulate a missing tool even on a machine with it installed.
                    return Some(PathBuf::from(bin)).filter(|p| p.is_file());
                }
                path.as_ref().and_then(|p| tc_lsp::servers::resolve(name, p))
            };
            let gh = find("gh", "TERNARYCODE_GH");
            let glab = find("glab", "TERNARYCODE_GLAB");
            let web = facts.remote.as_ref().and_then(|r| r.web.as_ref());
            let pr = match (cli_for(web, &gh, &glab), web, &facts.branch) {
                (Some(cli), Some(web), Some(branch))
                    if facts.upstream.is_some() && facts.default_branch.as_deref() != Some(branch.as_str()) =>
                {
                    tc_git::ship::find_request(cli, &root, web, branch, path.as_deref()).ok().flatten()
                }
                _ => None,
            };
            let _ = tx.send(AppMsg::Ship(ShipMsg::Facts { project, load, root, facts: Box::new(facts), gh, glab, pr }));
            ctx.request_repaint();
        });
    }

    /// The facts are read when the box shows and they are missing or old.
    pub fn ship_want_facts(&mut self, project: ProjectId) {
        let s = self.ship_mut(project);
        if s.loading || s.run.as_ref().is_some_and(|r| !r.finished) {
            return;
        }
        if s.facts.is_none() || s.loaded_at.is_none_or(|t| t.elapsed() > FACTS_FRESH) {
            self.ship_load(project);
        }
    }

    pub fn on_ship_msg(&mut self, msg: ShipMsg) {
        match msg {
            ShipMsg::Facts { project, load, root, facts, gh, glab, pr } => {
                let s = self.ship_mut(project);
                if s.load != load {
                    return;
                }
                s.loading = false;
                s.loaded_at = Some(Instant::now());
                s.root = Some(root);
                s.facts = Some(*facts);
                s.gh = gh;
                s.glab = glab;
                let pending = pr.as_ref().is_some_and(|pr| pr.checks == Checks::Pending);
                s.pr = pr;
                // Checks running: read again a minute from now (not at once).
                if pending {
                    self.ship_checks_at.insert(project, Instant::now());
                }
                // Refresh open PRs/MRs and Issues in Commit History if it is open for this project.
                if self.history.as_ref().is_some_and(|h| h.project == project && !h.prs_loading) {
                    self.history_load_open_prs();
                }
                if self.history.as_ref().is_some_and(|h| h.project == project && !h.issues_loading) {
                    self.history_load_open_issues();
                }
            }
            ShipMsg::Step { project, run, index, state, detail, took } => {
                let s = self.ship_mut(project);
                if let Some(r) = s.run.as_mut().filter(|r| r.id == run)
                    && let Some(step) = r.steps.get_mut(index)
                {
                    step.state = state;
                    if !detail.is_empty() {
                        step.detail = detail;
                    }
                    if took > Duration::ZERO {
                        step.took = Some(took);
                    }
                }
            }
            ShipMsg::Pr { project, run, pr, form } => {
                let mut open_form = None;
                {
                    let s = self.ship_mut(project);
                    if let Some(r) = s.run.as_mut().filter(|r| r.id == run) {
                        open_form = form.clone();
                        r.pr = pr.clone();
                        r.form = form;
                        if pr.is_some() {
                            s.pr = pr;
                        }
                    }
                }
                if let Some(url) = open_form {
                    self.actions.push(Action::OpenWeb(url));
                }
            }
            ShipMsg::Finished { project, run } => {
                let mut ok = false;
                let mut title = String::new();
                {
                    let s = self.ship_mut(project);
                    if let Some(r) = s.run.as_mut().filter(|r| r.id == run) {
                        r.finished = true;
                        ok = r.failed().is_none();
                        let gitlab = r.req.web.as_ref().is_some_and(|w| w.forge == Forge::GitLab);
                        title = match (&r.pr, &r.form) {
                            (Some(pr), _) if gitlab => tf("MR !{} opened", &[&pr.number.to_string()]),
                            (Some(pr), _) => tf("PR #{} opened", &[&pr.number.to_string()]),
                            (None, Some(_)) if gitlab => t("The merge request form is open").to_string(),
                            (None, Some(_)) => t("The pull request form is open").to_string(),
                            _ if r.steps.iter().any(|s| s.kind == StepKind::Push) => t("Pushed").to_string(),
                            _ => t("Committed").to_string(),
                        };
                    }
                    if ok {
                        // The message went into the commit: the next one starts again.
                        s.message.clear();
                        s.edited = false;
                        s.selection = None;
                        s.write_error = None;
                        s.undo = None;
                        s.writing = None;
                        s.write_load = next_work();
                        s.written_by = None;
                        s.new_branch = None;
                        s.out.clear();
                    }
                }
                // What changed: the file list, the branch, the counts.
                self.ship_load(project);
                if self.review.as_ref().is_some_and(|r| r.project == project) {
                    let base = self.review.as_ref().map(|r| r.base);
                    self.open_review(base);
                }
                if self.history.as_ref().is_some_and(|h| h.project == project) {
                    self.history_reload(false);
                    self.history_load_open_prs();
                    self.history_load_open_issues();
                }
                self.refresh_git(project);
                // Told when not looking at it.
                let looking = self.window_focused && self.active == Some(project) && self.review.as_ref().is_some_and(|r| r.project == project);
                if ok && !looking {
                    let name = self.project(project).map(|p| p.name.clone()).unwrap_or_default();
                    self.toast_with(crate::app::ToastKind::Ok, format!("{name} · {title}"), Some((t("Show").to_string(), Action::SelectProject(project))));
                }
            }
            ShipMsg::Written { project, load, agent, result } => {
                let s = self.ship_mut(project);
                if s.write_load != load {
                    return;
                }
                s.writing = None;
                match result {
                    Ok(message) => {
                        if s.undo.is_none() {
                            s.undo = Some((std::mem::take(&mut s.message), s.edited));
                        }
                        s.message = message;
                        s.edited = false;
                        s.written_by = Some(agent);
                        s.write_error = None;
                    }
                    Err(e) => s.write_error = Some(e),
                }
            }
            ShipMsg::PrState { project, branch, pr } => {
                let s = self.ship_mut(project);
                if s.facts.as_ref().and_then(|f| f.branch.as_deref()) == Some(branch.as_str()) {
                    s.pr = pr;
                }
            }
            ShipMsg::FailedCiLoaded { project, branch, pr_worktree, result } => {
                let Some(state) = self.ship.get_mut(&project) else { return; };
                state.ci_fixing = false;
                if pr_worktree.is_none() && state.facts.as_ref().and_then(|f| f.branch.as_ref()) != Some(&branch) {
                    self.toast_err(t("Branch changed. Fetch CI logs again.").into());
                    return;
                }
                match result {
                    Ok(report) => {
                        let prompt = format_failing_ci_prompt(&report);
                        if let Some((num, title, head_oid)) = pr_worktree {
                            let slug = crate::history::slugify_worktree_topic("ci-pr", num, &title);
                            self.history_fix_in_worktree(project, slug, Some(head_oid), prompt);
                        } else {
                            let target = self
                                .ship_agent_pane(project)
                                .map(|(id, _)| id)
                                .or_else(|| self.project(project).and_then(crate::project::Project::current_pane));
                            if let Some(target) = target {
                                let ctx = self.ctx.clone();
                                if self.send_prompt_to_pane(&ctx, target, &prompt, true) {
                                    let who = self.panes.get(&target).map(crate::pane::Pane::label).unwrap_or_else(|| t("terminal").to_string());
                                    self.toast_ok(tf("Sent failing CI logs to {}", &[&who]));
                                } else {
                                    self.toast_err(t("Select an available agent and try again.").to_string());
                                }
                            } else {
                                self.toast_err(t("No terminal pane available to receive failing CI logs.").to_string());
                            }
                        }
                    }
                    Err(GhError::SignedOut(_)) => {
                        self.toast_err(t("Sign in to gh / glab CLI first to fetch failing CI logs.").to_string());
                    }
                    Err(GhError::Failed(msg)) => {
                        self.toast_err(tf("Could not fetch CI logs: {}", &[&last_lines(&msg, 2)]));
                    }
                }
            }
            ShipMsg::ConflictsCollected { project, busy, result } => {
                self.ship_mut(project).resolving_conflicts = false;
                match result {
                    Ok(files) if files.is_empty() => {
                        self.toast(t("No unresolved merge conflicts found.").to_string());
                    }
                    Ok(files) => {
                        let prompt = format_conflict_prompt(&files, busy);
                        let target = self
                            .ship_agent_pane(project)
                            .map(|(id, _)| id)
                            .or_else(|| self.project(project).and_then(crate::project::Project::current_pane));
                        if let Some(target) = target {
                            let ctx = self.ctx.clone();
                            if self.send_prompt_to_pane(&ctx, target, &prompt, true) {
                                let who = self.panes.get(&target).map(crate::pane::Pane::label).unwrap_or_else(|| t("terminal").to_string());
                                self.toast_ok(tf(
                                    "Sent {} to {}",
                                    &[&crate::i18n::count(files.len(), t("1 conflicted file"), t("{} conflicted files")), &who],
                                ));
                            } else {
                                self.toast_err(t("Select an available agent and try again.").to_string());
                            }
                        } else {
                            self.toast_err(t("No terminal pane available to resolve conflicts.").to_string());
                        }
                    }
                    Err(e) => {
                        self.toast_err(tf("Could not read conflicts: {}", &[&e]));
                    }
                }
            }
        }
    }

    /// Runs what the button does now: its steps one after the other, off the UI thread.
    pub fn ship_run(&mut self, project: ProjectId, req: RunReq) {
        if self.ship.get(&project).and_then(|s| s.run.as_ref()).is_some_and(|r| !r.finished) {
            return;
        }
        let id = next_work();
        let (title, _) = tc_git::ship::split_message(&req.message);
        let steps = req.steps.iter().map(|k| Step { kind: k.clone(), state: StepState::Todo, detail: String::new(), took: None }).collect();
        self.ship_mut(project).run = Some(Run { id, title, steps, pr: None, form: None, finished: false, req: req.clone() });
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let eff_path = req.path.clone().or_else(|| Some(tc_lsp::servers::user_path()));
            let send = |m: ShipMsg| {
                let _ = tx.send(AppMsg::Ship(m));
                ctx.request_repaint();
            };
            for (index, step) in req.steps.iter().enumerate() {
                send(ShipMsg::Step { project, run: id, index, state: StepState::Running, detail: String::new(), took: Duration::ZERO });
                let started = Instant::now();
                let result: Result<String, Failure> = match step {
                    StepKind::Branch(name) => tc_git::ship::create_branch(&req.root, name).map(|_| name.clone()).map_err(|e| Failure::Output(last_lines(&e, 8))),
                    StepKind::Commit => tc_git::ship::commit(&req.root, &req.paths, &req.message).map_err(|e| Failure::Output(last_lines(&e, 12))),
                    StepKind::Push => {
                        let remote = req.remote.clone().unwrap_or_else(|| "origin".into());
                        tc_git::ship::push(&req.root, &remote, &req.branch, req.set_upstream, eff_path.as_deref())
                            .map(|_| format!("{remote}/{}", req.branch))
                            .map_err(|e| match e {
                                PushError::Rejected(o) => Failure::Rejected(last_lines(&o, 6)),
                                PushError::Credentials(o) => Failure::Credentials(last_lines(&o, 6)),
                                PushError::Failed(o) => Failure::Output(last_lines(&o, 8)),
                            })
                    }
                    StepKind::PullRequest { gh } => {
                        let (mut title, mut body) = tc_git::ship::split_message(&req.message);
                        // When opening a PR/MR after changes were already committed (`n_files == 0`),
                        // fall back to HEAD's commit message or branch name so `--title` is never empty.
                        if title.trim().is_empty() {
                            if let Ok(page) = tc_git::history::log(&req.root, 1, 0, None, None)
                                && let Some(head) = page.commits.into_iter().next()
                                && !head.subject.trim().is_empty()
                            {
                                title = head.subject;
                                if body.is_empty() {
                                    body = head.body;
                                }
                            } else {
                                title = req.branch.clone();
                            }
                        }
                        let base = req.base.clone().unwrap_or_else(|| "main".into());
                        match (&req.web, gh, cli_for(req.web.as_ref(), &req.gh, &req.glab)) {
                            (Some(web), true, Some(bin)) => {
                                match tc_git::ship::create_request(bin, &req.root, web, &base, &req.branch, &title, &body, req.draft, eff_path.as_deref()) {
                                    Ok(pr) => {
                                        let detail = if web.forge == Forge::GitLab {
                                            tf("!{} into {}", &[&pr.number.to_string(), &base])
                                        } else {
                                            tf("#{} into {}", &[&pr.number.to_string(), &base])
                                        };
                                        send(ShipMsg::Pr { project, run: id, pr: Some(pr), form: None });
                                        Ok(detail)
                                    }
                                    Err(GhError::SignedOut(o)) => Err(Failure::SignedOut(last_lines(&o, 4))),
                                    Err(GhError::Failed(o)) => Err(Failure::Output(last_lines(&o, 8))),
                                }
                            }
                            (Some(web), _, _) => {
                                let url = web.new_pr_url(&base, &req.branch, &title, &body);
                                send(ShipMsg::Pr { project, run: id, pr: None, form: Some(url) });
                                Ok(tf("form, into {}", &[&base]))
                            }
                            (None, ..) => Err(Failure::Output(t("The remote has no pull requests TernaryCode knows.").to_string())),
                        }
                    }
                };
                let took = started.elapsed();
                match result {
                    Ok(detail) => send(ShipMsg::Step { project, run: id, index, state: StepState::Done, detail, took }),
                    Err(f) => {
                        send(ShipMsg::Step { project, run: id, index, state: StepState::Failed(f), detail: String::new(), took });
                        break;
                    }
                }
            }
            send(ShipMsg::Finished { project, run: id });
        });
    }

    /// Asks the agent that did the work to write the message from the diff of the checked
    /// files (the last commit against the working tree `to`).
    pub fn ship_write(&mut self, project: ProjectId, agent: AgentKind, root: PathBuf, to: String, paths: Vec<String>) {
        let path = self.lsp.path_env.clone();
        let profiles = self.effective_profiles();
        let profile = self.ship_agent_pane(project)
            .and_then(|(id, _)| self.panes.get(&id))
            .and_then(|pane| self.resolved_pane_profile_id(pane, agent, &profiles))
            .and_then(|id| profiles.into_iter().find(|p| p.id == id));
        let s = self.ship_mut(project);
        if s.writing.is_some() || paths.is_empty() {
            return;
        }
        let load = next_work();
        s.writing = Some(agent);
        s.write_load = load;
        s.write_error = None;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let from = match tc_git::head_tree(&root) {
                Some(tree) => Ok(tree),
                None => tc_git::empty_tree(&root),
            };
            let result = from
                .and_then(|from| tc_git::ship::diff_text(&root, &from, &to, &paths, 60_000))
                .and_then(|diff| {
                    if diff.trim().is_empty() {
                        return Err(t("No changes in the selected files.").into());
                    }
                    write_message(agent, profile.as_ref(), &root, crate::paths::data_dir(), &diff, path.as_ref())
                });
            let _ = tx.send(AppMsg::Ship(ShipMsg::Written { project, load, agent, result }));
            ctx.request_repaint();
        });
    }

    /// Each frame: the project in view's facts (its pull request for the top bar) when they
    /// are missing or old, and its checks again while they run (a wakeup when they are due).
    pub fn ship_tick(&mut self, ctx: &egui::Context) {
        let Some(project) = self.active else { return };
        if self.project(project).is_some_and(|p| p.git.is_some()) {
            self.ship_want_facts(project);
        }
        self.ship_poll_checks();
        let pending = self.ship.get(&project).and_then(|s| s.pr.as_ref()).is_some_and(|pr| pr.checks == Checks::Pending);
        if pending && let Some(at) = self.ship_checks_at.get(&project) {
            ctx.request_repaint_after(CHECKS_EVERY.saturating_sub(at.elapsed()) + Duration::from_millis(50));
        }
    }

    /// git says something changed in the project (a commit made in the terminal, a pull): the
    /// box's facts are read again when it shows, at most every few seconds.
    pub fn ship_git_changed(&mut self, project: ProjectId) {
        let shown = self.review.as_ref().is_some_and(|r| r.project == project)
            || self.history.as_ref().is_some_and(|h| h.project == project);
        let Some(s) = self.ship.get(&project) else { return };
        if !shown || s.loading || s.run.as_ref().is_some_and(|r| !r.finished) || s.loaded_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.ship_load(project);
    }

    /// The pull/merge request's checks read again (while they run, the project in view).
    pub fn ship_poll_checks(&mut self) {
        let Some(project) = self.active else { return };
        let Some(s) = self.ship.get(&project) else { return };
        if s.loading {
            return;
        }
        let (Some(pr), Some(facts), Some(root)) = (s.pr.as_ref(), s.facts.as_ref(), s.root.as_ref()) else {
            return;
        };
        if pr.checks != Checks::Pending {
            return;
        }
        let web_opt = facts.remote.as_ref().and_then(|r| r.web.as_ref());
        let Some(cli) = cli_for(web_opt, &s.gh, &s.glab) else { return };
        let due = self.ship_checks_at.get(&project).is_none_or(|t| t.elapsed() >= CHECKS_EVERY);
        if !due {
            return;
        }
        let (Some(web), Some(branch)) = (web_opt.cloned(), facts.branch.clone()) else { return };
        let (cli, root) = (cli.clone(), root.clone());
        self.ship_checks_at.insert(project, Instant::now());
        let path = self.lsp.path_env.clone();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            if let Ok(pr) = tc_git::ship::find_request(&cli, &root, &web, &branch, path.as_deref()) {
                let _ = tx.send(AppMsg::Ship(ShipMsg::PrState { project, branch, pr }));
                ctx.request_repaint();
            }
        });
    }

    /// The commands of a run's remaining steps typed in a new tab of its project (Run in
    /// Terminal, and the ways on after a failure).
    pub fn ship_in_terminal(&mut self, ctx: &egui::Context, project: ProjectId, commands: Vec<String>) -> Option<PaneId> {
        if commands.is_empty() {
            return None;
        }
        let Some(root) = self.ship.get(&project).and_then(|s| s.root.clone()).filter(|r| r.is_dir()) else {
            self.toast_err(t("Repository folder unavailable. Refresh Changes.").into());
            return None;
        };
        self.project(project)?;
        self.dispatch(ctx, Action::SelectProject(project));
        if self.command_project() != Some(project) { return None; }
        self.ensure_terminals_visible();
        if let Some(pane) = self.new_tab_in(ctx, Some(root.clone()))
            && let Some(p) = self.panes.get_mut(&pane)
            && p.project == project && p.cwd == root
        {
            p.type_command(chain(&commands));
            Some(pane)
        } else {
            self.toast_err(t("Could not open a terminal in the repository.").into());
            None
        }
    }

    /// The agent that did the work, and its pane: the one Review shows, else the project's
    /// latest with a task.
    pub fn ship_agent_pane(&self, project: ProjectId) -> Option<(PaneId, AgentKind)> {
        let current = self.current_pane().filter(|id| self.panes.get(id).is_some_and(|p| p.project == project));
        let with_agent = |id: &PaneId| {
            let p = self.panes.get(id)?;
            if !self.accepts_agent_context(*id) { return None; }
            let agent = self.chats.get(id).map(|c| c.agent).or(p.tracker.agent).or(p.last_agent)?;
            Some((*id, agent))
        };
        if let Some(found) = current.as_ref().and_then(with_agent) {
            return Some(found);
        }
        self.panes.iter()
            .filter(|(id, p)| p.project == project && (p.task.is_some() || p.last_words.is_some() || self.chats.contains_key(id)))
            .filter_map(|(id, p)| with_agent(id).map(|target| (p.tracker.since, target)))
            .max_by_key(|(since, (id, _))| (*since, *id))
            .map(|(_, target)| target)
    }

    /// Sends what stopped the commit to the agent that wrote the code, as its next prompt.
    pub fn ship_ask_fix(&mut self, project: ProjectId, output: &str) {
        let Some((pane, agent)) = self.ship_agent_pane(project) else {
            self.toast_err(t("Select an available agent and try again.").into());
            return;
        };
        // The agent's prompt is in English whatever the app's language: so is the request.
        let text = format!("The commit was stopped by git:\n\n{output}\n\nPlease fix this so the commit can go through.");
        let text = crate::profiles::redact_secrets(&text, &self.known_profile_secrets());
        if self.send_prompt_to_pane(&self.ctx.clone(), pane, &text, true) {
            self.toast(tf("Sent to {}.", &[agent.label()]));
        } else {
            self.toast_err(t("Select an available agent and try again.").into());
        }
    }

    /// Fetches the latest failing CI run logs off-thread and sends a fix prompt to the active agent
    /// (or launches a fresh worktree when `pr_worktree` is `Some((pr_number, pr_title))`).
    pub fn ship_fix_failing_ci(&mut self, project: ProjectId, branch_override: Option<String>, pr_worktree: Option<(u64, String, String)>) {
        let Some(s) = self.ship.get(&project) else {
            self.toast_err(t("Repository remote info is still loading.").to_string());
            return;
        };
        if s.ci_fixing {
            return;
        }
        let Some(web) = s.facts.as_ref().and_then(|f| f.remote.as_ref()).and_then(|r| r.web.clone()) else {
            self.toast_err(t("No GitHub or GitLab remote found.").to_string());
            return;
        };
        let Some(cli) = cli_for(Some(&web), &s.gh, &s.glab).cloned() else {
            self.toast_err(tf("Install {} CLI to fetch failing CI logs.", &[web.forge.cli_name()]));
            return;
        };
        let branch = branch_override
            .filter(|b| !b.is_empty())
            .or_else(|| s.facts.as_ref().and_then(|f| f.branch.clone()))
            .unwrap_or_default();
        if branch.is_empty() {
            self.toast_err(t("No active branch found for CI logs.").to_string());
            return;
        }
        let root = s
            .root
            .clone()
            .or_else(|| self.project(project).map(|p| p.path.clone()))
            .unwrap_or_default();
        let path = self.lsp.path_env.clone();
        self.ship_mut(project).ci_fixing = true;
        self.toast(t("Fetching failing CI logs…").to_string());
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.or_else(|| Some(tc_lsp::servers::user_path()));
            let result = tc_git::ship::failed_ci_logs(&cli, &root, &web, &branch, path.as_deref());
            let _ = tx.send(AppMsg::Ship(ShipMsg::FailedCiLoaded {
                project,
                branch,
                pr_worktree,
                result,
            }));
            ctx.request_repaint();
        });
    }

    /// Reads conflicted files and `<<<<<<<`…`>>>>>>>` hunks off-thread and sends a structured
    /// merge conflict resolution prompt to the active agent.
    pub fn ship_resolve_conflicts(&mut self, project: ProjectId) {
        if self.ship.get(&project).is_some_and(|s| s.resolving_conflicts) {
            return;
        }
        let Some(folder) = self
            .ship
            .get(&project)
            .and_then(|s| s.root.clone())
            .or_else(|| self.project(project).map(|p| p.path.clone()))
        else {
            return;
        };
        let known_conflicts = self
            .ship
            .get(&project)
            .and_then(|s| s.facts.as_ref())
            .map(|f| (f.conflicts.clone(), f.busy));
        self.ship_mut(project).resolving_conflicts = true;
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let root = tc_git::repo_root(&folder).unwrap_or(folder);
            let (conflicts, busy) = match known_conflicts {
                Some((c, b)) if !c.is_empty() => (c, b),
                _ => {
                    let f = tc_git::ship::facts(&root);
                    (f.conflicts, f.busy)
                }
            };
            let collected = collect_conflict_hunks(&root, &conflicts);
            let _ = tx.send(AppMsg::Ship(ShipMsg::ConflictsCollected {
                project,
                busy,
                result: Ok(collected),
            }));
            ctx.request_repaint();
        });
    }
}

/// Extracts `<<<<<<<` … `=======` … `>>>>>>>` conflict hunks (with up to 3 lines of context)
/// from `content`, capped to keep prompts concise.
pub fn extract_conflict_hunks(content: &str, max_hunks: usize, max_bytes_per_hunk: usize) -> Vec<String> {
    let lines: Vec<&str> = content.lines().collect();
    let mut hunks = Vec::new();
    let mut i = 0usize;
    while i < lines.len() && hunks.len() < max_hunks {
        if lines[i].starts_with("<<<<<<<") {
            let start = i.saturating_sub(3);
            let mut end = i + 1;
            while end < lines.len() && !lines[end].starts_with(">>>>>>>") {
                end += 1;
            }
            let stop = (end + 4).min(lines.len());
            let mut snippet = format!("(lines {}-{})\n", start + 1, stop);
            for line in &lines[start..stop] {
                if snippet.len() + line.len() + 1 > max_bytes_per_hunk {
                    snippet.push_str("… (truncated)\n");
                    break;
                }
                snippet.push_str(line);
                snippet.push('\n');
            }
            hunks.push(snippet);
            i = (end + 1).min(lines.len());
        } else {
            i += 1;
        }
    }
    hunks
}

/// Collects conflict hunks for up to 12 conflicted files under `root` (skipping binary/huge files).
pub fn collect_conflict_hunks(root: &Path, paths: &[String]) -> Vec<ConflictFile> {
    const MAX_FILE_BYTES: u64 = 512 * 1024;
    let mut out = Vec::new();
    for rel in paths.iter().take(12) {
        let full = root.join(rel);
        let hunks = match std::fs::metadata(&full) {
            Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE_BYTES => match std::fs::read(&full) {
                Ok(bytes) if !bytes.iter().take(1024).any(|&b| b == 0) => {
                    let text = String::from_utf8_lossy(&bytes);
                    extract_conflict_hunks(&text, 6, 2_400)
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        out.push(ConflictFile { path: rel.clone(), hunks });
    }
    out
}

/// Formats a failing CI report into a direct, self-contained fix prompt for an AI coding agent.
pub fn format_failing_ci_prompt(report: &tc_git::ship::FailedCiReport) -> String {
    let mut out = format!(
        "CI workflow `{}` failed on branch `{}`.\n",
        report.workflow, report.branch
    );
    if !report.url.is_empty() {
        out.push_str(&format!("Run URL: {}\n", report.url));
    }
    out.push_str("\n## Failed CI Log Tail\n```\n");
    out.push_str(report.log.trim());
    out.push_str("\n```\n\nPlease diagnose the CI failure, fix the root cause in this repository, and run the relevant local tests/checks to verify it passes.\n");
    out
}

/// Formats conflicted files and their exact conflict markers into an AI conflict-resolution prompt.
pub fn format_conflict_prompt(files: &[ConflictFile], busy: Option<Busy>) -> String {
    let op = match busy {
        Some(Busy::Merge) => "git merge",
        Some(Busy::Rebase) => "git rebase",
        Some(Busy::CherryPick) => "git cherry-pick",
        Some(Busy::Revert) => "git revert",
        None => "git conflict",
    };
    let mut out = format!(
        "Please resolve the {op} conflicts in the following {} cleanly, preserving the intended behavior from both sides:\n",
        if files.len() == 1 { "file" } else { "files" }
    );
    for f in files {
        out.push_str(&format!("\n### `{}`\n", f.path));
        if f.hunks.is_empty() {
            out.push_str("(Inspect this file in the working tree — no standard text conflict markers extracted.)\n");
        } else {
            for h in &f.hunks {
                out.push_str("```diff\n");
                out.push_str(h.trim_end());
                out.push_str("\n```\n");
            }
        }
    }
    out.push_str("\nAfter resolving all conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`), verify the code builds/passes tests and stage the resolved files (`git add`). Do not force-push.\n");
    out
}

/// Paths with changes, one map per project root, for Review's checkboxes: whether a file goes
/// into the commit.
pub fn checked(files: &[tc_git::FileChange], uncommitted: &HashSet<String>, out: &HashSet<String>) -> Vec<String> {
    let mut paths = Vec::new();
    for f in files {
        if uncommitted.contains(&f.path) && !out.contains(&f.path) {
            paths.push(f.path.clone());
            if let Some(old) = &f.old_path {
                paths.push(old.clone());
            }
        }
    }
    paths
}

/// When the checks were read last, per project (polling while they run).
pub type ChecksAt = HashMap<ProjectId, Instant>;

#[cfg(test)]
mod tests {
    use super::*;
    use tc_git::ship::{Forge, Remote};

    fn facts(branch: &str, upstream: bool, unpushed: usize, web: bool) -> Facts {
        Facts {
            branch: Some(branch.into()),
            has_commits: true,
            remote: Some(Remote {
                name: "origin".into(),
                url: "git@github.com:acme/app.git".into(),
                web: web.then(|| Web { forge: Forge::GitHub, host: "github.com".into(), repo: "acme/app".into(), http: false }),
            }),
            upstream: upstream.then(|| format!("origin/{branch}")),
            unpushed,
            behind: 0,
            default_branch: Some("main".into()),
            busy: None,
            conflicts: Vec::new(),
        }
    }

    fn inputs<'a>(f: &'a Facts, files: usize, pr: Option<&'a Pr>) -> Inputs<'a> {
        Inputs { facts: f, files, prefs: ShipPrefs::default(), new_branch: None, base: None, pr, gh: true }
    }

    #[test]
    fn a_feature_branch_commits_pushes_and_opens_a_pull_request() {
        let f = facts("feature/cart", true, 0, true);
        let p = plan(&inputs(&f, 3, None));
        assert_eq!(p.steps, vec![StepKind::Commit, StepKind::Push, StepKind::PullRequest { gh: true }]);
        assert_eq!(label(&p), "Commit, Push & Create PR");
        assert_eq!(p.base.as_deref(), Some("main"));
        // Without gh the form opens instead.
        let p = plan(&Inputs { gh: false, ..inputs(&f, 3, None) });
        assert_eq!(label(&p), "Commit, Push & Open PR Form");
    }

    #[test]
    fn on_main_it_pushes_to_main() {
        let f = facts("main", true, 0, true);
        let p = plan(&inputs(&f, 2, None));
        assert_eq!(p.steps, vec![StepKind::Commit, StepKind::Push]);
        assert_eq!(label(&p), "Commit & Push");
        assert!(p.can_branch);
        // Branch & PR: the branch first, then the pull request from it.
        let p = plan(&Inputs { new_branch: Some("fix-rounding"), ..inputs(&f, 2, None) });
        assert_eq!(p.steps, vec![StepKind::Branch("fix-rounding".into()), StepKind::Commit, StepKind::Push, StepKind::PullRequest { gh: true }]);
        assert_eq!(p.branch, "fix-rounding");
        assert!(!p.can_branch);
    }

    #[test]
    fn commits_made_by_the_agent_are_pushed() {
        let f = facts("tc/cart", false, 2, true);
        let p = plan(&Inputs { base: Some("main"), ..inputs(&f, 0, None) });
        assert_eq!(p.steps, vec![StepKind::Push, StepKind::PullRequest { gh: true }]);
        assert_eq!(label(&p), "Push 2 Commits & Create PR");
    }

    #[test]
    fn an_open_pull_request_is_updated() {
        let f = facts("feature/cart", true, 0, true);
        let pr = Pr { number: 42, url: "u".into(), state: PrState::Open, checks: Checks::Pending };
        let p = plan(&inputs(&f, 1, Some(&pr)));
        assert_eq!(p.steps, vec![StepKind::Commit, StepKind::Push]);
        assert_eq!(p.updates, Some(42));
        assert_eq!(label(&p), "Commit & Push");
        // Nothing new: nothing to do.
        assert!(plan(&inputs(&f, 0, Some(&pr))).idle());
        // A merged request with nothing new is not opened again.
        let merged = Pr { state: PrState::Merged, ..pr };
        assert!(plan(&inputs(&f, 0, Some(&merged))).idle());
    }

    #[test]
    fn choices_and_remotes() {
        let f = facts("feature/cart", true, 0, true);
        let commit = ShipPrefs { action: ShipAction::Commit, draft: false };
        assert_eq!(plan(&Inputs { prefs: commit, ..inputs(&f, 1, None) }).steps, vec![StepKind::Commit]);
        let push = ShipPrefs { action: ShipAction::CommitPush, draft: false };
        assert_eq!(label(&plan(&Inputs { prefs: push, ..inputs(&f, 1, None) })), "Commit & Push");
        // A remote with no pages: no pull request.
        let f = facts("feature/cart", true, 0, false);
        let p = plan(&inputs(&f, 1, None));
        assert_eq!(p.steps, vec![StepKind::Commit, StepKind::Push]);
        assert!(p.no_pages);
        // No remote at all: commit only.
        let mut f = facts("feature/cart", true, 0, true);
        f.remote = None;
        assert_eq!(label(&plan(&inputs(&f, 1, None))), "Commit");
        // Pushed, no request yet, nothing new: the request alone.
        let f = facts("feature/cart", true, 0, true);
        assert_eq!(label(&plan(&inputs(&f, 0, None))), "Create PR");
    }

    #[test]
    fn blocked_states() {
        let mut f = facts("main", true, 0, true);
        f.busy = Some(Busy::Merge);
        f.conflicts = vec!["src/Header.tsx".into(), "src/cart.ts".into()];
        let p = plan(&inputs(&f, 2, None));
        assert!(p.blocked.as_deref().unwrap().contains("Header.tsx, cart.ts"));
        assert!(p.steps.is_empty());
        let mut f = facts("main", true, 0, true);
        f.branch = None;
        assert!(plan(&inputs(&f, 1, None)).blocked.is_some());
    }

    #[test]
    fn writer_keeps_diff_and_terminal_noise_out_of_the_message() {
        let leaked = "\x1b[31m+ PRIVATE_SOURCE + CHIP_WIDTH\n</stdin>\nERROR: unauthorized";
        assert!(!writer_failure(leaked).contains("PRIVATE_SOURCE"));
        assert!(validate_message(leaked).is_err());
        assert!(validate_message("diff --git a/a b/b\n+++ b/b").is_err());
        assert!(validate_message("Your workspace is out of credits.").is_err());
        assert!(validate_message("Fix account switching\n\nResume the existing conversation.").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn message_writer_uses_profile_and_diff_and_does_not_echo_failures() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("tc-writer-{}-{}", std::process::id(), next_work()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.as_os_str().to_owned();
        for (agent, exe) in [(AgentKind::Codex, "codex"), (AgentKind::Claude, "claude")] {
            let bin = root.join(exe);
            let prof = tc_core::model::AgentProfile {
                id: "fixture".into(), agent, config_dir: Some(root.join("isolated")), ..Default::default()
            };
            let script = r#"#!/bin/sh
[ "$TC_AGENT_PROFILE" = fixture ] || exit 1
[ -z "$TERNARYCODE_TOKEN" ] || exit 2
case "$0" in
    */codex) test "${CODEX_HOME##*/}" = isolated || exit 3 ;;
    */claude) test "${CLAUDE_CONFIG_DIR##*/}" = isolated || exit 4 ;;
esac
read -r line
if [ "$line" != expected-change ]; then
    echo "$line" >&2
    echo '</stdin>' >&2
    exit 5
fi
while [ "$#" -gt 0 ]; do
    if [ "$1" = -o ]; then echo 'Describe selected changes' > "$2"; exit 0; fi
    shift
done
echo 'Describe selected changes'
"#;
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
            let run = |diff| write_message(agent, Some(&prof), &root, &root, diff, Some(&path));
            assert_eq!(run("expected-change\n").unwrap(), "Describe selected changes");
            let err = run("+ PRIVATE_DIFF\n").unwrap_err();
            assert!(!err.contains("PRIVATE_DIFF") && !err.contains("stdin"));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn agents_answers_become_messages() {
        assert_eq!(clean_message("```\nFix the rounding.\n\n\n\nRound once.\n```"), "Fix the rounding\n\nRound once.");
        assert_eq!(clean_message("\"Add a badge\""), "Add a badge");
        assert_eq!(clean_message("# Add a badge\n\nBody"), "Add a badge\n\nBody");
    }

    #[test]
    fn shell_words() {
        assert_eq!(quote("src/a.ts"), "src/a.ts");
        if !cfg!(windows) {
            assert_eq!(quote("my file.ts"), "'my file.ts'");
            assert_eq!(quote("it's"), "\"it's\"");
            assert_eq!(quote("don't!"), "'don'\\''t!'");
            assert_eq!(chain(&["a".into(), "b".into()]), "a && b");
        } else {
            assert_eq!(quote("a,b"), "'a,b'");
            assert_eq!(quote("@args"), "'@args'");
        }
    }

    #[test]
    fn checked_files() {
        let f = |path: &str, old: Option<&str>| tc_git::FileChange {
            path: path.into(),
            old_path: old.map(String::from),
            kind: tc_git::ChangeKind::Modified,
            additions: Some(1),
            deletions: Some(0),
            binary: false,
        };
        let files = vec![f("a", None), f("b", Some("old-b")), f("c", None)];
        let uncommitted: HashSet<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        let out: HashSet<String> = ["a"].iter().map(|s| s.to_string()).collect();
        let paths = checked(&files, &uncommitted, &out);
        assert_eq!(paths, vec!["b".to_string(), "old-b".to_string()]);
        let mut state = Ship { out, ..Default::default() };
        state.sync_selection("tree", &paths, &files, &uncommitted);
        assert_eq!(state.message, "Update b");
        let generation = state.write_load;
        state.writing = Some(AgentKind::Codex);
        state.out.clear();
        state.sync_selection("tree", &checked(&files, &uncommitted, &state.out), &files, &uncommitted);
        assert_ne!(state.write_load, generation);
        assert!(state.writing.is_none());
        assert_eq!(state.message, "Update a and 1 other file");
        state.message = "Handwritten draft".into();
        state.edited = true;
        state.sync_selection("new-tree", &paths, &files, &uncommitted);
        assert_eq!(state.message, "Handwritten draft");
        state.message.clear();
        state.sync_selection("after-refresh", &paths, &files, &uncommitted);
        assert!(state.message.is_empty());
    }

    #[test]
    fn extracts_conflict_hunks_and_formats_prompts() {
        let src = "line1\nline2\n<<<<<<< HEAD\nlet x = 1;\n=======\nlet x = 2;\n>>>>>>> feat\nline8\n";
        let hunks = extract_conflict_hunks(src, 4, 2_000);
        assert_eq!(hunks.len(), 1);
        assert!(hunks[0].contains("<<<<<<< HEAD"));
        assert!(hunks[0].contains("let x = 2;"));
        let prompt = format_conflict_prompt(
            &[ConflictFile { path: "src/main.rs".into(), hunks }],
            Some(Busy::Merge),
        );
        assert!(prompt.contains("git merge conflicts"));
        assert!(prompt.contains("src/main.rs"));
        assert!(prompt.contains("<<<<<<< HEAD"));

        let ci = format_failing_ci_prompt(&tc_git::ship::FailedCiReport {
            run_id: "123".into(),
            workflow: "CI".into(),
            branch: "feat/x".into(),
            url: "https://github.com/acme/app/actions/runs/123".into(),
            log: "error[E0425]: cannot find value `foo`".into(),
        });
        assert!(ci.contains("CI workflow `CI` failed on branch `feat/x`"));
        assert!(ci.contains("error[E0425]"));
    }
}
