//! Worktrees for agent runs: Run Agent → New worktree makes a git worktree of the project on a
//! branch of its own (`tc/‹name›`), beside the repository by default, and starts the agent in
//! it. The worktree is a project with a parent: it is listed under its project and has tabs,
//! panes, Review and the editor like any other. Its work is reviewed since it
//! branched, merged by a command typed in its project's terminal (so git is seen as it is), and
//! removed with its folder, and with its branch once that is merged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use sha2::{Digest, Sha256};
use tc_core::ProjectId;
use tc_git::worktree as git;
use tc_core::model::{ProjectSave, WorktreePlace, WorktreeSave, WorktreeSetup};

use crate::actions::Action;
use crate::app::{App, AppMsg, ToastKind};
use crate::i18n::{t, tf};
use crate::project::{GitInfo, Project, Tab};

/// Declarative worktree settings parsed from `<repo>/.ternarycode.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoWorktreeConfig {
    /// Ignored relative paths to clone (via CoW when supported) into every new worktree.
    pub copy: Vec<String>,
    /// Optional setup command (`[worktree].setup` or `[worktree].run`). Never auto-executed until
    /// `setup_sha256` matches the project's explicitly trusted hash.
    pub setup: String,
    /// Optional default base branch (`[worktree].base`).
    pub base: Option<String>,
    /// Lowercase hex SHA-256 digest of `setup.trim()` when non-empty.
    pub setup_sha256: Option<String>,
}

/// What Run Agent needs to know about a repository before making a worktree of it.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub branches: Vec<String>,
    /// The branch checked out in the project's folder.
    pub current: Option<String>,
    /// Each branch's last commit: its short id and time (Unix seconds).
    pub last: HashMap<String, (String, i64)>,
    /// What git ignores at the top of the repository (folders end in `/`).
    pub ignored: Vec<String>,
    /// Optional declarative `.ternarycode.toml` worktree configuration found in the repository.
    pub repo_config: Option<RepoWorktreeConfig>,
}

/// A worktree made off the UI thread, or why it was not.
pub struct Made {
    pub root: ProjectId,
    pub name: String,
    pub branch: String,
    pub base: String,
    pub preset: Option<String>,
    pub model: Option<crate::actions::ModelSelection>,
    pub profile: Option<String>,
    /// Optional initial prompt to pass directly into the newly launched agent (e.g. GitHub Issue / PR review).
    pub initial_prompt: Option<String>,
    pub chat: Option<tc_core::model::ChatPaneSave>,
    result: Result<CreatedWorktree, String>,
}

/// Once Git has created the checkout, keep it accessible even if setup fails.
struct CreatedWorktree {
    start: String,
    path: PathBuf,
    copied: Result<Vec<String>, String>,
}

/// Run Agent's choices for a new worktree.
#[derive(Clone, Debug, Default)]
pub struct Form {
    /// Work in a new worktree (else in the project's folder).
    pub on: bool,
    /// Opened from a project. Provider selection happens in the new chat composer.
    pub quick: bool,
    pub name: String,
    /// The name was typed (else it follows the agent chosen).
    pub typed: bool,
    /// The branch it starts from (`None`: the one checked out).
    pub base: Option<String>,
}

/// A worktree's branch beside its base: commits ahead and behind, and whether it is merged
/// (it has commits of its own, all in the base now). Runs git: off the UI thread.
pub fn branch_state(path: &Path, wt: &WorktreeSave, info: &mut GitInfo) {
    if wt.base.is_empty() || info.branch != wt.branch {
        return;
    }
    if let Ok((ahead, behind)) = tc_git::worktree::ahead_behind(path, &wt.base, "HEAD") {
        info.ahead = ahead;
        info.behind = behind;
        if ahead > 0 {
            info.branch_files = tc_git::worktree::files_changed(path, &wt.base, "HEAD").unwrap_or(0);
        }
    }
    if let Some(head) = tc_git::worktree::head(path) {
        info.merged = head != wt.start && tc_git::worktree::is_ancestor(path, &head, &wt.base);
    }
}

/// Parses `.ternarycode.toml` content into [`RepoWorktreeConfig`].
pub fn parse_repo_config(src: &str) -> Option<RepoWorktreeConfig> {
    #[derive(serde::Deserialize)]
    struct RootToml {
        worktree: Option<WorktreeToml>,
    }
    #[derive(serde::Deserialize)]
    struct WorktreeToml {
        #[serde(default)]
        copy: Vec<String>,
        #[serde(default)]
        setup: Option<String>,
        #[serde(default)]
        run: Option<String>,
        #[serde(default)]
        base: Option<String>,
    }
    let parsed: RootToml = toml::from_str(src).ok()?;
    let wt = parsed.worktree?;
    let mut copy: Vec<String> = Vec::new();
    for raw in wt.copy {
        let rel = raw.trim().trim_end_matches('/').trim_end_matches('\\');
        if rel.is_empty()
            || Path::new(rel).is_absolute()
            || rel.split(['/', '\\']).any(|part| part.is_empty() || part == "." || part == "..")
        {
            continue;
        }
        let clean = rel.replace('\\', "/");
        if !copy.contains(&clean) {
            copy.push(clean);
        }
    }
    let setup = wt
        .setup
        .or(wt.run)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let setup_sha256 = (!setup.is_empty()).then(|| sha256_hex(setup.as_bytes()));
    let base = wt
        .base
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty() && tc_git::worktree::valid_branch(b));
    if copy.is_empty() && setup.is_empty() && base.is_none() {
        return None;
    }
    Some(RepoWorktreeConfig { copy, setup, base, setup_sha256 })
}

/// Computes lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Reads `<repo>/.ternarycode.toml` (falling back to the enclosing git repo root), bounded to 64 KB.
pub fn read_repo_config(repo: &Path) -> Option<RepoWorktreeConfig> {
    const MAX_BYTES: u64 = 64 * 1024;
    let direct = repo.join(".ternarycode.toml");
    let candidate = if direct.is_file() {
        direct
    } else {
        tc_git::repo_root(repo)?.join(".ternarycode.toml")
    };
    let meta = std::fs::metadata(&candidate).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&candidate).ok()?;
    parse_repo_config(&text)
}

/// Parses optional `[[prompts]]` entries from `<repo>/.ternarycode.toml`.
pub fn parse_repo_prompts(src: &str) -> Vec<tc_core::model::PromptTemplate> {
    #[derive(serde::Deserialize)]
    struct RootToml {
        #[serde(default)]
        prompts: Vec<PromptToml>,
    }
    #[derive(serde::Deserialize)]
    struct PromptToml {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        category: Option<String>,
    }
    let Ok(parsed) = toml::from_str::<RootToml>(src) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, p) in parsed.prompts.into_iter().enumerate() {
        let title = p.title.trim().to_string();
        let body = p.body.trim().to_string();
        if title.is_empty() || body.is_empty() {
            continue;
        }
        let id = p
            .id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("repo-prompt-{idx}"));
        let category = p
            .category
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Project".to_string());
        out.push(tc_core::model::PromptTemplate { id, title, body, category });
    }
    out
}

/// Reads optional `[[prompts]]` templates from `<repo>/.ternarycode.toml` (bounded to 64 KB).
pub fn read_repo_prompts(repo: &Path) -> Vec<tc_core::model::PromptTemplate> {
    const MAX_BYTES: u64 = 64 * 1024;
    let direct = repo.join(".ternarycode.toml");
    let candidate = if direct.is_file() {
        direct
    } else if let Some(root) = tc_git::repo_root(repo) {
        root.join(".ternarycode.toml")
    } else {
        return Vec::new();
    };
    let Ok(meta) = std::fs::metadata(&candidate) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(&candidate) else {
        return Vec::new();
    };
    parse_repo_prompts(&text)
}

/// The repository's branches, its current one, their last commits, what it ignores, and any
/// declarative `.ternarycode.toml` worktree configuration.
fn read_facts(root: &Path) -> Facts {
    let branches = tc_git::worktree::branches(root);
    let last = branches
        .iter()
        .take(60)
        .filter_map(|b| tc_git::worktree::commit_line(root, b).map(|c| (b.clone(), c)))
        .collect();
    let repo_config = read_repo_config(root);
    Facts {
        current: tc_git::worktree::current_branch(root),
        ignored: tc_git::worktree::ignored_top(root),
        branches,
        last,
        repo_config,
    }
}

/// Resolve setup entries relative to the checkout, without following a link in a
/// parent directory. A final symlink can be copied as a link on Unix.
fn checked_setup_path(root: &Path, rel: &Path, directory: bool) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind};
    use std::path::Component;
    let invalid = || Error::new(ErrorKind::InvalidInput, tf("Invalid worktree setup path: {}", &[&rel.to_string_lossy()]));
    let mut path = root.to_owned();
    let mut parts = rel.components().peekable();
    while let Some(part) = parts.next() {
        if part == Component::CurDir {
            continue;
        }
        let Component::Normal(name) = part else { return Err(invalid()) };
        if name.eq_ignore_ascii_case(".git") {
            return Err(invalid());
        }
        path.push(name);
        if directory || parts.peek().is_some() || cfg!(windows) {
            match std::fs::symlink_metadata(&path) {
                Ok(meta) => {
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        if meta.file_attributes() & 0x400 != 0 { // FILE_ATTRIBUTE_REPARSE_POINT
                            return Err(invalid());
                        }
                    }
                    if meta.is_symlink() {
                        return Err(invalid());
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    if path == root && !directory {
        return Err(invalid());
    }
    Ok(path)
}

pub(crate) fn copy_setup_entry(source: &Path, dest: &Path, entry: &str) -> std::io::Result<()> {
    let rel = Path::new(entry.trim());
    let from = checked_setup_path(source, rel, false)?;
    let to = checked_setup_path(dest, rel, false)?;
    copy_path_cow(&from, &to)
}

fn finish_worktree(repo: &Path, dir: &Path, inside: &Path, start: String, copy: &[String]) -> CreatedWorktree {
    // Another base branch might not contain the project subfolder. In that case
    // show the checkout root without copying files or executing anything there.
    let path = match checked_setup_path(dir, inside, true) {
        Ok(path) if path.is_dir() => path,
        _ => {
            let error = tf("Cannot open project folder {}. Opened the worktree root.", &[&inside.to_string_lossy()]);
            return CreatedWorktree { start, path: dir.to_owned(), copied: Err(error) };
        }
    };
    let copied = copy.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).map(|rel| {
        copy_setup_entry(repo, &path, rel).map_err(|e| format!("{}: {e}", path.join(rel).display()))?;
        Ok(rel.to_owned())
    }).collect();
    CreatedWorktree { start, path, copied }
}

/// Clones a file or directory using copy-on-write when the OS and filesystem support it
/// (`cp -c -R -P` APFS `clonefile` on macOS, `cp -a --reflink=auto` on Linux), falling back
/// cleanly to recursive Rust copy on cross-volume or non-CoW filesystems and Windows.
pub(crate) fn copy_path_cow(from: &Path, to: &Path) -> std::io::Result<()> {
    let _meta = std::fs::symlink_metadata(from)?;
    match std::fs::symlink_metadata(to) {
        Ok(_) => return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, to.display().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(target_os = "macos")]
    {
        if !to.exists() && std::fs::symlink_metadata(to).is_err() {
            let ok = std::process::Command::new("cp")
                .args(["-c", "-R", "-P", "--"])
                .arg(from)
                .arg(to)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return Ok(());
            }
            cleanup_partial_copy(to);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if !to.exists() && std::fs::symlink_metadata(to).is_err() {
            let ok = std::process::Command::new("cp")
                .args(["-a", "--reflink=auto", "--"])
                .arg(from)
                .arg(to)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return Ok(());
            }
            cleanup_partial_copy(to);
        }
    }
    copy_path_recursive(from, to)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cleanup_partial_copy(to: &Path) {
    if let Ok(m) = std::fs::symlink_metadata(to) {
        if m.file_type().is_dir() {
            let _ = std::fs::remove_dir_all(to);
        } else {
            let _ = std::fs::remove_file(to);
        }
    }
}

/// Copies a file or a folder (and what is in it) to `to`, making the folders above it.
fn copy_path_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_path_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
        }
        #[cfg(not(unix))]
        {
            std::fs::copy(from, to).map(|_| ())
        }
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// What a project never set up gives a new worktree: the `.env` files git ignores at its top
/// (a project rarely runs without them).
pub fn default_setup(ignored: Vec<String>) -> WorktreeSetup {
    WorktreeSetup { copy: ignored.into_iter().filter(|n| n.starts_with(".env") && !n.ends_with('/')).collect(), run: String::new() }
}

/// "Copies .env · runs nothing" (Run Agent's line about a project's setup).
pub fn setup_summary(setup: &WorktreeSetup) -> String {
    let copies = if setup.copy.is_empty() { t("Copies nothing").to_string() } else { tf("Copies {}", &[&setup.copy.join(", ")]) };
    let runs = if setup.run.trim().is_empty() { t("runs nothing").to_string() } else { tf("runs {}", &[setup.run.trim()]) };
    format!("{copies} · {runs}")
}

impl App {
    /// The project a worktree belongs to, else the project itself.
    pub fn root_project(&self, id: ProjectId) -> Option<&Project> {
        let p = self.project(id)?;
        match p.parent {
            Some(parent) => self.project(parent).or(Some(p)),
            None => Some(p),
        }
    }

    /// How a project is named where it is not under its parent: "ternary-engine › generics".
    pub fn project_label(&self, id: ProjectId) -> String {
        let Some(p) = self.project(id) else { return String::new() };
        match p.parent.and_then(|parent| self.project(parent)) {
            Some(parent) => format!("{} › {}", parent.name, p.name),
            None => p.name.clone(),
        }
    }

    /// The worktrees listed under a project.
    pub fn worktrees_of(&self, id: ProjectId) -> Vec<ProjectId> {
        self.projects.iter().filter(|p| p.parent == Some(id)).map(|p| p.id).collect()
    }

    /// What Run Agent needs to know about the repository at `root` (`None` while it is read,
    /// off the UI thread).
    pub fn worktree_facts(&mut self, root: &Path) -> Option<&Facts> {
        if !self.worktree_facts.contains_key(root) {
            self.worktree_facts.insert(root.to_path_buf(), None);
            let (tx, ctx, dir) = (self.app_tx.clone(), self.ctx.clone(), root.to_path_buf());
            self.rt.spawn_blocking(move || {
                let facts = read_facts(&dir);
                let _ = tx.send(AppMsg::WorktreeFacts(dir, facts));
                ctx.request_repaint();
            });
        }
        self.worktree_facts.get(root).and_then(Option::as_ref)
    }

    /// What a new worktree of a project gets: user's explicit per-project setup first, else
    /// `.ternarycode.toml` (with `setup` strictly gated on an explicit user SHA-256 trust match),
    /// else the `.env` files git ignores at its top.
    pub fn worktree_setup_of(&self, root: ProjectId) -> WorktreeSetup {
        let Some(p) = self.project(root) else { return WorktreeSetup::default() };
        if let Some(s) = &p.worktree_setup {
            return s.clone();
        }
        let facts = self.worktree_facts.get(&p.path).and_then(Option::as_ref);
        let ignored = facts.map(|f| f.ignored.clone()).unwrap_or_default();
        if let Some(cfg) = facts.and_then(|f| f.repo_config.as_ref()) {
            let copy = if cfg.copy.is_empty() { default_setup(ignored).copy } else { cfg.copy.clone() };
            let trusted = cfg.setup_sha256.is_some() && p.trusted_worktree_setup_hash == cfg.setup_sha256;
            let run = if trusted { cfg.setup.clone() } else { String::new() };
            return WorktreeSetup { copy, run };
        }
        default_setup(ignored)
    }

    /// Returns `(setup_cmd, sha256)` when `<repo>/.ternarycode.toml` defines a `[worktree].setup`
    /// command that the user has NOT yet trusted (and hasn't overridden via per-project setup).
    pub fn untrusted_repo_setup(&self, root: ProjectId) -> Option<(String, String)> {
        let p = self.project(root)?;
        if p.worktree_setup.is_some() {
            return None;
        }
        let cfg = self.worktree_facts.get(&p.path).and_then(Option::as_ref)?.repo_config.as_ref()?;
        let hash = cfg.setup_sha256.as_ref()?;
        if p.trusted_worktree_setup_hash.as_deref() == Some(hash.as_str()) {
            return None;
        }
        Some((cfg.setup.clone(), hash.clone()))
    }

    /// Explicitly trusts the `.ternarycode.toml` setup command hash for project `root`.
    pub fn trust_repo_worktree_setup(&mut self, root: ProjectId, hash: String) {
        if let Some(p) = self.project_mut(root) {
            p.trusted_worktree_setup_hash = Some(hash);
            self.mark_dirty();
        }
    }

    /// Where a new worktree called `name` of `root` goes.
    pub fn worktree_dir(&self, root: &Project, name: &str) -> PathBuf {
        let top = root.path.ancestors().find(|p| p.join(".git").exists()).unwrap_or(&root.path);
        let folder = top.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
        match self.settings.worktrees.place {
            WorktreePlace::Beside => top.parent().unwrap_or(top).join(format!("{folder}.worktrees")).join(name),
            WorktreePlace::DataFolder => crate::paths::data_dir().join("worktrees").join(folder).join(name),
        }
    }

    /// The branch a worktree called `name` gets.
    pub fn worktree_branch(&self, name: &str) -> String {
        format!("{}{}", self.settings.worktrees.prefix.trim(), name.trim())
    }

    /// Why a new worktree of `root` cannot be called `name`, if it cannot.
    pub fn worktree_name_problem(&self, root: ProjectId, name: &str) -> Option<String> {
        let p = self.project(root)?;
        let name = name.trim();
        if name.is_empty() {
            return Some(t("Type a name.").into());
        }
        let branch = self.worktree_branch(name);
        if name.contains('/') || !tc_git::worktree::valid_branch(name) || !tc_git::worktree::valid_branch(&branch) {
            return Some(t("Use letters, digits, - _ and . only.").into());
        }
        let facts = self.worktree_facts.get(&p.path).and_then(Option::as_ref);
        if facts.is_some_and(|f| f.branches.contains(&branch)) {
            return Some(tf("The branch {} exists already.", &[&branch]));
        }
        let dir = self.worktree_dir(p, name);
        if dir.exists() || self.projects.iter().any(|x| x.path == dir) {
            return Some(tf("{} exists already.", &[&crate::paths::contract_tilde(&dir)]));
        }
        None
    }

    /// A free name for a new worktree of `root` made for an agent: `claude-1`, `claude-2`…
    pub fn suggest_worktree_name(&self, root: ProjectId, agent: &str) -> String {
        let stem: String = agent.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let stem = stem.trim_matches('-');
        let stem = if stem.is_empty() { "agent" } else { stem };
        (1..1000).map(|n| format!("{stem}-{n}")).find(|n| self.worktree_name_problem(root, n).is_none()).unwrap_or_else(|| format!("{stem}-1"))
    }

    /// Makes the worktree off the UI thread (`git worktree add`, then CoW-cloning the setup's
    /// ignored files); [`App::on_worktree_made`] lists it and starts the agent in it.
    #[allow(clippy::too_many_arguments)]
    pub fn create_worktree(
        &mut self,
        root: ProjectId,
        preset: Option<String>,
        name: String,
        base: String,
        model: Option<crate::actions::ModelSelection>,
        profile: Option<String>,
        initial_prompt: Option<String>,
        chat: Option<tc_core::model::ChatPaneSave>,
    ) {
        let Some(p) = self.project(root) else { return };
        let name = name.trim().to_string();
        if let Some(problem) = self.worktree_name_problem(root, &name) {
            self.toast_err(tf("The worktree was not created: {}", &[&problem]));
            return;
        }
        let dir = self.worktree_dir(p, &name);
        let branch = self.worktree_branch(&name);
        let repo = p.path.clone();
        let saved = p.worktree_setup.clone();
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            // A project may be a folder inside its repository: the worktree holds the whole
            // repository, and the project is the same folder inside it.
            let top = tc_git::repo_root(&repo);
            let inside = top.as_ref().and_then(|top| repo.strip_prefix(top).ok()).unwrap_or(Path::new(""));
            // Resolve copy list: explicit per-project setup -> `.ternarycode.toml` -> `.env*` defaults.
            let copy_list: Vec<String> = match saved {
                Some(s) => s.copy,
                None => match read_repo_config(&repo).filter(|c| !c.copy.is_empty()) {
                    Some(cfg) => cfg.copy,
                    None => default_setup(tc_git::worktree::ignored_top(&repo)).copy,
                },
            };
            let result = (|| {
                if top.as_ref().is_none_or(|root| !repo.starts_with(root) || dir.starts_with(root)) {
                    return Err(t("Choose a location outside the source repository.").into());
                }
                if let Some(parent) = dir.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let start = tc_git::worktree::add(&repo, &dir, &branch, &base)?;
                Ok(finish_worktree(&repo, &dir, inside, start, &copy_list))
            })();
            let _ = tx.send(AppMsg::WorktreeMade(Box::new(Made {
                root,
                name,
                branch,
                base,
                preset,
                model,
                profile,
                initial_prompt,
                chat,
                result,
            })));
            ctx.request_repaint();
        });
    }

    /// Show the worktree under its project, start any configured setup in the terminal,
    /// then open the composer or launch the requested preset.
    pub fn on_worktree_made(&mut self, ctx: &egui::Context, made: Made) {
        let CreatedWorktree { start, path, copied } = match made.result {
            Ok(r) => r,
            Err(e) => {
                self.toast_err(tf("The worktree was not created: {}", &[&e]));
                return;
            }
        };
        let Some(color) = self.project(made.root).map(|p| p.color) else {
            self.toast_err(tf("The project was closed. Worktree created at {}", &[&path.to_string_lossy()]));
            return;
        };
        let setup = self.worktree_setup_of(made.root);
        let path = crate::paths::canonical(&path);
        let id = self.new_id();
        let size = self.grid_in(&tc_term::layout::Layout::Pane(0), 0);
        let pane = self.new_pane(ctx, id, path.clone(), size);
        let mut project = Project::from_save(&ProjectSave {
            id,
            name: made.name.clone(),
            path,
            color,
            parent: Some(made.root),
            worktree: Some(WorktreeSave { branch: made.branch, base: made.base.clone(), start }),
            preset: made.preset.clone(),
            ..Default::default()
        });
        project.tabs = vec![Tab { layout: tc_term::layout::Layout::Pane(pane), focused: pane, title: None, zoomed: None }];
        self.watch_project(ctx, &project);
        self.projects.push(project);
        if let Some(parent) = self.project_mut(made.root) {
            parent.folded = false;
        }
        self.sort_projects();
        self.refresh_git(id);
        self.dispatch(ctx, Action::SelectProject(id));
        if made.preset.is_none() {
            let agent = self.new_chat_agent(made.root);
            let profile = self.preferred_profile_for(agent, Some(made.root)).map(|p| p.id);
            self.create_native_tab(ctx, id, agent, profile, None);
        }
        let copied = match copied {
            Ok(files) => files,
            Err(e) => {
                self.toast_err(tf("Worktree {} created, but setup failed. {}", &[&made.name, &e]));
                self.mark_dirty();
                return;
            }
        };
        let preset = made.preset.as_ref().and_then(|id| self.presets().into_iter().find(|p| p.id == *id));
        let run = setup.run.trim();
        if !run.is_empty() && preset.as_ref().is_none_or(|p| p.agent.is_some()) && let Some(shell) = self.panes.get_mut(&pane) {
            shell.type_command(run.to_string());
            self.toast(t("Worktree setup is running in the terminal.").into());
        }
        let mut settings = made.chat.unwrap_or_default();
        if let Some(agent) = settings.agent.or_else(|| preset.as_ref().and_then(|p| p.agent)) {
            if !tc_chat::interactive(agent) {
                self.toast_err(t("Choose a native chat provider for the worktree.").into());
                self.mark_dirty();
                return;
            }
            if let Some(m) = &made.model {
                let (model, effort) = crate::model_catalog::chat_selection(agent, Some(&m.id), m.effort.as_deref());
                settings.model = model.map(str::to_owned);
                settings.effort = effort.map(str::to_owned);
            }
            settings.agent = Some(agent);
            settings.mode = settings.mode.or_else(|| self.default_chat_mode_for(agent));
            let profile = made.model.and_then(|m| m.profile).or(made.profile);
            if let Some(pid) = self.create_native_tab(ctx, id, agent, profile, None) {
                let mut chat = crate::chat::ChatSession::new(agent, Some(&settings), None);
                chat.worktree_prompt = made.initial_prompt.filter(|s| !s.trim().is_empty())
                    .map(|text| ((!run.is_empty()).then_some(pane), text, std::time::Instant::now()));
                self.chats.insert(pid, chat);
                self.ensure_chat_driver(pid);
            }
        } else if let Some(preset) = preset {
            let command = if run.is_empty() { preset.command } else { crate::ship::chain(&[run.to_owned(), preset.command]) };
            if let Some(shell) = self.panes.get_mut(&pane) { shell.type_command(command); }
        }
        let text = if copied.is_empty() {
            tf("Worktree {} created from {}", &[&made.name, &made.base])
        } else {
            tf("Worktree {} created from {} · copied {}", &[&made.name, &made.base, &copied.join(", ")])
        };
        self.toast_with(ToastKind::Worktree, text, None);
        self.mark_dirty();
    }

    /// A worktree's branch is merged now: once, offer to remove it (Settings → General →
    /// Worktrees can turn this off).
    pub fn offer_merged_removal(&mut self, id: ProjectId) {
        let offer = self.settings.worktrees.offer_remove;
        let Some(p) = self.project_mut(id) else { return };
        let Some(wt) = p.worktree.clone() else { return };
        if !offer || p.merge_offered || !p.git.as_ref().is_some_and(|g| g.merged) {
            return;
        }
        p.merge_offered = true;
        self.toast_with(ToastKind::Ok, tf("Merged {} into {}.", &[&wt.branch, &wt.base]), Some((t("Remove Worktree").into(), Action::RemoveWorktree(id))));
    }

    /// Check both before starting removal and before discarding the panes.
    /// Workers started inside a worktree are siblings in the sidebar but
    /// must integrate back into the actual source branch.
    pub(crate) fn merge_destination(&self, id: ProjectId) -> Option<&Project> {
        let child = self.project(id)?;
        let base = &child.worktree.as_ref()?.base;
        self.projects.iter().find(|p| p.id != id && p.parent == child.parent
            && p.worktree.as_ref().is_some_and(|wt| &wt.branch == base))
            .or_else(|| self.project(child.parent?))
    }

    pub(crate) fn worktree_has_drafts(&self, id: ProjectId) -> bool {
        self.editors.get(&id).is_some_and(|e| e.files.iter().any(|f| f.dirty() && !f.read_only))
            || self.project(id).is_some_and(|p| p.panes().iter().filter_map(|i| self.chats.get(i))
                .any(|c| c.turn_state.is_busy() || !c.composer_text.is_empty() || !c.attachments.is_empty() || !c.queued_prompts.is_empty() || c.worktree_prompt.is_some()))
    }

    pub fn remove_worktree_now(&mut self, id: ProjectId, delete_branch: bool) {
        let Some(p) = self.project(id) else { return };
        let Some(wt) = p.worktree.clone() else { return };
        if self.worktree_has_drafts(id) {
            self.toast_err(t("Save files and finish chats and drafts first.").into());
            return;
        }
        if p.missing {
            self.remove_project(id);
            return;
        }
        let Some(repo) = p.parent.and_then(|i| self.project(i)).map(|r| r.path.clone()) else { return };
        let (dir, name) = (p.path.clone(), p.name.clone());
        let Some(files) = self.worktree_dirty.get(&id).cloned() else {
            self.toast_err(t("Git status pending. Try again.").into());
            return;
        };
        if git::current_branch(&dir).as_ref() != Some(&wt.branch) {
            self.toast_err(t("Worktree branch changed.").into());
            return;
        }
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            // The worktree's top (the project may be a folder inside it).
            let result = match tc_git::repo_root(&dir) {
                Some(top) if dir.is_dir() && git::dirty_files(&top).as_ref() == Ok(&files) && git::current_branch(&top).as_ref() == Some(&wt.branch) =>
                    git::remove(&repo, &top, !files.is_empty()),
                _ => Err(t("Worktree changed.").into()),
            };
            let branch_error = if result.is_ok() && delete_branch && git::is_ancestor(&repo, &wt.branch, &wt.base) {
                git::delete_branch(&repo, &wt.branch, false).err()
            } else { None };
            let _ = tx.send(AppMsg::WorktreeRemoved(id, name, result, branch_error));
            ctx.request_repaint();
        });
    }

    /// Lists the files not committed in a worktree, off the UI thread (git's own summary counts
    /// a new folder once; Merge and Remove name each file).
    pub fn list_worktree_dirty(&mut self, id: ProjectId) {
        self.worktree_dirty.remove(&id);
        let Some(dir) = self.project(id).map(|p| p.path.clone()) else { return };
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            let _ = tx.send(AppMsg::WorktreeDirty(id, tc_git::worktree::dirty_files(&dir)));
            ctx.request_repaint();
        });
    }

    /// The files not committed in a worktree: as listed for it, else from its git summary.
    pub fn worktree_dirty_files(&self, id: ProjectId) -> Vec<String> {
        if let Some(files) = self.worktree_dirty.get(&id) {
            return files.clone();
        }
        let Some(p) = self.project(id) else { return Vec::new() };
        let mut files: Vec<String> = p
            .git
            .as_ref()
            .map(|g| g.changes.keys().filter_map(|f| f.strip_prefix(&p.path).ok()).map(|f| f.to_string_lossy().replace('\\', "/")).collect())
            .unwrap_or_default();
        files.sort();
        files
    }

    /// Suggests a clean default commit message when committing worktree changes before a merge:
    /// prefers an explicit Ship draft, else the
    /// worktree's name humanized (e.g. `update-readme-2` → `Update readme 2`).
    pub fn default_merge_commit_message(&self, id: ProjectId) -> String {
        if let Some(draft) = self.ship.get(&id).filter(|s| s.edited || s.written_by.is_some()).map(|s| s.message.trim()).filter(|m| !m.is_empty())
            && let Some(first) = draft.lines().next().map(str::trim).filter(|l| !l.is_empty())
        {
            return first.to_string();
        }
        let name = self.project(id).map(|p| p.name.as_str()).unwrap_or("worktree");
        humanize_worktree_name(name)
    }

    /// Commits all uncommitted files in the worktree off the UI thread, then notifies
    /// [`App::on_worktree_committed_for_merge`] to proceed into `git merge`.
    pub fn commit_and_merge_worktree(&mut self, id: ProjectId, message: String) {
        if self.worktree_has_drafts(id) {
            self.on_worktree_committed_for_merge(&self.ctx.clone(), id, Err(t("Save files and finish chats and drafts first.").into()));
            return;
        }
        let Some((dir, branch)) = self.project(id).and_then(|p| Some((p.path.clone(), p.worktree.as_ref()?.branch.clone()))) else {
            return;
        };
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            let result = if git::current_branch(&dir) == Some(branch) {
                git::commit_all(&dir, &message)
            } else {
                Err(t("Worktree branch changed.").into())
            };
            let _ = tx.send(AppMsg::WorktreeCommittedForMerge(id, result));
            ctx.request_repaint();
        });
    }

    /// Handles completion of [`App::commit_and_merge_worktree`]: on success closes the dialog and
    /// runs `git merge` in the parent project; on failure shows the git/hook error inside the dialog.
    pub fn on_worktree_committed_for_merge(&mut self, ctx: &egui::Context, id: ProjectId, result: Result<String, String>) {
        let name = self.project(id).map(|p| p.name.clone()).unwrap_or_default();
        let waiting_in_dialog = matches!(
            &self.dialog,
            Some(crate::app::Dialog::MergeWorktree { id: did, committing: true, .. }) if *did == id
        );
        match result {
            Ok(short) => {
                self.worktree_dirty.remove(&id);
                self.refresh_git(id);
                self.toast_with(ToastKind::Ok, tf("Committed {} in {}.", &[&short, &name]), None);
                if waiting_in_dialog {
                    Self::clear_merge_preview(ctx, id);
                    self.dialog = None;
                    self.merge_worktree_now(ctx, id);
                }
            }
            Err(err) => {
                if let Some(crate::app::Dialog::MergeWorktree { id: did, committing, error, .. }) = &mut self.dialog
                    && *did == id
                {
                    *committing = false;
                    *error = Some(err);
                } else {
                    self.toast_err(tf("Commit failed: {}", &[&err]));
                }
            }
        }
    }

    /// Types `git merge --no-ff --no-edit --no-overwrite-ignore ‹commit›` in a new tab of the worktree's project, so the
    /// merge and any conflict are seen and handled in a terminal (git's own message, no editor
    /// opening in the pane).
    pub fn merge_worktree_now(&mut self, ctx: &egui::Context, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let Some(repo) = self.merge_destination(id).map(|p| p.path.clone()) else { return };
        if self.worktree_has_drafts(id) {
            self.toast_err(t("Save files and finish chats and drafts first.").into());
            return;
        }
        let path = p.path.clone();
        let (tx, ctx) = (self.app_tx.clone(), ctx.clone());
        self.rt.spawn_blocking(move || {
            let check = (|| {
                let base = git::head(&repo).ok_or(t("Missing base commit"))?;
                let head = git::head(&path).ok_or(t("Missing worktree commit"))?;
                if !git::dirty_files(&repo)?.is_empty() { return Err(t("Commit or stash changes in the base project first.").into()); }
                let conflicts = git::merge_conflicts(&repo, &base, &head, Some(&repo))?;
                if !conflicts.is_empty() {
                    return Err(tf("Resolve conflicts in the worktree first · {}", &[&conflicts.join(", ")]));
                }
                Ok((base, head))
            })();
            let _ = tx.send(AppMsg::MergeChecked(id, check));
            ctx.request_repaint();
        });
    }

    pub(crate) fn merge_checked(&mut self, ctx: &egui::Context, id: ProjectId, base: &str, head: &str) {
        let Some(p) = self.project(id) else { return };
        let (Some(parent), Some(w)) = (self.merge_destination(id).map(|r| r.id), &p.worktree) else { return };
        if git::head(&p.path).as_deref() != Some(head)
            || self.project(parent).and_then(|r| git::head(&r.path)).as_deref() != Some(base)
            || git::current_branch(&p.path).as_ref() != Some(&w.branch)
            || self.project(parent).and_then(|r| git::current_branch(&r.path)).as_ref() != Some(&w.base)
        {
            self.toast_err(t("Check out the worktree branch and base.").into());
            return;
        }
        self.dispatch(ctx, Action::SelectProject(parent));
        self.dispatch(ctx, Action::NewTab);
        if let Some(pane) = self.current_pane()
            && let Some(p) = self.panes.get_mut(&pane)
        {
            p.type_command(format!("git merge --no-ff --no-edit --no-overwrite-ignore {head}"));
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TestOptions {
    pub enabled: bool,
    pub command: String,
    pub cleanup: bool,
}

impl App {
    pub(crate) fn can_clean_worker(&self,id: ProjectId) -> bool {
        let Some(project) = self.project(id) else { return false };
        let panes = project.panes();
        let [child] = panes.as_slice() else { return false };
        self.team.state(*child) == Some("done") && self.team.read_only(*child)
            && !self.panes.keys().any(|other| self.team.dependencies(*other).contains(child))
            && project.panel.pages.is_empty() && !self.worktree_has_drafts(id)
            && !self.panes.values().any(|p| p.project == id && p.id != *child)
    }

    pub(crate) fn test_and_merge(&mut self, id: ProjectId, options: &TestOptions) {
        let Some(project) = self.project(id) else { return };
        let Some(target) = self.merge_destination(id) else { return };
        let Some(wt) = project.worktree.clone() else { return };
        if self.worktree_has_drafts(id) || self.worktree_has_drafts(target.id) {
            self.toast_err(t("Save edits and finish pending work before testing.").into());
            return;
        }
        let Some((program,args)) = tc_chat::split_command_line(options.command.trim()) else { return };
        let (repo,path,parent) = (target.path.clone(),project.path.clone(),target.id);
        if !self.testing_merges.insert(id) { return; }
        let cleanup = options.cleanup;
        let (tx,ctx) = (self.app_tx.clone(), self.ctx.clone());
        let handle = self.rt.handle().clone();
        self.rt.spawn_blocking(move || {
            let result = (|| {
                let tmp = tempfile::Builder::new().prefix("tc-integration-").tempdir().map_err(|e|e.to_string())?;
                let dir = tmp.path().join("candidate");
                let candidate = git::Candidate::prepare(&repo,&path,&wt.base,&wt.branch,&dir)?;
                let result = (|| {
                    let mut cmd = tokio::process::Command::new(program);
                    cmd.current_dir(&dir).args(args).kill_on_drop(true)
                        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    for (key,_) in std::env::vars_os() {
                        let name = key.to_string_lossy();
                        if name.starts_with("TERNARYCODE_") || name.starts_with("GIT_") { cmd.env_remove(key); }
                    }
                    #[cfg(windows)]
                    cmd.creation_flags(0x0800_0000);
                    let status = handle.block_on(async {
                        tokio::time::timeout(std::time::Duration::from_secs(900),cmd.status()).await
                    }).map_err(|_| t("Test timed out."))?.map_err(|e| e.to_string())?;
                    if !status.success() { return Err(tf("Tests failed · {}", &[&status.to_string()])); }
                    let (reply,receive) = std::sync::mpsc::channel();
                    tx.send(AppMsg::CheckMergeSession(id,parent,reply)).map_err(|_| t("Session closed."))?;
                    ctx.request_repaint();
                    if receive.recv_timeout(std::time::Duration::from_secs(10)) != Ok(true) {
                        return Err(t("Workspace changed during the test. Check open drafts and tasks.").into());
                    }
                    candidate.integrate(&repo,&path,&wt.base,&wt.branch,&dir)?;
                    Ok(candidate.source().to_owned())
                })();
                if dir.join(".git").is_file() { let _ = git::remove(&repo,&dir,true); }
                result
            })();
            let _ = tx.send(AppMsg::TestedMerge(id,cleanup,result));
            ctx.request_repaint();
        });
        self.toast(t("Testing the combined commit in a temporary checkout…").into());
    }

    pub(crate) fn tested_merge_finished(&mut self, id: ProjectId, cleanup: bool, result: Result<String,String>) {
        self.testing_merges.remove(&id);
        let head = match result {
            Err(e) => {
                self.toast_err(tf("Merge stopped · {}", &[&e]));
                return;
            }
            Ok(head) => head,
        };
        self.toast_with(ToastKind::Ok,t("Tests passed · merged the tested commit").into(),None);
        let Some(target) = self.merge_destination(id) else { return };
        let (parent,repo) = (target.id,target.path.clone());
        self.refresh_git(parent);
        self.refresh_git(id);
        if !cleanup { return; }
        if !self.can_clean_worker(id) {
            self.toast(t("Kept the checkout because it is still in use.").into());
            return;
        }
        let Some(p) = self.project(id) else { return };
        let Some(wt) = p.worktree.clone() else { return };
        let (name,path) = (p.name.clone(),p.path.clone());
        let (tx,ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || {
            let result = git::remove_integrated(&repo,&path,&wt.branch,&head);
            let _ = tx.send(AppMsg::WorktreeRemoved(id,name,result,None));
            ctx.request_repaint();
        });
    }
}

/// Turns a slug like `update-readme-2` or `fix_auth` into a clean commit subject (`Update readme 2`).
fn humanize_worktree_name(name: &str) -> String {
    let words: Vec<&str> = name.split(['-', '_', '/']).filter(|s| !s.is_empty()).collect();
    if words.is_empty() {
        return "Worktree changes".to_string();
    }
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Worktree changes".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanizes_worktree_slugs_into_commit_subjects() {
        assert_eq!(humanize_worktree_name("update-readme-2"), "Update readme 2");
        assert_eq!(humanize_worktree_name("fix_auth_flow"), "Fix auth flow");
        assert_eq!(humanize_worktree_name("feat"), "Feat");
        assert_eq!(humanize_worktree_name("---"), "Worktree changes");
    }

    #[test]
    fn parses_ternarycode_toml_sanitizes_paths_and_hashes_setup() {
        let cfg = parse_repo_config(
            r#"
[worktree]
copy = [".env", "node_modules/", "../escape", "/etc/passwd", ".env", "apps/web/.env.local"]
setup = "pnpm install --frozen-lockfile"
base = "main"
"#,
        )
        .expect("valid config");
        assert_eq!(cfg.copy, vec![".env", "node_modules", "apps/web/.env.local"]);
        assert_eq!(cfg.setup, "pnpm install --frozen-lockfile");
        assert_eq!(cfg.base.as_deref(), Some("main"));
        let hash = cfg.setup_sha256.expect("setup hash");
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, sha256_hex(b"pnpm install --frozen-lockfile"));
        // Changing even one character of setup invalidates the trust hash.
        let cfg2 = parse_repo_config("[worktree]\nrun = \"pnpm install\"\n").unwrap();
        assert_ne!(cfg2.setup_sha256.as_deref(), Some(hash.as_str()));
        // Empty config returns None.
        assert!(parse_repo_config("[worktree]\n").is_none());

        let prompts_toml = r#"
[[prompts]]
title = "Deploy check"
category = "Release"
body = "Verify release checklist and run tests."
"#;
        let parsed_prompts = parse_repo_prompts(prompts_toml);
        assert_eq!(parsed_prompts.len(), 1);
        assert_eq!(parsed_prompts[0].title, "Deploy check");
        assert_eq!(parsed_prompts[0].category, "Release");
    }

    #[test]
    fn setup_failure_keeps_the_checkout_and_never_copies_into_a_fallback_folder() {
        let repo = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let dir = checkout.path();
        let project = dir.join("app");
        std::fs::write(repo.path().join(".env"), "local").unwrap();
        let finish = || finish_worktree(repo.path(), dir, Path::new("app"), "commit".into(), &[".env".into()]);
        let missing = finish();
        assert_eq!(missing.path, dir);
        assert!(missing.copied.is_err());
        assert!(!dir.join(".env").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(repo.path(), &project).unwrap();
            assert_eq!(finish().path, dir);
            std::fs::remove_file(&project).unwrap();
        }
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join(".env"), "tracked").unwrap();
        let collision = finish();
        assert_eq!(collision.path, project);
        assert_eq!(collision.start, "commit");
        assert!(collision.copied.is_err());
        assert_eq!(std::fs::read_to_string(project.join(".env")).unwrap(), "tracked");
        std::fs::remove_file(project.join(".env")).unwrap();
        assert_eq!(finish().copied.unwrap(), [".env"]);
    }

    #[test]
    fn setup_copy_stays_in_checkout() {
        let base = std::env::temp_dir().join(format!("tc-setup-test-{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(src.join("folder")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("folder/file"), "test").unwrap();
        for bad in [".", "./", "../src", "sub/../../other", ".git/config", "/tmp"] {
            assert_eq!(copy_setup_entry(&src, &dst, bad).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&base, dst.join("folder")).unwrap();
            assert!(copy_setup_entry(&src, &dst, "folder/file").is_err());
            assert!(!base.join("file").exists());
            assert!(checked_setup_path(&dst, Path::new("folder"), true).is_err());
            std::fs::remove_file(dst.join("folder")).unwrap();
        }
        copy_setup_entry(&src, &dst, "./folder/file").unwrap();
        assert_eq!(std::fs::read_to_string(dst.join("folder/file")).unwrap(), "test");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn copy_path_cow_clones_files_nested_dirs_and_symlinks() {
        let dir = std::env::temp_dir().join(format!("tc-cow-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let dst = dir.join("dst");
        std::fs::create_dir_all(src.join("nested/deep")).unwrap();
        std::fs::write(src.join("nested/deep/data.txt"), "hello cow\n").unwrap();
        std::fs::write(src.join("single.env"), "K=V\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("deep/data.txt", src.join("nested/link.txt")).unwrap();

        copy_path_cow(&src.join("single.env"), &dst.join("single.env")).unwrap();
        assert_eq!(copy_path_cow(&src.join("single.env"), &dst.join("single.env")).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists);
        copy_path_cow(&src.join("nested"), &dst.join("nested")).unwrap();

        assert_eq!(std::fs::read_to_string(dst.join("single.env")).unwrap(), "K=V\n");
        assert_eq!(std::fs::read_to_string(dst.join("nested/deep/data.txt")).unwrap(), "hello cow\n");
        #[cfg(unix)]
        {
            let link_meta = std::fs::symlink_metadata(dst.join("nested/link.txt")).unwrap();
            assert!(link_meta.file_type().is_symlink(), "symlink must stay a symlink");
            assert_eq!(std::fs::read_link(dst.join("nested/link.txt")).unwrap(), PathBuf::from("deep/data.txt"));
        }
        assert!(copy_path_cow(&src.join("missing"), &dst.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
