//! The earlier sessions of an agent in a project, read from the agent's own files, so that Run
//! Agent can continue any of them (not only the last). Nothing is written. Formats checked on
//! 13 Nov 2026 against Claude Code 2.1.323, Codex 0.166 and Gemini CLI 0.43.0:
//!
//! - Claude Code: `<config>/projects/<project path, every other character than a letter or a
//!   digit made '-'>/<session id>.jsonl`. Its title is a `custom-title` line (`/rename`), else
//!   an `ai-title` line, else the first prompt; `gitBranch` is on every message. The files grow
//!   to tens of MB: only their start and end are read.
//! - Codex: `<home>/sessions/YYYY/MM/DD/rollout-….jsonl`, whose first line (`session_meta`)
//!   has the id and the folder it ran in; titles in `<home>/session_index.jsonl`.
//! - Gemini CLI: `~/.gemini/tmp/<name>/chats/session-….jsonl`, `<name>` the project's entry in
//!   `~/.gemini/projects.json` (or the folder whose `.project_root` names it); the first line
//!   has the session id.
//!
//! OpenCode keeps its sessions in a database: it is not listed.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use serde_json::Value;
use tc_core::agent::AgentKind;

/// One earlier session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// What the agent's resume option takes.
    pub id: String,
    /// Its title, or its first prompt (one line).
    pub title: String,
    /// When it last changed.
    pub updated: SystemTime,
    pub branch: Option<String>,
}

/// Where each agent keeps its files.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Roots {
    /// Only for live lookups. Never invoke an installed CLI for synthetic/test roots.
    pub devin: Option<PathBuf>,
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub gemini: PathBuf,
    pub antigravity: PathBuf,
}

impl Roots {
    /// The agents' defaults under `home`, or where their own variables move them.
    pub fn from_env(home: &Path) -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let gemini = var("GEMINI_CONFIG_DIR")
            .or_else(|| var("GEMINI_CLI_HOME").map(|h| h.join(".gemini")))
            .unwrap_or_else(|| home.join(".gemini"));
        let antigravity = var("AGY_DATA_DIR")
            .unwrap_or_else(|| home.join(".gemini").join("antigravity-cli"));
        Self {
            devin: devin_executable(home),
            claude: var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")),
            codex: var("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            gemini,
            antigravity,
        }
    }

    /// The defaults under `home` only (tests).
    pub fn under(home: &Path) -> Self {
        Self {
            devin: None,
            claude: home.join(".claude"),
            codex: home.join(".codex"),
            gemini: home.join(".gemini"),
            antigravity: home.join(".gemini").join("antigravity-cli"),
        }
    }
}

/// Whether the agent's sessions can be listed (and resumed by id).
pub fn listable(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Claude | AgentKind::Codex | AgentKind::Gemini | AgentKind::Antigravity | AgentKind::Devin)
}

pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.len() <= 128
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The command that continues session `id`: the preset's own command (its flags kept) with the
/// agent's option for it. `None` for other agents, or an id that is not plainly one.
pub fn resume_command(agent: AgentKind, command: &str, id: &str) -> Option<String> {
    if !valid_session_id(id) {
        return None;
    }
    let command = command.trim();
    match agent {
        AgentKind::Claude | AgentKind::Gemini | AgentKind::Devin => Some(format!("{command} --resume {id}")),
        AgentKind::Codex => Some(format!("{command} resume {id}")),
        AgentKind::Antigravity => Some(format!("{command} --conversation {id}")),
        AgentKind::OpenCode => Some(format!("{command} --session {id}")),
        _ => None,
    }
}

/// The option that starts the agent without asking before each action (`None` when it has
/// none). Checked: Claude Code 2.1.323, Codex 0.166, Gemini CLI 0.43.0; Antigravity CLI from its
/// documentation (17 Nov 2026).
pub fn skip_permissions_flag(agent: AgentKind) -> Option<&'static str> {
    match agent {
        AgentKind::Claude => Some("--dangerously-skip-permissions"),
        AgentKind::Devin => Some("--permission-mode=dangerous"),
        AgentKind::Codex => Some("--dangerously-bypass-approvals-and-sandbox"),
        AgentKind::Gemini => Some("--yolo"),
        AgentKind::Antigravity => Some("--dangerously-skip-permissions"),
        _ => None,
    }
}

/// The agent's sessions in `project`, newest first, at most `limit`.
pub fn list(agent: AgentKind, project: &Path, roots: &Roots, limit: usize) -> Vec<Session> {
    let mut out = match agent {
        AgentKind::Devin => roots.devin.as_deref().and_then(|bin| devin_sessions(bin, project)).unwrap_or_default(),
        AgentKind::Claude => claude(project, &roots.claude, limit),
        AgentKind::Codex => codex(project, &roots.codex, limit),
        AgentKind::Gemini => gemini(project, &roots.gemini, limit),
        AgentKind::Antigravity => antigravity(project, &roots.antigravity, limit),
        _ => Vec::new(),
    };
    out.sort_by_key(|s| std::cmp::Reverse(s.updated));
    // One row per session (Codex can keep a session in more than one file): its newest.
    let mut seen = std::collections::HashSet::new();
    out.retain(|s| seen.insert(s.id.clone()));
    out.truncate(limit);
    out
}

// ----- reading --------------------------------------------------------------------------------

pub fn devin_executable(home: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([home.join(".local/bin"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")])
        .filter(|d| d.is_absolute())
        .map(|d| d.join(if cfg!(windows) { "devin.exe" } else { "devin" }))
        .find(|bin| bin.is_file())
}

// Read-only, bounded CLI queries. Do not open Devin's live database or store its auth output.
fn devin_query(bin: &Path, cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.current_dir(cwd).args(args).args(["--process-model", "in-process"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut data = Vec::new();
        pipe.take(8 * 1024 * 1024).read_to_end(&mut data).ok()?;
        Some(data)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if start.elapsed() < Duration::from_secs(4) => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    reader.join().ok()?
}

fn devin_sessions(bin: &Path, project: &Path) -> Option<Vec<Session>> {
    parse_devin_sessions(&devin_query(bin, project, &["list", "--format", "json"])?, project)
}

pub fn devin_signed_in(bin: &Path, home: &Path) -> Option<bool> {
    // Both "Logged in" and "Not logged in" exit successfully. Unknown output is inconclusive.
    let bytes = devin_query(bin, home, &["auth", "status"])?;
    let status = std::str::from_utf8(&bytes).ok()?.trim_start();
    if status.starts_with("Not logged in") {
        Some(false)
    } else if status.starts_with("Logged in") {
        Some(true)
    } else {
        None
    }
}

fn parse_devin_sessions(data: &[u8], project: &Path) -> Option<Vec<Session>> {
    let rows: Vec<Value> = serde_json::from_slice(data).ok()?;
    Some(rows.iter().filter_map(|row| {
        let id = row["id"].as_str()?;
        if !valid_session_id(id) || !same_folder(Path::new(row["working_directory"].as_str()?), project) {
            return None;
        }
        let title = row["title"].as_str().unwrap_or("").trim().lines().next().unwrap_or(id);
        let updated = SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(row["last_activity_at"].as_u64()?))?;
        Some(Session { id: id.into(), title: title.chars().take(160).collect(), updated, branch: None })
    }).collect())
}

/// The complete lines in the first `head` and the last `tail` bytes of a file (a line cut at
/// either edge is left out). The two overlap when the file is small.
fn edges(path: &Path, head: u64, tail: u64) -> (Vec<String>, Vec<String>) {
    let Ok(mut f) = File::open(path) else {
        return (Vec::new(), Vec::new());
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut first = Vec::new();
    let _ = (&mut f).take(head).read_to_end(&mut first);
    let whole_head = len <= head;
    let mut last = Vec::new();
    if !whole_head {
        // Never overlap the already-read `head` slice (prevents double-counting in usage scans).
        let from = len.saturating_sub(tail).max(head);
        let aligned_start = if from > 0 && from < len && f.seek(SeekFrom::Start(from - 1)).is_ok() {
            let mut prev = [0u8; 1];
            f.read_exact(&mut prev).is_ok() && prev[0] == b'\n'
        } else {
            false
        };
        if from < len && f.seek(SeekFrom::Start(from)).is_ok() {
            let _ = (&mut f).take(tail).read_to_end(&mut last);
        }
        // The first line of the tail may be cut unless `from` landed right after a newline.
        if from > 0 && !aligned_start && !last.is_empty() {
            match last.iter().position(|b| *b == b'\n') {
                Some(i) => last.drain(..=i),
                None => last.drain(..),
            };
        }
    }
    let lines = |bytes: &[u8], keep_last: bool| -> Vec<String> {
        let text = String::from_utf8_lossy(bytes);
        let mut v: Vec<String> = text.split('\n').map(str::to_string).collect();
        // The last piece is cut unless the read reached the end.
        if !keep_last {
            v.pop();
        }
        v.retain(|l| !l.trim().is_empty());
        v
    };
    (lines(&first, whole_head), lines(&last, true))
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string).filter(|s| !s.trim().is_empty())
}

/// One line, short.
fn one_line(s: &str) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 120 {
        return line;
    }
    let mut out: String = line.chars().take(119).collect();
    out.push('…');
    out
}

/// The text of a message's content: a string, or blocks with `text`.
fn content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(blocks) => blocks.iter().find_map(|b| text(&b["text"])),
        _ => None,
    }
}

/// A prompt the user typed (not a command, a hook's or the tool's own text).
fn typed_prompt(s: &str) -> bool {
    let s = s.trim_start();
    !s.is_empty() && !s.starts_with('<') && !s.starts_with('/') && !s.starts_with("Caveat:") && !s.starts_with('[')
}

// ----- Claude Code ----------------------------------------------------------------------------

/// Strips the Windows `\\?\` / `\\?\UNC\` verbatim prefix from canonicalized paths so
/// `claude_dir_name` matches Claude Code's folder naming (`C--Users-...`, not `----C--...`).
fn strip_verbatim_str(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

pub(crate) fn strip_verbatim(path: &Path) -> PathBuf {
    PathBuf::from(strip_verbatim_str(&path.to_string_lossy()))
}

/// Decodes a `file://` URI (including percent-encoding and Windows `/C:/...` leading slash)
/// or returns plain filesystem paths unchanged.
fn decode_workspace_uri(ws_raw: &str) -> PathBuf {
    let Some(rest) = ws_raw.strip_prefix("file://") else {
        return PathBuf::from(ws_raw);
    };
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = path_part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8_lossy(&out);
    let b = decoded.as_bytes();
    // Windows `file:///C:/Users/...` -> `C:/Users/...` (or `C:\Users\...` on Windows).
    let normalized = if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        let drive = b[1].to_ascii_uppercase() as char;
        let tail = &decoded[2..];
        if cfg!(windows) {
            format!("{drive}{}", tail.replace('/', "\\"))
        } else {
            format!("{drive}{tail}")
        }
    } else if cfg!(windows) {
        decoded.replace('/', "\\")
    } else {
        decoded.into_owned()
    };
    PathBuf::from(normalized)
}

/// The folder name Claude Code keeps a project's sessions under.
pub fn claude_dir_name(project: &Path) -> String {
    project.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

fn claude(project: &Path, root: &Path, limit: usize) -> Vec<Session> {
    // The folder as given and as it really is (Claude Code names it after the real path; a
    // project added through a link has both).
    let mut dirs = vec![root.join("projects").join(claude_dir_name(project))];
    if let Ok(real) = fs::canonicalize(project) {
        let real = strip_verbatim(&real);
        let dir = root.join("projects").join(claude_dir_name(&real));
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    // Newest first: only those are read.
    let mut files: Vec<(SystemTime, PathBuf)> = dirs
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flat_map(|r| r.flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter(|p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.len() == 36 && s.matches('-').count() == 4))
        .map(|p| (modified(&p), p))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.into_iter().filter_map(|(updated, path)| claude_session(&path, updated)).take(limit).collect()
}

fn claude_session(path: &Path, updated: SystemTime) -> Option<Session> {
    let id = path.file_stem()?.to_str()?.to_string();
    let (head, tail) = edges(path, 64 * 1024, 512 * 1024);
    let (mut custom, mut ai, mut first, mut last_prompt, mut branch) = (None, None, None, None, None);
    for (from_tail, line) in head.iter().map(|l| (false, l)).chain(tail.iter().map(|l| (true, l))) {
        // Quick pre-filter: only parse lines that might be one of the relevant entry types.
        const NEEDLES: &[&str] = &[
            "\"type\":\"custom-title\"",
            "\"type\":\"ai-title\"",
            "\"type\":\"last-prompt\"",
            "\"type\":\"user\"",
        ];
        if !NEEDLES.iter().any(|k| line.contains(k)) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("custom-title") => custom = text(&v["customTitle"]).or(custom),
            Some("ai-title") => ai = text(&v["aiTitle"]).or(ai),
            Some("last-prompt") => last_prompt = text(&v["lastPrompt"]).or(last_prompt),
            Some("user") => {
                if v["isSidechain"].as_bool() == Some(true) {
                    continue;
                }
                if let Some(b) = text(&v["gitBranch"]) {
                    branch = Some(b);
                }
                if !from_tail && first.is_none() && v["isMeta"].as_bool() != Some(true) {
                    first = content_text(&v["message"]["content"]).filter(|s| typed_prompt(s));
                }
            }
            _ => continue,
        }
    }
    let title = custom.or(ai).or(first).or(last_prompt)?;
    Some(Session { id, title: one_line(&title), updated, branch })
}

// ----- Codex ----------------------------------------------------------------------------------

/// The folders under `dir` (or its files), newest name first.
pub(crate) fn names_desc(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    v
}

fn same_folder(a: &Path, b: &Path) -> bool {
    same_folder_canon(a, b, fs::canonicalize(b).ok().as_deref())
}

fn same_folder_canon(a: &Path, b: &Path, b_canon: Option<&Path>) -> bool {
    a == b || b_canon.is_some_and(|y| fs::canonicalize(a).ok().as_deref() == Some(y))
}

fn codex(project: &Path, root: &Path, limit: usize) -> Vec<Session> {
    // Titles: the index, the last entry for an id winning.
    let mut titles: HashMap<String, String> = HashMap::new();
    if let Ok(f) = File::open(root.join("session_index.jsonl")) {
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && let (Some(id), Some(name)) = (text(&v["id"]), text(&v["thread_name"]))
            {
                titles.insert(id, name);
            }
        }
    }
    let project_canon = fs::canonicalize(project).ok();
    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    // A resumed thread keeps its original date directory. Apply the scan
    // budget to recently written rollouts, not the newest creation dates.
    let mut files: Vec<_> = codex_files(root).map(|f| (modified(&f), f)).collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    for (_, file) in files.into_iter().take(2000) {
        if out.len() >= limit { break; }
        if let Some(s) = codex_session(&file, project, project_canon.as_deref(), &titles)
            && seen_ids.insert(s.id.clone())
        {
            out.push(s);
        }
    }
    out
}

/// Codex stores generated instructions with the user role.
pub fn is_codex_synthetic_user_block(t: &str) -> bool {
    let trimmed = t.trim_start();
    trimmed.starts_with("<environment_context>")
        || trimmed.starts_with("<permissions")
        || trimmed.starts_with("<user_instructions>")
        || trimmed.starts_with("<INSTRUCTIONS>")
        || trimmed.starts_with("<AGENTS.md")
        || trimmed.starts_with("# AGENTS.md instructions")
        || trimmed.starts_with("<turn_aborted>")
        || trimmed.starts_with("<skill")
        || trimmed.starts_with("<multi_agent")
}

/// Rollouts may have only response items, only events, or both.
fn codex_prompt_line(line: &str) -> Option<String> {
    if !line.contains("user_message") && !line.contains("UserMessage") && !line.contains("\"user\"") {
        return None;
    }
    let record: Value = serde_json::from_str(line).ok()?;
    let p = &record["payload"];
    let visible = |s: &str| {
        let s = s.trim();
        !s.is_empty() && !is_codex_synthetic_user_block(s)
            && !s.starts_with("<image name=[Image #") && s != "</image>"
    };
    let content = match p["type"].as_str()? {
        "user_message" => return text(&p["message"]).filter(|s| visible(s)),
        "item_completed" if p["item"]["type"] == "UserMessage" => &p["item"]["content"],
        "message" if record["type"] == "response_item" && p["role"] == "user" => &p["content"],
        _ => return None,
    };
    if let Some(s) = content.as_str() { return visible(s).then(|| s.to_owned()); }
    content.as_array()?.iter().filter_map(|b| b["text"].as_str()).find(|s| visible(s)).map(str::to_owned)
}

fn codex_session(path: &Path, project: &Path, project_canon: Option<&Path>, titles: &HashMap<String, String>) -> Option<Session> {
    let f = File::open(path).ok()?;
    let mut lines = BufReader::new(f).lines().map_while(Result::ok);
    let meta: Value = serde_json::from_str(&lines.next()?).ok()?;
    let payload = &meta["payload"];
    // Provider-owned threads are inspected through the parent, never resumed as main chats.
    if payload["source"].get("subagent").is_some() || payload["source"] == "subagent" {
        return None;
    }
    let cwd = text(&payload["cwd"])?;
    if !same_folder_canon(Path::new(&cwd), project, project_canon) {
        return None;
    }
    let id = text(&payload["id"]).or_else(|| text(&payload["session_id"]))?;
    let mut branch = text(&payload["git"]["branch"]);
    let title = match titles.get(&id) {
        Some(t) => Some(t.clone()),
        // Else its first prompt, near the start.
        None => lines.take(400).find_map(|l| {
            let prompt = codex_prompt_line(&l)?;
            if branch.is_none() {
                let v: Value = serde_json::from_str(&l).ok()?;
                branch = text(&v["payload"]["git"]["branch"]);
            }
            Some(prompt)
        }),
    }?;
    Some(Session { id, title: one_line(&title), updated: modified(path), branch })
}

// ----- Gemini CLI -----------------------------------------------------------------------------

/// Resolves the actual Gemini state directory (Gemini CLI writes under `$GEMINI_CLI_HOME/.gemini`,
/// whereas direct config roots may already point at `.gemini`).
fn gemini_state_root(root: &Path) -> PathBuf {
    let nested = root.join(".gemini");
    if nested.join("tmp").is_dir() || nested.join("projects.json").is_file() {
        nested
    } else {
        root.to_path_buf()
    }
}

/// The folder under `<root>/tmp` that holds the project's chats.
fn gemini_dir(project: &Path, root: &Path) -> Option<PathBuf> {
    let root = gemini_state_root(root);
    let tmp = root.join("tmp");
    if let Ok(text) = fs::read_to_string(root.join("projects.json"))
        && let Ok(v) = serde_json::from_str::<Value>(&text)
        && let Some(map) = v["projects"].as_object()
    {
        for (path, name) in map {
            if let Some(name) = name.as_str()
                && same_folder(Path::new(path), project)
            {
                return Some(tmp.join(name));
            }
        }
    }
    names_desc(&tmp).into_iter().find(|d| {
        fs::read_to_string(d.join(".project_root")).is_ok_and(|p| same_folder(Path::new(p.trim()), project))
    })
}

fn gemini(project: &Path, root: &Path, limit: usize) -> Vec<Session> {
    let Some(dir) = gemini_dir(project, root) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = names_desc(&dir.join("chats"))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .map(|p| (modified(&p), p))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .into_iter()
        .filter_map(|(updated, path)| {
            let (head, _) = edges(&path, 256 * 1024, 0);
            let meta: Value = serde_json::from_str(head.first()?).ok()?;
            let id = text(&meta["sessionId"])?;
            let title = head.iter().skip(1).find_map(|l| {
                if !l.contains("\"type\":\"user\"") {
                    return None;
                }
                let v: Value = serde_json::from_str(l).ok()?;
                content_text(&v["content"]).filter(|s| typed_prompt(s) && !s.trim_start().starts_with('?'))
            })?;
            Some(Session { id, title: one_line(&title), updated, branch: None })
        })
        .take(limit)
        .collect()
}

// ----- Antigravity CLI ------------------------------------------------------------------------

/// Resolves the Antigravity CLI history file (`~/.gemini/antigravity-cli/history.jsonl`).
fn antigravity_history(root: &Path) -> Option<PathBuf> {
    let direct = root.join("history.jsonl");
    if direct.is_file() {
        return Some(direct);
    }
    let nested = root.join("antigravity-cli").join("history.jsonl");
    if nested.is_file() {
        return Some(nested);
    }
    let dot = root.join(".gemini").join("antigravity-cli").join("history.jsonl");
    dot.is_file().then_some(dot)
}

/// Resolves the Antigravity CLI workspace -> last conversation cache (`cache/last_conversations.json`).
fn antigravity_last_conversations(root: &Path) -> Option<PathBuf> {
    antigravity_dirs(root, "cache")
        .into_iter()
        .map(|d| d.join("last_conversations.json"))
        .find(|p| p.is_file())
}

/// Returns `(updated, title)` for an Antigravity conversation from its `annotations/<id>.pbtxt` or
/// `brain/<id>/.system_generated/logs/transcript.jsonl`, when a real title or typed user prompt
/// exists on disk (filters out empty slash-command-only sessions like `/usage` or `/logout`).
fn antigravity_brain_info(root: &Path, id: &str) -> Option<(SystemTime, String)> {
    let ann_path = antigravity_dirs(root, "annotations")
        .into_iter()
        .map(|d| d.join(format!("{id}.pbtxt")))
        .find(|p| p.is_file());
    let log_path = antigravity_dirs(root, "brain")
        .into_iter()
        .map(|b| antigravity_log(&b.join(id)))
        .find(|p| p.is_file());
    let title = antigravity_title(root, id).or_else(|| {
        log_path
            .as_deref()
            .and_then(antigravity_first_request)
            .map(|(_, t)| t)
            .filter(|t| typed_prompt(t))
    })?;
    let updated = [ann_path.as_deref(), log_path.as_deref()]
        .into_iter()
        .flatten()
        .map(modified)
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    Some((updated, one_line(&title)))
}

/// Fallback prompt title for an Antigravity conversation from `history.jsonl` before its
/// annotation or transcript log has been flushed to disk.
fn antigravity_history_prompt(root: &Path, id: &str) -> Option<String> {
    let hist = antigravity_history(root)?;
    let (head, tail) = edges(&hist, 256 * 1024, 2 * 1024 * 1024);
    for line in head.iter().chain(tail.iter()) {
        if !line.contains(id) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["conversationId"].as_str() != Some(id) {
            continue;
        }
        if v["type"].as_str() == Some("slash_command") {
            continue;
        }
        if let Some(d) = v["display"].as_str().map(one_line).filter(|s| typed_prompt(s) && !s.is_empty()) {
            return Some(d);
        }
    }
    None
}

fn antigravity(project: &Path, root: &Path, limit: usize) -> Vec<Session> {
    let project_canon = fs::canonicalize(project).ok();
    let mut ws_cache: HashMap<String, bool> = HashMap::new();
    let mut matches_project = |ws_raw: &str| -> bool {
        *ws_cache.entry(ws_raw.to_string()).or_insert_with(|| {
            let ws = decode_workspace_uri(ws_raw);
            same_folder_canon(&ws, project, project_canon.as_deref())
        })
    };

    // First pass over `history.jsonl` across ALL workspaces so each `conversationId` is bound to
    // its origin workspace (the first non-slash workspace where it started). This keeps sessions
    // strictly isolated per project path even if someone later uses `/resume` from another folder,
    // and filters out empty slash-command-only entries (`/usage`, `/resume`, `/logout`).
    let mut origin_ws: HashMap<String, String> = HashMap::new();
    let mut by_id: HashMap<String, (SystemTime, String)> = HashMap::new();
    if let Some(hist) = antigravity_history(root) {
        let hist_mtime = modified(&hist);
        let (head, tail) = edges(&hist, 256 * 1024, 2 * 1024 * 1024);
        for line in head.iter().chain(tail.iter()) {
            if !line.contains("conversationId") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let Some(ws_raw) = v["workspace"].as_str() else { continue };
            let Some(id) = text(&v["conversationId"]).filter(|s| valid_session_id(s)) else { continue };
            let display = v["display"].as_str().map(one_line).unwrap_or_default();
            let is_slash = v["type"].as_str() == Some("slash_command") || !typed_prompt(&display);
            if is_slash {
                continue;
            }
            let origin = origin_ws.entry(id.clone()).or_insert_with(|| ws_raw.to_string());
            if !matches_project(origin) {
                continue;
            }
            let ts_ms = v["timestamp"].as_u64().unwrap_or(0);
            let updated = if ts_ms > 10_000_000_000 {
                SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(ts_ms)
            } else if ts_ms > 0 {
                SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(ts_ms)
            } else {
                hist_mtime
            };
            let entry = by_id.entry(id).or_insert_with(|| (updated, String::new()));
            if updated > entry.0 {
                entry.0 = updated;
            }
            if entry.1.is_empty() && !display.is_empty() {
                entry.1 = display;
            }
        }
    }

    // Also inspect `cache/last_conversations.json` so sessions launched externally or via `-i`/`-p`
    // (which update the per-workspace cache + `brain/` without appending interactive `history.jsonl`
    // lines) still sync immediately under their workspace—while never crossing origin workspaces.
    if let Some(last_path) = antigravity_last_conversations(root)
        && let Ok(raw) = fs::read_to_string(&last_path)
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
    {
        for (ws_raw, val) in map {
            if !matches_project(&ws_raw) {
                continue;
            }
            let Some(id) = text(&val).filter(|s| valid_session_id(s)) else { continue };
            if let Some(origin) = origin_ws.get(&id)
                && !matches_project(origin)
            {
                continue;
            }
            if let Some((updated, title)) = antigravity_brain_info(root, &id) {
                let entry = by_id.entry(id).or_insert_with(|| (updated, title.clone()));
                if updated > entry.0 {
                    entry.0 = updated;
                }
                if entry.1.is_empty() {
                    entry.1 = title;
                }
            }
        }
    }

    let mut out: Vec<Session> = by_id
        .into_iter()
        .filter(|(_, (_, title))| !title.is_empty())
        .map(|(id, (updated, title))| Session { id, title, updated, branch: None })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.updated));
    out.truncate(limit);
    // Named as Antigravity CLI names them, once it has.
    for s in &mut out {
        if let Some(t) = antigravity_title(root, &s.id) {
            s.title = one_line(&t);
        }
    }
    out
}

/// Resolves the most recent conversation belonging strictly to `project` (used when syncing a
/// manual `-c` / `--continue` launch in a terminal pane).
pub fn latest_for_workspace(agent: AgentKind, project: &Path, roots: &Roots) -> Option<Session> {
    if agent == AgentKind::Antigravity {
        let mut sessions = antigravity(project, &roots.antigravity, 20);
        if let Some(last_path) = antigravity_last_conversations(&roots.antigravity)
            && let Ok(raw) = fs::read_to_string(&last_path)
            && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
        {
            let project_canon = fs::canonicalize(project).ok();
            for (ws_raw, val) in map {
                let ws = decode_workspace_uri(&ws_raw);
                if same_folder_canon(&ws, project, project_canon.as_deref())
                    && let Some(id) = text(&val).filter(|s| valid_session_id(s))
                    && let Some(pos) = sessions.iter().position(|s| s.id == id)
                {
                    return Some(sessions.swap_remove(pos));
                }
            }
        }
        return sessions.into_iter().next();
    }
    list(agent, project, roots, 1).into_iter().next()
}

// ----- A run's conversation, by its prompt -----------------------------------------------------

/// The start of a prompt, to tell conversations apart by (spaces and case aside).
fn prompt_key(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().take(48).collect()
}

/// The conversation the agent began with `prompt` in `project` between `since` and `until`: the
/// one begun first. For a run that kept no conversation id (Antigravity CLI tells none; runs
/// before TernaryCode 0.3.36 kept none): each conversation's own start is read, its first
/// prompt and when it was written.
pub fn begun_with(agent: AgentKind, project: &Path, roots: &Roots, prompt: &str, since: SystemTime, until: Option<SystemTime>) -> Option<String> {
    let want = prompt_key(prompt);
    if want.is_empty() {
        return None;
    }
    let (lo, hi) = (unix_secs(since), until.map_or(i64::MAX, unix_secs));
    let mut best: Option<(i64, String)> = None;
    let mut consider = |at: Option<i64>, first: Option<String>, id: String| {
        if let (Some(at), Some(first)) = (at, first)
            && at >= lo
            && at <= hi
            && prompt_key(&first) == want
            && valid_session_id(&id)
            && best.as_ref().is_none_or(|(t, _)| at < *t)
        {
            best = Some((at, id));
        }
    };
    let written_since = |p: &Path| modified(p) >= since;
    match agent {
        AgentKind::Claude => {
            let mut dirs = vec![roots.claude.join("projects").join(claude_dir_name(project))];
            if let Ok(real) = fs::canonicalize(project) {
                let dir = roots.claude.join("projects").join(claude_dir_name(&strip_verbatim(&real)));
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
            for path in dirs.iter().filter_map(|d| fs::read_dir(d).ok()).flat_map(|r| r.flatten()).map(|e| e.path()) {
                if path.extension().is_none_or(|x| x != "jsonl") || !written_since(&path) {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                let (head, _) = edges(&path, 64 * 1024, 0);
                let first = head.iter().filter(|l| l.contains("\"type\":\"user\"")).find_map(|l| {
                    let v: Value = serde_json::from_str(l).ok()?;
                    if v["isMeta"].as_bool() == Some(true) || v["isSidechain"].as_bool() == Some(true) {
                        return None;
                    }
                    let t = content_text(&v["message"]["content"]).filter(|s| typed_prompt(s))?;
                    Some((v["timestamp"].as_str().and_then(parse_iso_unix), t))
                });
                if let Some((at, t)) = first {
                    consider(at, Some(t), id);
                }
            }
        }
        AgentKind::Codex => {
            let project_canon = fs::canonicalize(project).ok();
            let mut looked = 0;
            'days: for year in names_desc(&roots.codex.join("sessions")) {
                for month in names_desc(&year) {
                    for day in names_desc(&month) {
                        for path in names_desc(&day) {
                            looked += 1;
                            if looked > 600 {
                                break 'days;
                            }
                            if path.extension().is_none_or(|x| x != "jsonl") || !written_since(&path) {
                                continue;
                            }
                            let Ok(f) = File::open(&path) else { continue };
                            let mut lines = BufReader::new(f).lines().map_while(Result::ok);
                            let Some(meta) = lines.next().and_then(|l| serde_json::from_str::<Value>(&l).ok()) else { continue };
                            let payload = &meta["payload"];
                            let Some(cwd) = text(&payload["cwd"]) else { continue };
                            if !same_folder_canon(Path::new(&cwd), project, project_canon.as_deref()) {
                                continue;
                            }
                            let Some(id) = text(&payload["id"]).or_else(|| text(&payload["session_id"])) else { continue };
                            let at = payload["timestamp"].as_str().or(meta["timestamp"].as_str()).and_then(parse_iso_unix);
                            let first = lines.take(600).find_map(|l| codex_prompt_line(&l));
                            consider(at, first, id);
                        }
                    }
                }
            }
        }
        AgentKind::Antigravity => {
            for brain in antigravity_dirs(&roots.antigravity, "brain") {
                for dir in fs::read_dir(&brain).into_iter().flatten().flatten() {
                    let log = antigravity_log(&dir.path());
                    if !log.is_file() || !written_since(&log) {
                        continue;
                    }
                    let Some(id) = dir.file_name().to_str().map(str::to_string) else { continue };
                    if let Some((at, t)) = antigravity_first_request(&log) {
                        consider(at, Some(t), id);
                    }
                }
            }
        }
        _ => {}
    }
    best.map(|(_, id)| id)
}

/// `name` under Antigravity CLI's folder, or under the home or `.gemini` folder given instead.
fn antigravity_dirs(base: &Path, name: &str) -> [PathBuf; 3] {
    [base.join(name), base.join("antigravity-cli").join(name), base.join(".gemini").join("antigravity-cli").join(name)]
}

/// Antigravity CLI's own log of a conversation (`brain/<id>`).
fn antigravity_log(conversation: &Path) -> PathBuf {
    conversation.join(".system_generated").join("logs").join("transcript.jsonl")
}

/// The request a conversation's log begins with (its first step), and when it was made.
fn antigravity_first_request(log: &Path) -> Option<(Option<i64>, String)> {
    let (head, _) = edges(log, 32 * 1024, 0);
    head.iter().find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        if v["type"] != "USER_INPUT" {
            return None;
        }
        let content = v["content"].as_str()?;
        let request = content
            .split_once("<USER_REQUEST>")
            .and_then(|(_, r)| r.split_once("</USER_REQUEST>"))
            .map_or(content, |(r, _)| r)
            .trim()
            .to_string();
        Some((v["created_at"].as_str().and_then(parse_iso_unix), request))
    })
}

/// The title Antigravity CLI gave conversation `id` (`annotations/<id>.pbtxt`: `title:"…"`, a
/// text-format protobuf string).
fn antigravity_title(base: &Path, id: &str) -> Option<String> {
    let file = format!("{id}.pbtxt");
    let text = antigravity_dirs(base, "annotations").iter().find_map(|d| fs::read(d.join(&file)).ok())?;
    let at = text.windows(7).position(|w| w == b"title:\"")? + 7;
    let mut out = Vec::new();
    let mut bytes = text[at..].iter().copied();
    while let Some(b) = bytes.next() {
        match b {
            b'"' => return String::from_utf8(out).ok().filter(|s| !s.trim().is_empty()),
            b'\\' => match bytes.next()? {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                d @ b'0'..=b'7' => {
                    // `\ooo`: one byte (a UTF-8 character is written as several).
                    let mut v = u32::from(d - b'0');
                    let mut more = bytes.clone();
                    for _ in 0..2 {
                        match more.next() {
                            Some(d @ b'0'..=b'7') => {
                                v = v * 8 + u32::from(d - b'0');
                                bytes.next();
                            }
                            _ => break,
                        }
                    }
                    out.push(u8::try_from(v).ok()?);
                }
                b'x' => {
                    let hex = |b: u8| char::from(b).to_digit(16);
                    let hi = hex(bytes.next()?)?;
                    let mut more = bytes.clone();
                    let v = match more.next().and_then(hex) {
                        Some(lo) => {
                            bytes.next();
                            hi * 16 + lo
                        }
                        None => hi,
                    };
                    out.push(u8::try_from(v).ok()?);
                }
                other => out.push(other),
            },
            b'\n' => return None,
            _ => out.push(b),
        }
    }
    None
}

/// The name the agent itself gives conversation `id` (what its own list of conversations to
/// resume shows): for Claude Code its `/rename` title or the one it made, for Codex its thread
/// name, for Antigravity CLI its title; else the conversation's first prompt. `None` while its
/// files don't tell (not written yet). `cwd`: where it runs (Claude Code keeps it under that
/// folder's name).
pub fn title(agent: AgentKind, cwd: &Path, roots: &Roots, id: &str) -> Option<String> {
    if !valid_session_id(id) {
        return None;
    }
    let title = match agent {
        AgentKind::Devin => list(agent, cwd, roots, 100).into_iter().find(|s| s.id == id).map(|s| s.title),
        AgentKind::Claude => {
            let path = crate::transcript::find(agent, roots, cwd, id)?;
            claude_session(&path, SystemTime::UNIX_EPOCH).map(|s| s.title)
        }
        AgentKind::Codex => {
            let named = File::open(roots.codex.join("session_index.jsonl")).ok().and_then(|f| {
                // The last entry for an id wins (a rename).
                BufReader::new(f)
                    .lines()
                    .map_while(Result::ok)
                    .filter(|l| l.contains(id))
                    .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
                    .filter(|v| v["id"].as_str() == Some(id))
                    .filter_map(|v| text(&v["thread_name"]))
                    .last()
            });
            named.or_else(|| {
                let path = crate::transcript::find(agent, roots, cwd, id)?;
                let f = File::open(path).ok()?;
                BufReader::new(f).lines().map_while(Result::ok).take(600).find_map(|l| codex_prompt_line(&l))
            })
        }
        AgentKind::Gemini => {
            let dir = gemini_dir(cwd, &roots.gemini)?;
            names_desc(&dir.join("chats"))
                .into_iter()
                .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
                .find_map(|path| {
                    let (head, _) = edges(&path, 256 * 1024, 0);
                    let meta: Value = serde_json::from_str(head.first()?).ok()?;
                    if text(&meta["sessionId"]).as_deref() != Some(id) {
                        return None;
                    }
                    head.iter().skip(1).find_map(|l| {
                        if !l.contains("\"type\":\"user\"") {
                            return None;
                        }
                        let v: Value = serde_json::from_str(l).ok()?;
                        content_text(&v["content"]).filter(|s| typed_prompt(s) && !s.trim_start().starts_with('?'))
                    })
                })
        }
        AgentKind::Antigravity => antigravity_title(&roots.antigravity, id)
            .or_else(|| {
                antigravity_dirs(&roots.antigravity, "brain")
                    .iter()
                    .map(|b| antigravity_log(&b.join(id)))
                    .find(|l| l.is_file())
                    .and_then(|l| antigravity_first_request(&l))
                    .map(|(_, t)| t)
                    .filter(|t| typed_prompt(t))
            })
            .or_else(|| antigravity_history_prompt(&roots.antigravity, id)),
        _ => None,
    }?;
    Some(one_line(&title)).filter(|t| !t.is_empty())
}

/// Token consumption summed from real agent session logs under a profile's config folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenUsage {
    /// Non-cached input tokens (fresh input + cache creation; excludes cache hits).
    pub input: u64,
    pub output: u64,
    /// Prompt-cache read tokens tracked separately so repeated tool-turn cache hits don't inflate
    /// active token totals by 50-100x.
    pub cache_read: u64,
}

impl TokenUsage {
    /// Non-cached input + output tokens.
    pub fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }

    pub fn add_assign(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
    }
}

/// Real usage & provider quota telemetry for one rolling window (e.g. 5-hour or 7-day weekly).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowQuota {
    /// Percentage of the window quota already USED (`0.0..=100.0`) when reported directly by the
    /// provider CLI (e.g. Codex `rate_limits.primary` / `secondary`).
    pub used_percent: Option<f32>,
    /// Window length in minutes (`300` = 5 hours, `10080` = 7 days / weekly, `43200` = 30 days).
    pub window_minutes: Option<u32>,
    /// Unix epoch seconds when this quota window resets (server-reported or rolling oldest + span).
    pub resets_at_unix: Option<i64>,
    /// Real input/output tokens counted inside this window from local session logs.
    pub tokens: TokenUsage,
    /// Number of assistant turns / sessions counted inside this window.
    pub turns: u32,
}

/// One quota window bucket reported natively by `agy usage --json` (e.g. `gemini-5h`, `gemini-weekly`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct QuotaBucket {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `"5h"`, `"weekly"`, or provider-defined window slug.
    pub window: String,
    /// Remaining quota fraction (`0.0..=1.0`, e.g. `0.72` = 72% remaining).
    pub remaining_fraction: f32,
    /// Unix epoch seconds when this bucket refreshes (`None` when untouched / epoch `1970-01-01`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_unix: Option<i64>,
}

/// One model-family quota group reported natively by `agy usage --json` (e.g. `Gemini Models`,
/// `Claude and GPT models`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct QuotaGroup {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub buckets: Vec<QuotaBucket>,
}

/// Complete live server-quota snapshot returned by `agy usage --json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgyQuotaSnapshot {
    pub description: Option<String>,
    pub groups: Vec<QuotaGroup>,
    pub fetched_at_unix: i64,
}

/// Multi-window usage, provider rate-limit telemetry, and local auth status for one account profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileUsageReport {
    /// 5-hour rolling window (e.g. ChatGPT Plus / Codex primary window, Claude 5h rolling window,
    /// Antigravity `agy usage` 5h bucket).
    pub window_5h: WindowQuota,
    /// Weekly (7-day) rolling window (or 30-day window on plans that report a monthly window).
    pub window_weekly: WindowQuota,
    /// Last 24-hour token totals (for aggregate telemetry).
    pub recent_24h: TokenUsage,
    /// Plan tier when reported by the provider (e.g. `"plus"`, `"pro"`, `"team"`, `"free"`).
    pub plan_type: Option<String>,
    /// Signed-in account email when reported locally by the provider (e.g. Claude `oauthAccount`,
    /// Antigravity `applyAuthResult`).
    pub account_email: Option<String>,
    /// Whether local auth credentials exist in this profile's config folder (`None` if indeterminate).
    pub signed_in: Option<bool>,
    /// Unix epoch seconds when a cached server-side quota snapshot (e.g. Claude
    /// `cachedUsageUtilization.fetchedAtMs` or `agy usage --json`) was last fetched from the provider.
    pub quota_fetched_at_unix: Option<i64>,
    /// Per-model-family quota groups when exposed natively by the provider CLI (`agy usage --json`).
    pub quota_groups: Vec<QuotaGroup>,
}

/// Bounded in-memory per-file cache for parsed JSONL usage logs, keyed by path and validated by
/// `(len, mtime_ns)`. Updates overwrite the same path in place (no stale key accumulation) and
/// hits return an `Arc` without deep-cloning under the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime_ns: i128,
}

#[derive(Clone, Debug)]
struct CachedCodexFile {
    min_cut: i64,
    turns: Vec<(i64, TokenUsage)>,
    best_rl: Option<(i64, bool, Value)>,
}

#[derive(Clone, Debug)]
struct CachedClaudeFile {
    min_cut: i64,
    by_id: Vec<(String, TokenUsage, i64)>,
    anons: Vec<(TokenUsage, i64)>,
}

#[derive(Clone, Debug)]
struct CachedAgyFile {
    min_cut: i64,
    events: Vec<(i64, bool, TokenUsage)>,
}

#[derive(Default)]
struct UsageParseCache {
    claude: HashMap<PathBuf, (FileStamp, Arc<CachedClaudeFile>)>,
    codex: HashMap<PathBuf, (FileStamp, Arc<CachedCodexFile>)>,
    agy: HashMap<PathBuf, (FileStamp, Arc<CachedAgyFile>)>,
}

fn usage_cache() -> &'static Mutex<UsageParseCache> {
    static CACHE: OnceLock<Mutex<UsageParseCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(UsageParseCache::default()))
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i128);
    Some(FileStamp {
        len: meta.len(),
        mtime_ns,
    })
}

fn parse_claude_usage_file(path: &Path, fallback_ts: i64, min_cut_unix: i64) -> Arc<CachedClaudeFile> {
    let stamp = file_stamp(path);
    if let Some(st) = stamp
        && let Ok(guard) = usage_cache().lock()
        && let Some((cached_st, hit)) = guard.claude.get(path)
        && *cached_st == st
        && hit.min_cut <= min_cut_unix
    {
        return hit.clone();
    }
    let mut by_id: HashMap<String, (TokenUsage, i64)> = HashMap::new();
    let mut anons: Vec<(TokenUsage, i64)> = Vec::new();
    let imported = imported_ranges(path);
    for (offset, line) in recent_jsonl_lines(path, 8 * 1024 * 1024, 64 * 1024 * 1024, min_cut_unix, |l| l.contains("\"usage\"")) {
        if imported.iter().any(|r| r.contains(&offset)) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if !v["type"].as_str().is_none_or(|t| t == "assistant") {
            continue;
        }
        let msg = &v["message"];
        let u = if msg["usage"].is_object() { &msg["usage"] } else { &v["usage"] };
        if !u.is_object() {
            continue;
        }
        let ts = v["timestamp"].as_str().and_then(parse_iso_unix).unwrap_or(fallback_ts);
        let entry = TokenUsage {
            input: u["input_tokens"]
                .as_u64()
                .unwrap_or(0)
                .saturating_add(u["cache_creation_input_tokens"].as_u64().unwrap_or(0)),
            output: u["output_tokens"].as_u64().unwrap_or(0),
            cache_read: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
        };
        if let Some(id) = msg["id"].as_str() {
            let slot = by_id.entry(id.to_string()).or_insert((TokenUsage::default(), ts));
            slot.0.input = slot.0.input.max(entry.input);
            slot.0.output = slot.0.output.max(entry.output);
            slot.0.cache_read = slot.0.cache_read.max(entry.cache_read);
            slot.1 = slot.1.max(ts);
        } else {
            anons.push((entry, ts));
        }
    }
    let parsed = Arc::new(CachedClaudeFile {
        min_cut: min_cut_unix,
        by_id: by_id.into_iter().map(|(k, (u, ts))| (k, u, ts)).collect(),
        anons,
    });
    if let Some(st) = stamp
        && let Ok(mut guard) = usage_cache().lock()
    {
        if guard.claude.len() >= 512 && !guard.claude.contains_key(path) {
            guard.claude.clear();
        }
        guard.claude.insert(path.to_path_buf(), (st, parsed.clone()));
    }
    parsed
}

fn parse_codex_usage_file(path: &Path, fallback_ts: i64, min_cut_unix: i64) -> Arc<CachedCodexFile> {
    let stamp = file_stamp(path);
    if let Some(st) = stamp
        && let Ok(guard) = usage_cache().lock()
        && let Some((cached_st, hit)) = guard.codex.get(path)
        && *cached_st == st
        && hit.min_cut <= min_cut_unix
    {
        return hit.clone();
    }
    let lines = recent_jsonl_lines(path, 32 * 1024 * 1024, 64 * 1024 * 1024, min_cut_unix, |l| {
        l.contains("token_usage") || l.contains("rate_limits")
    });
    let mut prev_total: Option<(u64, u64, u64)> = None;
    let mut turns: Vec<(i64, TokenUsage)> = Vec::new();
    let mut best_rl: Option<(i64, bool, Value)> = None;
    let imported = imported_ranges(path);
    for (offset, line) in &lines {
        // Keep cumulative counts as a baseline, but never charge the receiving account
        // for earlier turns or use the previous account's quota/plan.
        let local = !imported.iter().any(|r| r.contains(offset));
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let payload = &v["payload"];
        let ev_ts = v["timestamp"].as_str().and_then(parse_iso_unix).unwrap_or(fallback_ts);
        if local && payload["rate_limits"].is_object() {
            let rl = &payload["rate_limits"];
            let is_primary_id = rl["limit_id"].as_str().is_none_or(|id| id == "codex");
            let has_window = rl["primary"].is_object() || rl["secondary"].is_object();
            if has_window {
                let replace = match &best_rl {
                    None => true,
                    Some((best_ts, best_prim, _)) => {
                        ev_ts > *best_ts + 5
                            || (ev_ts >= *best_ts - 5 && is_primary_id && !*best_prim)
                            || (ev_ts >= *best_ts && is_primary_id == *best_prim)
                    }
                };
                if replace {
                    best_rl = Some((ev_ts, is_primary_id, rl.clone()));
                }
            }
        }
        let info = &payload["info"];
        if !info.is_object() {
            continue;
        }
        let tu = &info["total_token_usage"];
        let lu = &info["last_token_usage"];
        let cur_total = tu.is_object().then(|| {
            let raw_in = tu["input_tokens"].as_u64().unwrap_or(0);
            let cached = tu["cached_input_tokens"].as_u64().unwrap_or(0);
            let out = tu["output_tokens"].as_u64().unwrap_or(0);
            (raw_in, out, cached)
        });
        if let (Some(prev), Some(cur)) = (prev_total, cur_total)
            && prev.0 == cur.0
            && prev.1 == cur.1
        {
            continue;
        }
        let delta = if lu.is_object() {
            let raw_in = lu["input_tokens"].as_u64().unwrap_or(0);
            let cached = lu["cached_input_tokens"].as_u64().unwrap_or(0);
            let out = lu["output_tokens"].as_u64().unwrap_or(0);
            TokenUsage {
                input: raw_in.saturating_sub(cached),
                output: out,
                cache_read: cached,
            }
        } else if let Some((raw_in, out, cached)) = cur_total {
            let (pi, po, pc) = prev_total.unwrap_or((0, 0, 0));
            let di = raw_in.saturating_sub(pi);
            let dc = cached.saturating_sub(pc);
            let do_ = out.saturating_sub(po);
            TokenUsage {
                input: di.saturating_sub(dc),
                output: do_,
                cache_read: dc,
            }
        } else {
            continue;
        };
        if let Some(cur) = cur_total {
            prev_total = Some(cur);
        }
        if local && (delta.total() > 0 || delta.cache_read > 0) {
            turns.push((ev_ts, delta));
        }
    }
    let parsed = Arc::new(CachedCodexFile {
        min_cut: min_cut_unix,
        turns,
        best_rl,
    });
    if let Some(st) = stamp
        && let Ok(mut guard) = usage_cache().lock()
    {
        if guard.codex.len() >= 512 && !guard.codex.contains_key(path) {
            guard.codex.clear();
        }
        guard.codex.insert(path.to_path_buf(), (st, parsed.clone()));
    }
    parsed
}

fn parse_agy_usage_file(path: &Path, fallback_ts: i64, cut_7d: i64) -> Arc<CachedAgyFile> {
    let stamp = file_stamp(path);
    if let Some(st) = stamp
        && let Ok(guard) = usage_cache().lock()
        && let Some((cached_st, hit)) = guard.agy.get(path)
        && *cached_st == st
        && hit.min_cut <= cut_7d
    {
        return hit.clone();
    }
    let lines = recent_jsonl_lines(path, 8 * 1024 * 1024, 64 * 1024 * 1024, cut_7d, |l| {
        l.contains("\"input_tokens\"") || l.contains("\"output_tokens\"") || l.contains("\"USER_INPUT\"")
    });
    let mut events = Vec::new();
    for (_, line) in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let ts = v["created_at"]
            .as_str()
            .or_else(|| v["timestamp"].as_str())
            .and_then(parse_iso_unix)
            .unwrap_or(fallback_ts);
        if v["type"].as_str() == Some("USER_INPUT") {
            events.push((ts, true, TokenUsage::default()));
            continue;
        }
        let inp = v["input_tokens"].as_u64().unwrap_or(0);
        let out = v["output_tokens"].as_u64().unwrap_or(0);
        let cr = v["cache_read_tokens"].as_u64().unwrap_or(0);
        if inp == 0 && out == 0 && cr == 0 {
            continue;
        }
        events.push((ts, false, TokenUsage { input: inp, output: out, cache_read: cr }));
    }
    let parsed = Arc::new(CachedAgyFile { min_cut: cut_7d, events });
    if let Some(st) = stamp
        && let Ok(mut guard) = usage_cache().lock()
    {
        if guard.agy.len() >= 512 && !guard.agy.contains_key(path) {
            guard.agy.clear();
        }
        guard.agy.insert(path.to_path_buf(), (st, parsed.clone()));
    }
    parsed
}

// A resumed transcript is append-only. Record just the ranges copied from elsewhere,
// not the transcript itself, so A -> B -> A still counts A's original turns once.
fn imported_ranges(path: &Path) -> Vec<std::ops::Range<u64>> {
    let Ok(bytes) = fs::read(path.with_extension("tc-imports")) else { return Vec::new() };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn record_import(tmp: &Path, dst: &Path) -> std::io::Result<bool> {
    let len = fs::metadata(tmp)?.len();
    let mut start = 0;
    let mut ranges = Vec::new();
    if dst.is_file() {
        let mut old = BufReader::new(File::open(dst)?);
        let mut new = File::open(tmp)?;
        let mut buf = [0; 8192];
        let mut other = [0; 8192];
        loop {
            let n = old.read(&mut buf)?;
            if n == 0 {
                break;
            }
            new.read_exact(&mut other[..n])?;
            if buf[..n] != other[..n] {
                // Independent edits on both accounts: refuse to overwrite
                // either conversation or charge its previous turns to the other account.
                return Err(std::io::Error::other("Session histories have diverged"));
            }
            start += n as u64;
        }
        if start == len {
            return Ok(false);
        }
        ranges = imported_ranges(dst);
    }
    ranges.push(start..len);
    tc_core::persist::save_json(&dst.with_extension("tc-imports"), &ranges)?;
    Ok(true)
}

/// Replace a transcript only if the source extends it. Never unlink a working destination
/// when an atomic replacement fails (for example, an open file on Windows).
fn copy_if_newer(src: &Path, dst: &Path) -> bool {
    let Some(dir) = dst.parent() else { return false };
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    // Keep the temporary name short even for deep Windows profile paths.
    let tmp = dir.join(format!(".tc-copy-{}-{seq}.tmp", std::process::id()));
    let copy = fs::copy(src, &tmp).and_then(|_| record_import(&tmp, dst));
    if !matches!(copy, Ok(true)) {
        let _ = fs::remove_file(&tmp);
        return copy.is_ok();
    }
    if fs::rename(&tmp, dst).is_ok() {
        true
    } else {
        let mut ranges = imported_ranges(dst);
        if ranges.pop().is_some() {
            let _ = tc_core::persist::save_json(&dst.with_extension("tc-imports"), &ranges);
        }
        let _ = fs::remove_file(&tmp);
        false
    }
}

fn codex_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    names_desc(&root.join("sessions")).into_iter()
        .flat_map(|year| names_desc(&year))
        .flat_map(|month| names_desc(&month))
        .flat_map(|day| names_desc(&day))
        .filter(|file| file.extension().is_some_and(|ext| ext == "jsonl"))
}

fn codex_metadata(file: &Path) -> Option<Value> {
    let mut line = String::new();
    BufReader::new(File::open(file).ok()?).take(4 << 20).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

fn codex_id(meta: &Value) -> Option<&str> {
    let p = &meta["payload"];
    p["id"].as_str().or_else(|| p["session_id"].as_str()).filter(|id| valid_session_id(id))
}

/// Resolve a missing hook ID from the exact Codex terminal, including when
/// several tabs share an account and project. Reject foreign or ambiguous files.
#[cfg(target_os = "macos")]
pub fn live_codex_session(pid: i32, root: &Path, project: &Path) -> Option<String> {
    let sessions = fs::canonicalize(root.join("sessions")).ok()?;
    let mut id = None;
    for path in crate::proc::open_rollouts(pid)? {
        if !path.starts_with(&sessions) { continue; }
        let meta = codex_metadata(&path)?;
        let payload = &meta["payload"];
        if payload["source"] != "cli" || !same_folder(Path::new(payload["cwd"].as_str()?), project) {
            continue;
        }
        let current = codex_id(&meta)?;
        if id.as_deref().is_some_and(|old| old != current) { return None; }
        id = Some(current.to_owned());
    }
    id
}

/// Only a provider-confirmed interrupted turn can justify submitting a
/// continuation. A full account by itself says nothing about this task.
pub fn codex_interrupted_at(root: &Path, id: &str) -> Option<i64> {
    if !valid_session_id(id) { return None; }
    let path = codex_rollout(root, id)?;
    let end = path.metadata().ok()?.len().checked_sub(1)?;
    if imported_ranges(&path).iter().any(|r| r.contains(&end)) { return None; }
    let (_, tail) = edges(&path, 0, 64 * 1024);
    let last = serde_json::from_str::<Value>(tail.last()?).ok()?;
    let p = &last["payload"];
    if last["type"] != "event_msg" || p["type"] != "task_complete" { return None; }
    let error = &p["error"];
    if error["codex_error_info"] != "usage_limit_exceeded"
        && !error["message"].as_str().is_some_and(|s| s.split('.').next() == Some(crate::protocol::CODEX_WORKSPACE_CREDITS))
    {
        return None;
    }
    parse_iso_unix(last["timestamp"].as_str()?)
}

/// The CLI may not have sent a hook yet. Only recover an unambiguous interactive
/// conversation created in this directory during this launch, never "resume --last".
pub fn unique_codex_session(root: &Path, project: &Path, since: SystemTime) -> Option<String> {
    let canonical = fs::canonicalize(project).ok();
    let mut found = None;
    for file in codex_files(root).take(2000).filter(|p| modified(p) >= since) {
        let Some(meta) = codex_metadata(&file) else { continue };
        let payload = &meta["payload"];
        if !(payload["source"].is_null() || payload["source"] == "cli")
            || !payload["cwd"].as_str().is_some_and(|cwd| same_folder_canon(Path::new(cwd), project, canonical.as_deref()))
            || payload["timestamp"].as_str().or_else(|| meta["timestamp"].as_str())
                .and_then(parse_iso_unix).is_none_or(|ts| ts < unix_secs(since) || ts > unix_secs(SystemTime::now()) + 1)
        { continue; }
        let id = codex_id(&meta)?;
        if found.as_deref().is_some_and(|other| other != id) { return None; }
        found = Some(id.to_owned());
    }
    found
}

fn codex_rollout(root: &Path, id: &str) -> Option<PathBuf> {
    // The standard name includes the ID. A long-running session can be older than
    // hundreds of other threads. Verify the header even for a matching filename.
    let suffix = format!("-{id}.jsonl");
    let mut other = Vec::new();
    let matches = |p: &Path| codex_metadata(p).is_some_and(|m| codex_id(&m) == Some(id));
    for file in codex_files(root) {
        if file.file_name().and_then(|s| s.to_str()).is_some_and(|name| name.ends_with(&suffix)) {
            if matches(&file) { return Some(file); }
        } else if other.len() < 2000 {
            other.push(file);
        }
    }
    // Older clients can use arbitrary filenames. Match the history picker's depth.
    other.into_iter().find(|file| matches(file))
}

/// The index is an append-only list of titles. Never replace another account's
/// index, existing local name, SQLite database, configuration or credentials.
fn import_codex_title(from: &Path, to: &Path, id: &str) -> std::io::Result<()> {
    use std::io::Write;
    let lookup = |root: &Path| -> std::io::Result<Option<Value>> {
        let file = File::open(root.join("session_index.jsonl"))?;
        let mut last = None;
        for line in BufReader::new(file).lines() {
            let line = line?;
            if !line.contains(id) { continue; }
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && v["id"].as_str() == Some(id) && text(&v["thread_name"]).is_some()
            {
                last = Some(v);
            }
        }
        Ok(last)
    };
    let Some(v) = lookup(from)? else { return Ok(()) };
    match lookup(to) {
        Ok(None) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Ok(()),
    }
    let mut row = serde_json::json!({"id":id, "thread_name":v["thread_name"]});
    if let Some(ts) = v["updated_at"].as_str() { row["updated_at"] = ts.into(); }
    let index = to.join("session_index.jsonl");
    let mut f = fs::OpenOptions::new().create(true).read(true).append(true).open(index)?;
    let mut bytes = Vec::new();
    if f.metadata()?.len() > 0 {
        f.seek(SeekFrom::End(-1))?;
        let mut end = [0];
        f.read_exact(&mut end)?;
        if end[0] != b'\n' { bytes.push(b'\n'); }
    }
    serde_json::to_writer(&mut bytes, &row)?;
    bytes.push(b'\n');
    f.write_all(&bytes)
}

/// Re-check the selected project at dispatch, even if the cached list is stale.
pub fn copy_codex_project_session(project: &Path, from: &Path, to: &Path, id: &str) -> bool {
    valid_session_id(id) && transfer_codex(from, to, id, Some(project))
}

fn transfer_codex(from: &Path, to: &Path, id: &str, project: Option<&Path>) -> bool {
    let Some(src) = codex_rollout(from, id) else { return false };
    if let Some(project) = project && !codex_metadata(&src).is_some_and(|m| {
        m["payload"]["cwd"].as_str().is_some_and(|cwd| same_folder(Path::new(cwd), project))
    }) { return false; }
    if same_folder(from, to) { return true; }
    let Ok(rel) = src.strip_prefix(from) else { return false };
    let dst = to.join(rel);
    if !copy_if_newer(&src, &dst) { return false; }
    // An unnamed session or locked index can still resume by ID.
    let _ = import_codex_title(from, to, id);
    true
}

/// Copies a session file between two isolated profile roots of the same provider (e.g. `claude1`
/// -> `claude2`) so `--resume <id>` preserves full conversation history on failover. Returns
/// whether the target now has the up-to-date session file.
pub fn copy_session_between_roots(agent: AgentKind, project: &Path, from_root: &Path, to_root: &Path, id: &str) -> bool {
    if !valid_session_id(id) {
        return false;
    }
    let same_root = same_folder(from_root, to_root);
    match agent {
        AgentKind::Claude => {
            let slug = claude_dir_name(project);
            let mut candidates = vec![from_root.join("projects").join(&slug).join(format!("{id}.jsonl"))];
            if let Ok(real) = fs::canonicalize(project) {
                let real = strip_verbatim(&real);
                let p = from_root.join("projects").join(claude_dir_name(&real)).join(format!("{id}.jsonl"));
                if !candidates.contains(&p) {
                    candidates.push(p);
                }
            }
            let Some(src) = candidates.into_iter().find(|p| p.is_file()) else {
                return false;
            };
            if same_root {
                return true;
            }
            let rel_dir = src.parent().and_then(|d| d.file_name()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&slug));
            let dst = to_root.join("projects").join(rel_dir).join(format!("{id}.jsonl"));
            copy_if_newer(&src, &dst)
        }
        AgentKind::Codex => transfer_codex(from_root, to_root, id, None),
        AgentKind::Gemini => {
            let Some(src_dir) = gemini_dir(project, from_root) else { return false };
            let src = names_desc(&src_dir.join("chats")).into_iter().find(|p| {
                if p.extension().is_none_or(|x| x != "jsonl") {
                    return false;
                }
                let (head, _) = edges(p, 8 * 1024, 0);
                head.first()
                    .and_then(|l| serde_json::from_str::<Value>(l).ok())
                    .and_then(|v| text(&v["sessionId"]))
                    .as_deref()
                    == Some(id)
            });
            let Some(src) = src else { return false };
            if same_root {
                return true;
            }
            let dst_base = if to_root.file_name().is_some_and(|n| n == ".gemini")
                || to_root.join("tmp").is_dir()
                || to_root.join("projects.json").is_file()
            {
                to_root.to_path_buf()
            } else {
                to_root.join(".gemini")
            };
            let proj_key = src_dir.file_name().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(claude_dir_name(project)));
            let dst_proj = dst_base.join("tmp").join(proj_key);
            let _ = fs::create_dir_all(&dst_proj);
            let _ = fs::write(dst_proj.join(".project_root"), project.to_string_lossy().as_bytes());
            let Some(fname) = src.file_name() else { return false };
            copy_if_newer(&src, &dst_proj.join("chats").join(fname))
        }
        AgentKind::Antigravity | AgentKind::Devin => same_root,
        _ => false,
    }
}

fn unix_secs(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Parses an ISO-8601 / RFC3339 timestamp (`YYYY-MM-DDTHH:MM:SS(.fff)(Z|+HH:MM|-HH:MM)`) into Unix
/// epoch seconds without external crate dependencies.
fn parse_iso_unix(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let hh: i64 = s.get(11..13)?.parse().ok()?;
    let mm: i64 = s.get(14..16)?.parse().ok()?;
    let ss: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0..=60).contains(&ss) {
        return None;
    }
    // Howard Hinnant's civil-from-days inverse: days since 1970-01-01.
    let y_adj = y - i64::from(m <= 2);
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut secs = days * 86_400 + hh * 3_600 + mm * 60 + ss;
    let rest = &s[19..];
    let tz = rest.find(['Z', 'z', '+', '-']).map(|i| &rest[i..]).unwrap_or("");
    if tz.starts_with('+') || tz.starts_with('-') {
        let sign = if tz.starts_with('+') { 1 } else { -1 };
        let parsed_tz = if tz.len() >= 6 && tz.as_bytes()[3] == b':' {
            tz.get(1..3).and_then(|x| x.parse::<i64>().ok()).zip(tz.get(4..6).and_then(|x| x.parse::<i64>().ok()))
        } else if tz.len() >= 5 && tz.as_bytes()[1..5].iter().all(u8::is_ascii_digit) {
            tz.get(1..3).and_then(|x| x.parse::<i64>().ok()).zip(tz.get(3..5).and_then(|x| x.parse::<i64>().ok()))
        } else {
            None
        };
        if let Some((th, tm)) = parsed_tz {
            if !(0..=23).contains(&th) || !(0..=59).contains(&tm) {
                return None;
            }
            secs -= sign * (th * 3_600 + tm * 60);
        }
    }
    Some(secs)
}

fn non_empty_file(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 2)
}

fn claude_json_paths(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.join(".claude.json")];
    if root.file_name().is_some_and(|n| n == ".claude")
        && let Some(parent) = root.parent()
    {
        out.push(parent.join(".claude.json"));
    }
    out
}

fn json_has_non_empty_cred(p: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(p) else { return false };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return false };
    let Some(obj) = v.as_object() else { return false };
    obj.values().any(|val| match val {
        Value::String(s) => !s.trim().is_empty(),
        Value::Object(m) => m.values().any(|inner| inner.as_str().is_some_and(|s| !s.trim().is_empty())),
        _ => false,
    })
}

/// Checks whether real OAuth / API credentials exist for `agent` under `root` (avoiding false
/// positives from empty config files, `daemon-auth-status.json`, or post-logout `stats-cache.json`).
pub fn is_signed_in(agent: AgentKind, root: &Path) -> Option<bool> {
    match agent {
        AgentKind::Claude => {
            if json_has_non_empty_cred(&root.join(".credentials.json"))
                || json_has_non_empty_cred(&root.join("credentials.json"))
            {
                return Some(true);
            }
            for p in claude_json_paths(root) {
                let Ok(raw) = fs::read_to_string(&p) else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
                let oa = &v["oauthAccount"];
                if oa.is_object()
                    && (oa["accountUuid"].as_str().is_some_and(|s| !s.trim().is_empty())
                        || oa["emailAddress"].as_str().is_some_and(|s| !s.trim().is_empty())
                        || oa["organizationUuid"].as_str().is_some_and(|s| !s.trim().is_empty()))
                {
                    return Some(true);
                }
            }
            Some(false)
        }
        AgentKind::Codex => {
            let auth_path = root.join("auth.json");
            if let Ok(raw) = fs::read_to_string(&auth_path)
                && let Ok(v) = serde_json::from_str::<Value>(&raw)
            {
                let has_key = v["OPENAI_API_KEY"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || v["access_token"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || v["refresh_token"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || v["tokens"]["access_token"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || v["tokens"]["refresh_token"].as_str().is_some_and(|s| !s.trim().is_empty())
                    || v["tokens"]["id_token"].as_str().is_some_and(|s| !s.trim().is_empty());
                return Some(has_key);
            }
            // If `config.toml` explicitly stores credentials in the OS keyring, `auth.json` won't exist.
            if let Ok(cfg) = fs::read_to_string(root.join("config.toml"))
                && cfg.lines().any(|l| {
                    let t = l.trim();
                    t.starts_with("cli_auth_credentials_store") && t.contains("\"keyring\"")
                })
            {
                return None;
            }
            Some(false)
        }
        AgentKind::Gemini => {
            let state_root = gemini_state_root(root);
            Some(
                non_empty_file(&state_root.join("oauth_creds.json"))
                    || non_empty_file(&state_root.join("gemini-credentials.json"))
                    || non_empty_file(&state_root.join("google_accounts.json")),
            )
        }
        AgentKind::Antigravity => {
            if antigravity_auth_email(root).is_some() {
                return Some(true);
            }
            if let Ok(raw) = fs::read_to_string(root.join("cache/onboarding.json"))
                && let Ok(v) = serde_json::from_str::<Value>(&raw)
                && v["onboardingComplete"].as_bool() == Some(true)
            {
                return Some(true);
            }
            Some(
                non_empty_file(&root.join("settings.json"))
                    || non_empty_file(&root.join("history.jsonl"))
                    || antigravity_history(root).is_some(),
            )
        }
        _ => None,
    }
}

/// Reads the most recent signed-in Google email from Antigravity CLI's newest local log
/// (`cli.log` or `log/cli-*.log`, sorted newest mtime first so switching Google accounts
/// in a newer session is detected immediately even if an older `cli.log` still exists).
pub fn antigravity_auth_email(root: &Path) -> Option<String> {
    antigravity_auth_email_since(root, None)
}

/// Reads the most recent Antigravity `applyAuthResult: email=...` from CLI logs, optionally
/// filtering strictly to log files modified at or after `min_mtime` (preventing pre-switch logs
/// from overwriting a newly switched account's email).
fn created(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.created()).ok()
}

/// Scans Antigravity CLI/ACP logs newer than `min_mtime` for the most recent
/// `applyAuthResult: email=...` entry, skipping long-lived `acp-server-*` logs
/// created before `min_mtime` so pre-switch sessions do not bleed old emails.
pub fn antigravity_auth_email_since(root: &Path, min_mtime: Option<SystemTime>) -> Option<String> {
    let mut logs: Vec<(u8, SystemTime, PathBuf)> = Vec::new();
    let root_log = root.join("cli.log");
    if root_log.is_file() {
        let m = modified(&root_log);
        if min_mtime.is_none_or(|min| m >= min) {
            logs.push((1, m, root_log));
        }
    }
    let log_dir = root.join("log");
    if let Ok(entries) = fs::read_dir(&log_dir) {
        for p in entries.flatten().map(|e| e.path()) {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_per_run = name.starts_with("cli-") || name.starts_with("acp-login-");
            let is_acp_server = name.starts_with("acp-server-");
            if !(is_per_run || is_acp_server) || !name.ends_with(".log") {
                continue;
            }
            if is_acp_server
                && let Some(min) = min_mtime
                && let Some(c) = created(&p)
                && c < min
            {
                continue;
            }
            let m = modified(&p);
            if min_mtime.is_none_or(|min| m >= min) {
                let tier = if is_per_run { 0 } else { 2 };
                logs.push((tier, m, p));
            }
        }
    }
    logs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    for (_, _, path) in logs.into_iter().take(32) {
        let (head, tail) = edges(&path, 64 * 1024, 64 * 1024);
        for line in tail.iter().rev().chain(head.iter().rev()) {
            if let Some(pos) = line.find("applyAuthResult: email=") {
                let rest = &line[pos + "applyAuthResult: email=".len()..];
                let email = rest.split([',', ' ', '\t', '\r', '\n']).next().unwrap_or("").trim();
                if email.contains('@') && email.len() <= 120 {
                    return Some(email.to_string());
                }
            }
        }
    }
    None
}

/// Applies one Codex `rate_limits` window (`primary` or `secondary`). Returns an expired reset
/// timestamp (if the window already rolled past `resets_at`) so local token counting excludes
/// pre-reset turns.
fn apply_codex_window(
    report: &mut ProfileUsageReport,
    obj: &Value,
    now_unix: i64,
    is_primary: bool,
) -> (Option<i64>, Option<i64>) {
    if !obj.is_object() {
        return (None, None);
    }
    let mut used = obj["used_percent"].as_f64().map(|v| (v as f32).clamp(0.0, 100.0));
    let mins = obj["window_minutes"].as_u64().and_then(|v| u32::try_from(v).ok());
    let resets = obj["resets_at"].as_i64();
    if used.is_none() && resets.is_none() {
        return (None, None);
    }
    let mut expired_reset = None;
    // A reset invalidates the observation. Only the provider can report a real 0%.
    if let Some(r) = resets
        && r <= now_unix
    {
        used = None;
        expired_reset = Some(r);
    }
    let is_short = match mins {
        Some(m) => m <= 720,
        None => is_primary,
    };
    let target = if is_short {
        &mut report.window_5h
    } else {
        &mut report.window_weekly
    };
    if target.used_percent.is_none() {
        target.used_percent = used;
    }
    if target.window_minutes.is_none() {
        target.window_minutes = mins;
    }
    if target.resets_at_unix.is_none() {
        target.resets_at_unix = resets;
    }
    if is_short { (expired_reset, None) } else { (None, expired_reset) }
}

/// Decodes a JWT payload segment (URL-safe base64 without padding) into JSON claims.
fn decode_jwt_payload_json(jwt: &str) -> Option<Value> {
    let payload_b64 = jwt.split('.').nth(1)?;
    let mut out = Vec::with_capacity(payload_b64.len() * 3 / 4 + 3);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in payload_b64.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    serde_json::from_slice(&out).ok()
}

/// Reads the signed-in email and optional fallback plan tier (`free`, `plus`, `pro`, `team`, ...)
/// from Codex's local `auth.json` (`tokens.id_token` JWT claims). Never exposes any secret token.
fn codex_auth_identity(root: &Path) -> (Option<String>, Option<String>) {
    let Ok(raw) = fs::read_to_string(root.join("auth.json")) else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return (None, None);
    };
    let id_token = v["tokens"]["id_token"]
        .as_str()
        .or_else(|| v["id_token"].as_str());
    let Some(claims) = id_token.and_then(decode_jwt_payload_json) else {
        return (None, None);
    };
    let email = claims["email"]
        .as_str()
        .map(str::trim)
        .filter(|s| s.contains('@') && s.len() <= 160)
        .map(str::to_string);
    let plan = claims["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 32)
        .map(str::to_string);
    (email, plan)
}

/// Applies Claude Code's server-reported `cachedUsageUtilization` & `oauthAccount` plan tier
/// from `<CLAUDE_CONFIG_DIR>/.claude.json` (or `~/.claude.json` for default `~/.claude`).
/// Returns `(win_5h_start_unix, win_weekly_start_unix)` aligned to Anthropic's real billing windows.
fn read_claude_account_state(root: &Path, now_unix: i64, report: &mut ProfileUsageReport) -> (Option<i64>, Option<i64>) {
    let Some(raw) = claude_json_paths(root).into_iter().find_map(|p| fs::read_to_string(&p).ok()) else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return (None, None);
    };

    // Real subscription tier badge (`Ultra`, `Max`, `Pro`, `Team`, `Free`, ...).
    let oa = &v["oauthAccount"];
    let oa_uuid = oa["accountUuid"].as_str().map(str::trim).filter(|s| !s.is_empty());
    if oa.is_object() {
        if let Some(email) = oa["emailAddress"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            report.account_email = Some(email.to_string());
        }
        if let Some(plan) = oa["planDisplayName"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            report.plan_type = Some(plan.to_string());
        } else if let Some(tier) = oa["organizationRateLimitTier"]
            .as_str()
            .or_else(|| oa["userRateLimitTier"].as_str())
        {
            let lower = tier.to_ascii_lowercase();
            let label = if lower.contains("max_20x") {
                Some("Max 20x")
            } else if lower.contains("max_5x") {
                Some("Max 5x")
            } else if lower.contains("max") {
                Some("Max")
            } else if lower.contains("ultra") {
                Some("Ultra")
            } else if lower.contains("pro") {
                Some("Pro")
            } else if lower.contains("team") {
                Some("Team")
            } else {
                None
            };
            if let Some(l) = label {
                report.plan_type = Some(l.to_string());
            }
        }
    }

    let cached_root = &v["cachedUsageUtilization"];
    let cached_uuid = cached_root["accountUuid"].as_str().map(str::trim).filter(|s| !s.is_empty());
    if let (Some(a), Some(b)) = (oa_uuid, cached_uuid)
        && a != b
    {
        // Cached utilization belongs to a different account after switching login in this folder.
        return (None, None);
    }
    let util = &cached_root["utilization"];
    if !util.is_object() {
        return (None, None);
    }
    if let Some(ms) = cached_root["fetchedAtMs"].as_i64().filter(|&m| m > 0) {
        report.quota_fetched_at_unix = Some(ms / 1000);
    }

    let parse_slot = |obj: &Value, default_mins: u32| -> (Option<f32>, Option<i64>, Option<i64>) {
        if !obj.is_object() {
            return (None, None, None);
        }
        let mut pct = obj["utilization"]
            .as_f64()
            .or_else(|| obj["percent"].as_f64())
            .map(|x| (x as f32).clamp(0.0, 100.0));
        let mut resets = obj["resets_at"].as_str().and_then(parse_iso_unix);
        let span_secs = i64::from(default_mins) * 60;
        let window_start = match resets {
            Some(r) if r <= now_unix => {
                // Cached utilization belongs to a window that already reset: exclude pre-reset tokens.
                pct = None;
                resets = None;
                Some(r.max(now_unix - span_secs))
            }
            Some(r) => Some(r - span_secs),
            None => None,
        };
        (pct, resets, window_start)
    };

    let (mut p5, mut r5, mut s5) = parse_slot(&util["five_hour"], 300);
    let (mut p7, mut r7, mut s7) = parse_slot(&util["seven_day"], 10_080);

    // Fallback to `limits[]` array (`kind: "session"` / `"weekly_all"`) if top-level keys are absent.
    if let Some(limits) = util["limits"].as_array() {
        for item in limits {
            match item["kind"].as_str() {
                Some("session") if p5.is_none() && r5.is_none() => {
                    let (p, r, s) = parse_slot(item, 300);
                    p5 = p;
                    r5 = r;
                    s5 = s;
                }
                Some("weekly_all") if p7.is_none() && r7.is_none() => {
                    let (p, r, s) = parse_slot(item, 10_080);
                    p7 = p;
                    r7 = r;
                    s7 = s;
                }
                _ => {}
            }
        }
    }
    if r7.is_some()
        && let Some(ws) = util["seven_day_breakdown"]["window_started_at"].as_str().and_then(parse_iso_unix)
        && ws <= now_unix
        && now_unix - ws <= 7 * 86_400 + 86_400
    {
        s7 = Some(ws);
    }

    if p5.is_some() || r5.is_some() {
        report.window_5h.used_percent = p5;
        report.window_5h.window_minutes = Some(300);
        report.window_5h.resets_at_unix = r5;
    }
    if p7.is_some() || r7.is_some() {
        report.window_weekly.used_percent = p7;
        report.window_weekly.window_minutes = Some(10_080);
        report.window_weekly.resets_at_unix = r7;
    }

    (s5, s7)
}

/// Reads recent lines matching `needle` from a JSONL file: full stream up to `max_full`, else
/// reverse 256 KB chunks from EOF (up to `max_scan` bytes) stopping once line timestamps drop
/// below `min_cut_unix - 3600`, returned in chronological order.
fn recent_jsonl_lines(path: &Path, max_full: u64, max_scan: u64, min_cut_unix: i64, match_line: fn(&str) -> bool) -> Vec<(u64, String)> {
    let Ok(meta) = fs::metadata(path) else { return Vec::new() };
    let len = meta.len();
    let Ok(mut f) = File::open(path) else { return Vec::new() };
    if len <= max_full {
        let mut lines = Vec::new();
        let mut reader = BufReader::new(f);
        let mut raw = Vec::new();
        let mut offset = 0;
        while reader.read_until(b'\n', &mut raw).unwrap_or(0) > 0 {
            let s = String::from_utf8_lossy(&raw);
            if match_line(&s) {
                lines.push((offset, s.trim_end_matches(['\r', '\n']).to_string()));
            }
            offset += raw.len() as u64;
            raw.clear();
        }
        return lines;
    }
    const CHUNK: u64 = 256 * 1024;
    const MAX_CARRY_LINE: usize = 4 * 1024 * 1024;
    let floor = len.saturating_sub(max_scan);
    let mut pos = len;
    let mut carry = Vec::<u8>::new();
    let mut skip_oversized = false;
    let mut rev_lines = Vec::new();
    let stop_before = min_cut_unix.saturating_sub(3_600);
    while pos > floor {
        let start = pos.saturating_sub(CHUNK).max(floor);
        let to_read = (pos - start) as usize;
        if f.seek(SeekFrom::Start(start)).is_err() {
            break;
        }
        let mut chunk = vec![0u8; to_read];
        if f.read_exact(&mut chunk).is_err() {
            break;
        }
        pos = start;
        if skip_oversized {
            if let Some(nl) = chunk.iter().rposition(|&b| b == b'\n') {
                chunk.truncate(nl);
                skip_oversized = false;
            } else {
                continue;
            }
        }
        if !carry.is_empty() {
            chunk.extend_from_slice(&carry);
            carry.clear();
        }
        let mut end = chunk.len();
        let first_nl = chunk.iter().position(|&b| b == b'\n');
        let slice_start = if pos > 0 {
            match first_nl {
                Some(nl) => {
                    if nl <= MAX_CARRY_LINE {
                        carry.extend_from_slice(&chunk[..nl]);
                    } else {
                        skip_oversized = true;
                    }
                    nl + 1
                }
                None => {
                    if chunk.len() <= MAX_CARRY_LINE {
                        carry = chunk;
                    } else {
                        skip_oversized = true;
                    }
                    continue;
                }
            }
        } else {
            0
        };
        let mut chunk_oldest_ts: Option<i64> = None;
        while end > slice_start {
            let line_start = chunk[slice_start..end]
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|i| slice_start + i + 1)
                .unwrap_or(slice_start);
            let slice = &chunk[line_start..end];
            if !slice.is_empty()
                && let Ok(s) = std::str::from_utf8(slice)
            {
                let trimmed = s.trim_end_matches(['\r', '\n']);
                if let Some(ts_str) = top_level_json_str(trimmed, "timestamp")
                    .or_else(|| top_level_json_str(trimmed, "created_at"))
                    && let Some(ts) = parse_iso_unix(ts_str)
                {
                    chunk_oldest_ts = Some(chunk_oldest_ts.map_or(ts, |o| o.min(ts)));
                }
                if match_line(trimmed) {
                    rev_lines.push((start + line_start as u64, trimmed.to_string()));
                }
            }
            if line_start == slice_start {
                break;
            }
            end = line_start - 1;
        }
        if chunk_oldest_ts.is_some_and(|ts| ts < stop_before) {
            break;
        }
    }
    if pos == 0 && !carry.is_empty() && let Ok(s) = std::str::from_utf8(&carry) {
        let trimmed = s.trim_end_matches(['\r', '\n']);
        if match_line(trimmed) {
            rev_lines.push((0, trimmed.to_string()));
        }
    }
    rev_lines.reverse();
    rev_lines
}

/// Extracts an unescaped top-level JSON string field (e.g. `"timestamp"`) without allocating or
/// matching keys embedded inside nested objects or string payloads.
fn top_level_json_str<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let b = line.as_bytes();
    let key_b = key.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'"' => {
                let start = i + 1;
                i = start;
                let mut escaped = false;
                while i < b.len() {
                    if b[i] == b'\\' {
                        escaped = true;
                        i += 2;
                        continue;
                    }
                    if b[i] == b'"' {
                        break;
                    }
                    i += 1;
                }
                if i >= b.len() {
                    return None;
                }
                let end = i;
                i += 1;
                if depth == 1 && !escaped && &b[start..end] == key_b {
                    let mut j = i;
                    while j < b.len() && b[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b':' {
                        j += 1;
                        while j < b.len() && b[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < b.len() && b[j] == b'"' {
                            let v_start = j + 1;
                            let mut v_end = v_start;
                            while v_end < b.len() {
                                if b[v_end] == b'\\' {
                                    return None;
                                }
                                if b[v_end] == b'"' {
                                    return line.get(v_start..v_end);
                                }
                                v_end += 1;
                            }
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Scans real multi-window usage (5-hour rolling, 24-hour, and 7-day weekly / 30-day),
/// provider-reported server quotas (Claude `cachedUsageUtilization` & Codex `rate_limits`),
/// and local sign-in status under `root` for `agent`.
pub fn profile_usage(agent: AgentKind, root: &Path) -> ProfileUsageReport {
    const WIN_5H: i64 = 5 * 3_600;
    const WIN_24H: i64 = 24 * 3_600;
    const WIN_7D: i64 = 7 * 86_400;
    const WIN_30D: i64 = 30 * 86_400;

    let now_unix = unix_secs(SystemTime::now());
    let cut_24h = now_unix - WIN_24H;
    let cutoff_7d_st = SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(WIN_7D as u64))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let cutoff_30d_st = SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(WIN_30D as u64))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let mut report = ProfileUsageReport::default();

    match agent {
        AgentKind::Claude => {
            report.window_5h.window_minutes = Some(300);
            report.window_weekly.window_minutes = Some(10_080);
            report.signed_in = is_signed_in(AgentKind::Claude, root);

            // Read Anthropic's real server-reported utilization %, exact reset timestamps, and plan tier.
            let (srv_5h_start, srv_7d_start) = read_claude_account_state(root, now_unix, &mut report);
            let cut_5h = srv_5h_start.unwrap_or(now_unix - WIN_5H);
            let cut_7d = srv_7d_start.unwrap_or(now_unix - WIN_7D);
            let min_cut_unix = cut_7d.min(cut_24h).min(cut_5h);
            let min_cut_st = if min_cut_unix > 0 {
                SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(min_cut_unix as u64)
            } else {
                cutoff_7d_st
            };

            // Collect both session `.jsonl` files AND `<session>/subagents/*.jsonl` logs.
            let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
            for proj_dir in fs::read_dir(root.join("projects")).ok().into_iter().flatten().flatten() {
                for entry in fs::read_dir(proj_dir.path()).ok().into_iter().flatten().flatten() {
                    let p = entry.path();
                    if p.extension().is_some_and(|x| x == "jsonl") {
                        let m = modified(&p);
                        if m >= min_cut_st {
                            files.push((m, p));
                        }
                    } else if p.is_dir() {
                        let sub = p.join("subagents");
                        if sub.is_dir() {
                            for sf in fs::read_dir(&sub).ok().into_iter().flatten().flatten() {
                                let sp = sf.path();
                                if sp.extension().is_some_and(|x| x == "jsonl") {
                                    let m = modified(&sp);
                                    if m >= min_cut_st {
                                        files.push((m, sp));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            files.sort_by_key(|f| std::cmp::Reverse(f.0));

            // Share message.id deduplication across parent + subagent logs so overlapping IDs
            // are never double-counted (backed by per-file mtime cache for fast incremental scans).
            let mut by_id: HashMap<String, (TokenUsage, i64)> = HashMap::new();
            let mut anons: Vec<(TokenUsage, i64)> = Vec::new();
            for (mtime, path) in files.into_iter().take(128) {
                let fallback_ts = unix_secs(mtime);
                let parsed = parse_claude_usage_file(&path, fallback_ts, min_cut_unix);
                for (id, entry, ts) in &parsed.by_id {
                    let slot = by_id.entry(id.clone()).or_insert((TokenUsage::default(), *ts));
                    slot.0.input = slot.0.input.max(entry.input);
                    slot.0.output = slot.0.output.max(entry.output);
                    slot.0.cache_read = slot.0.cache_read.max(entry.cache_read);
                    slot.1 = slot.1.max(*ts);
                }
                anons.extend(parsed.anons.iter().copied());
            }
            for (u, ts) in by_id.into_values().chain(anons) {
                if ts >= cut_7d {
                    report.window_weekly.tokens.add_assign(u);
                    report.window_weekly.turns = report.window_weekly.turns.saturating_add(1);
                }
                if ts >= cut_24h {
                    report.recent_24h.add_assign(u);
                }
                if ts >= cut_5h {
                    report.window_5h.tokens.add_assign(u);
                    report.window_5h.turns = report.window_5h.turns.saturating_add(1);
                }
            }
        }
        AgentKind::Codex => {
            report.signed_in = is_signed_in(AgentKind::Codex, root);
            let (codex_email, codex_jwt_plan) = codex_auth_identity(root);
            if let Some(email) = codex_email {
                report.account_email = Some(email);
            }
            if report.plan_type.is_none()
                && let Some(plan) = codex_jwt_plan
            {
                report.plan_type = Some(plan);
            }
            let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
            let mut scanned = 0usize;
            'days: for year in names_desc(&root.join("sessions")) {
                for month in names_desc(&year) {
                    for day in names_desc(&month) {
                        for file in names_desc(&day) {
                            if file.extension().is_none_or(|x| x != "jsonl") {
                                continue;
                            }
                            scanned += 1;
                            if scanned > 400 {
                                break 'days;
                            }
                            let m = modified(&file);
                            if m < cutoff_30d_st {
                                continue;
                            }
                            files.push((m, file));
                        }
                    }
                }
            }
            files.sort_by_key(|f| std::cmp::Reverse(f.0));

            type CodexRateLimits = (Option<String>, WindowQuota, WindowQuota, Option<i64>, Option<i64>);
            let mut best_rl: Option<(i64, bool, CodexRateLimits)> = None;
            // Per-turn token deltas with exact turn timestamps (avoids double-counting resumed
            // rollouts and misattributing multi-day totals to the 5h window).
            let mut turn_tokens: Vec<(i64, TokenUsage)> = Vec::new();
            let min_codex_cut = now_unix - WIN_30D;

            for (mtime, path) in files.into_iter().take(64) {
                let fallback_ts = unix_secs(mtime);
                let parsed = parse_codex_usage_file(&path, fallback_ts, min_codex_cut);
                if let Some((ev_ts, is_primary_id, rl)) = &parsed.best_rl {
                    let (ev_ts, is_primary_id) = (*ev_ts, *is_primary_id);
                    let pt = rl["plan_type"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
                    let mut tmp = ProfileUsageReport::default();
                    let (e5a, ela) = apply_codex_window(&mut tmp, &rl["primary"], now_unix, true);
                    let (e5b, elb) = apply_codex_window(&mut tmp, &rl["secondary"], now_unix, false);
                    if tmp.window_5h.used_percent.is_some()
                        || tmp.window_weekly.used_percent.is_some()
                        || tmp.window_5h.resets_at_unix.is_some()
                        || tmp.window_weekly.resets_at_unix.is_some()
                    {
                        let replace = match &best_rl {
                            None => true,
                            Some((best_ts, best_prim, _)) => {
                                ev_ts > *best_ts + 5
                                    || (ev_ts >= *best_ts - 5 && is_primary_id && !*best_prim)
                                    || (ev_ts >= *best_ts && is_primary_id == *best_prim)
                            }
                        };
                        if replace {
                            best_rl = Some((
                                ev_ts,
                                is_primary_id,
                                (pt, tmp.window_5h, tmp.window_weekly, e5a.or(e5b), ela.or(elb)),
                            ));
                        }
                    }
                }
                turn_tokens.extend(parsed.turns.iter().copied());
            }

            let mut server_5h = WindowQuota::default();
            let mut server_weekly = WindowQuota::default();
            let mut expired_5h_reset: Option<i64> = None;
            let mut expired_long_reset: Option<i64> = None;
            if let Some((ts, _, (pt, w5, wl, e5, el))) = best_rl {
                report.quota_fetched_at_unix = Some(ts);
                if let Some(p) = pt {
                    report.plan_type = Some(p);
                }
                server_5h = w5;
                server_weekly = wl;
                expired_5h_reset = e5;
                expired_long_reset = el;
            }

            // Apply ONLY the real windows reported by OpenAI / Codex (e.g. Free plan has 30d only,
            // Plus/Pro plans have 5h + Weekly). Never fabricate a fake reset timer.
            let has_srv_5h = server_5h.used_percent.is_some() || server_5h.resets_at_unix.is_some();
            let has_srv_long = server_weekly.used_percent.is_some() || server_weekly.resets_at_unix.is_some();
            if has_srv_5h {
                report.window_5h.used_percent = server_5h.used_percent;
                report.window_5h.window_minutes = server_5h.window_minutes.or(Some(300));
                report.window_5h.resets_at_unix = server_5h.resets_at_unix.filter(|&ts| ts > now_unix);
            } else if !has_srv_long && !turn_tokens.is_empty() {
                report.window_5h.window_minutes = Some(300);
            }
            if has_srv_long {
                report.window_weekly.used_percent = server_weekly.used_percent;
                report.window_weekly.window_minutes = server_weekly.window_minutes.or(Some(10_080));
                report.window_weekly.resets_at_unix = server_weekly.resets_at_unix.filter(|&ts| ts > now_unix);
            } else if !has_srv_5h && !turn_tokens.is_empty() {
                report.window_weekly.window_minutes = Some(10_080);
            }

            let span_5h = i64::from(report.window_5h.window_minutes.unwrap_or(300)) * 60;
            let span_long = i64::from(report.window_weekly.window_minutes.unwrap_or(10_080)) * 60;
            let cut_5h = report
                .window_5h
                .resets_at_unix
                .map(|r| r - span_5h)
                .or_else(|| expired_5h_reset.map(|r| r.max(now_unix - span_5h)))
                .unwrap_or(now_unix - span_5h);
            let cut_long = report
                .window_weekly
                .resets_at_unix
                .map(|r| r - span_long)
                .or_else(|| expired_long_reset.map(|r| r.max(now_unix - span_long)))
                .unwrap_or(now_unix - span_long);

            let count_5h = report.window_5h.window_minutes.is_some();
            for (ts, u) in turn_tokens {
                if ts >= cut_long {
                    report.window_weekly.tokens.add_assign(u);
                    report.window_weekly.turns = report.window_weekly.turns.saturating_add(1);
                }
                if ts >= cut_24h {
                    report.recent_24h.add_assign(u);
                }
                if count_5h && ts >= cut_5h {
                    report.window_5h.tokens.add_assign(u);
                    report.window_5h.turns = report.window_5h.turns.saturating_add(1);
                }
            }
        }
        AgentKind::Gemini => {
            let cut_5h = now_unix - WIN_5H;
            let cut_7d = now_unix - WIN_7D;
            let state_root = gemini_state_root(root);
            let has_auth = non_empty_file(&state_root.join("oauth_creds.json"))
                || non_empty_file(&state_root.join("gemini-credentials.json"))
                || non_empty_file(&state_root.join("google_accounts.json"));
            report.signed_in = Some(has_auth);

            let mut files: Vec<(SystemTime, PathBuf)> = fs::read_dir(state_root.join("tmp"))
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|d| fs::read_dir(d.path().join("chats")).ok())
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
                .filter_map(|p| {
                    let m = modified(&p);
                    (m >= cutoff_7d_st).then_some((m, p))
                })
                .collect();
            files.sort_by_key(|f| std::cmp::Reverse(f.0));

            let mut oldest_5h: Option<i64> = None;
            let mut oldest_7d: Option<i64> = None;
            for (mtime, path) in files.into_iter().take(48) {
                let fallback_ts = unix_secs(mtime);
                let (head, tail) = edges(&path, 64 * 1024, 128 * 1024);
                for line in head.iter().chain(tail.iter()) {
                    if !line.contains("\"tokens\"") && !line.contains("\"usageMetadata\"") {
                        continue;
                    }
                    let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                    let t = if v["tokens"].is_object() { &v["tokens"] } else { &v["usageMetadata"] };
                    if t.is_object() {
                        let ts = v["timestamp"].as_str().and_then(parse_iso_unix).unwrap_or(fallback_ts);
                        let u = TokenUsage {
                            input: t["input"].as_u64().or_else(|| t["promptTokenCount"].as_u64()).unwrap_or(0),
                            output: t["output"].as_u64().or_else(|| t["candidatesTokenCount"].as_u64()).unwrap_or(0),
                            cache_read: 0,
                        };
                        if ts >= cut_7d {
                            report.window_weekly.tokens.add_assign(u);
                            report.window_weekly.turns = report.window_weekly.turns.saturating_add(1);
                            oldest_7d = Some(oldest_7d.map_or(ts, |o| o.min(ts)));
                        }
                        if ts >= cut_24h {
                            report.recent_24h.add_assign(u);
                        }
                        if ts >= cut_5h {
                            report.window_5h.tokens.add_assign(u);
                            report.window_5h.turns = report.window_5h.turns.saturating_add(1);
                            oldest_5h = Some(oldest_5h.map_or(ts, |o| o.min(ts)));
                        }
                    }
                }
            }
            if let Some(o) = oldest_5h {
                report.window_5h.resets_at_unix = Some(o + WIN_5H);
            }
            if let Some(o) = oldest_7d {
                report.window_weekly.resets_at_unix = Some(o + WIN_7D);
            }
        }
        AgentKind::Antigravity => {
            let cut_5h = now_unix - WIN_5H;
            let cut_7d = now_unix - WIN_7D;
            report.signed_in = is_signed_in(AgentKind::Antigravity, root);
            report.account_email = antigravity_auth_email(root);

            // Real per-turn token usage written by Antigravity CLI into each conversation's
            // `brain/<id>/.system_generated/logs/transcript.jsonl`.
            let mut transcripts: Vec<(SystemTime, PathBuf)> = Vec::new();
            for entry in fs::read_dir(root.join("brain")).ok().into_iter().flatten().flatten() {
                let p = entry.path().join(".system_generated/logs/transcript.jsonl");
                if p.is_file() {
                    let m = modified(&p);
                    if m >= cutoff_7d_st {
                        transcripts.push((m, p));
                    }
                }
            }
            transcripts.sort_by_key(|f| std::cmp::Reverse(f.0));

            let mut saw_user_turns = false;
            let mut planner_turns_5h = 0u32;
            let mut planner_turns_7d = 0u32;
            for (mtime, path) in transcripts.into_iter().take(128) {
                let fallback_ts = unix_secs(mtime);
                let parsed = parse_agy_usage_file(&path, fallback_ts, cut_7d);
                for &(ts, is_user, u) in &parsed.events {
                    if is_user {
                        saw_user_turns = true;
                        if ts >= cut_7d {
                            report.window_weekly.turns = report.window_weekly.turns.saturating_add(1);
                        }
                        if ts >= cut_5h {
                            report.window_5h.turns = report.window_5h.turns.saturating_add(1);
                        }
                        continue;
                    }
                    if ts >= cut_7d {
                        report.window_weekly.tokens.add_assign(u);
                        planner_turns_7d = planner_turns_7d.saturating_add(1);
                    }
                    if ts >= cut_24h {
                        report.recent_24h.add_assign(u);
                    }
                    if ts >= cut_5h {
                        report.window_5h.tokens.add_assign(u);
                        planner_turns_5h = planner_turns_5h.saturating_add(1);
                    }
                }
            }
            if !saw_user_turns {
                report.window_5h.turns = planner_turns_5h;
                report.window_weekly.turns = planner_turns_7d;
            }
            // Fallback to `history.jsonl` turn counts if no transcripts exist yet.
            if report.window_weekly.turns == 0
                && let Some(path) = antigravity_history(root)
            {
                let (head, tail) = edges(&path, 64 * 1024, 512 * 1024);
                for line in head.iter().chain(tail.iter()) {
                    let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                    let ts_raw = v["timestamp"].as_i64().unwrap_or(0);
                    let ts = if ts_raw > 10_000_000_000 { ts_raw / 1000 } else { ts_raw };
                    if ts <= 0 {
                        continue;
                    }
                    if ts >= cut_7d {
                        report.window_weekly.turns = report.window_weekly.turns.saturating_add(1);
                    }
                    if ts >= cut_5h {
                        report.window_5h.turns = report.window_5h.turns.saturating_add(1);
                    }
                }
            }
            if report.window_5h.tokens.total() > 0 || report.window_5h.turns > 0 {
                report.window_5h.window_minutes = Some(300);
            }
            if report.window_weekly.tokens.total() > 0 || report.window_weekly.turns > 0 {
                report.window_weekly.window_minutes = Some(10_080);
            }
            // Google's Antigravity CLI does not expose server-side quota percentages or reset
            // clocks locally, so leave `resets_at_unix = None` rather than inventing an
            // out-of-sync rolling countdown.
        }
        AgentKind::OpenCode => {
            let has_auth = non_empty_file(&root.join("data/opencode/auth.json"))
                || non_empty_file(&root.join("auth.json"));
            report.signed_in = Some(has_auth);
        }
        _ => {}
    }
    report
}

/// Parses the official JSON payload emitted by `agy usage --json`.
pub fn parse_agy_usage_json(raw: &str, now_unix: i64) -> Option<AgyQuotaSnapshot> {
    let trimmed = raw.trim();
    let json_slice = trimmed
        .find('{')
        .map(|i| &trimmed[i..])
        .unwrap_or(trimmed);
    let v: Value = serde_json::from_str(json_slice).ok()?;
    let data = v
        .get("command")
        .and_then(|c| c.get("data"))
        .or_else(|| v.get("data"))
        .unwrap_or(&v);
    let groups_arr = data.get("groups").and_then(Value::as_array)?;
    let description = data
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut groups = Vec::with_capacity(groups_arr.len());
    for g in groups_arr {
        let Some(name) = g.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let g_desc = g
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut buckets = Vec::new();
        if let Some(arr) = g.get("buckets").and_then(Value::as_array) {
            for b in arr {
                let b_id = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let b_name = b
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&b_id)
                    .trim()
                    .to_string();
                let b_desc = b
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let window = b
                    .get("window")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let Some(rem) = b.get("remaining_fraction").and_then(Value::as_f64) else {
                    continue;
                };
                // `agy` returns `1970-01-01T00:00:00Z` (Unix 0) for untouched 100% buckets; filter out!
                let resets_at_unix = b
                    .get("reset_time")
                    .and_then(Value::as_str)
                    .and_then(parse_iso_unix)
                    .filter(|&ts| ts > 86_400);
                buckets.push(QuotaBucket {
                    id: b_id,
                    name: b_name,
                    description: b_desc,
                    window,
                    remaining_fraction: (rem as f32).clamp(0.0, 1.0),
                    resets_at_unix,
                });
            }
        }
        // Keep 5-hour window first, then weekly, for clean scannable reading order.
        buckets.sort_by_key(|b| match b.window.as_str() {
            "5h" => 0u8,
            "weekly" => 1u8,
            _ => 2u8,
        });
        if !buckets.is_empty() {
            groups.push(QuotaGroup {
                name: name.to_string(),
                description: g_desc,
                buckets,
            });
        }
    }

    (!groups.is_empty()).then_some(AgyQuotaSnapshot {
        description,
        groups,
        fetched_at_unix: now_unix,
    })
}

/// Merges a live [`AgyQuotaSnapshot`] from `agy usage --json` into a [`ProfileUsageReport`] so
/// the Sidebar meter, Accounts & Usage popover, and failover engine all reflect real Google server
/// quota percentages and exact reset timestamps.
pub fn apply_agy_quota(report: &mut ProfileUsageReport, snap: &AgyQuotaSnapshot) {
    let ref_now = snap.fetched_at_unix;
    report.quota_groups.clone_from(&snap.groups);
    report.window_5h.used_percent = None;
    report.window_5h.resets_at_unix = None;
    report.window_weekly.used_percent = None;
    report.window_weekly.resets_at_unix = None;
    report.quota_fetched_at_unix = Some(snap.fetched_at_unix);

    // Pick the most-consumed (lowest remaining) active bucket for each window across model groups.
    let mut best_5h: Option<(f32, Option<i64>)> = None;
    let mut best_wk: Option<(f32, Option<i64>)> = None;
    for g in &report.quota_groups {
        for b in &g.buckets {
            if b.resets_at_unix.is_some_and(|ts| ts <= ref_now) {
                continue;
            }
            let used_pct = ((1.0 - b.remaining_fraction) * 100.0).clamp(0.0, 100.0);
            match b.window.as_str() {
                "5h" => {
                    let take = match best_5h {
                        None => true,
                        Some((cur_u, cur_r)) => {
                            used_pct > cur_u || (used_pct == cur_u && cur_r.is_none() && b.resets_at_unix.is_some())
                        }
                    };
                    if take {
                        best_5h = Some((used_pct, b.resets_at_unix));
                    }
                }
                "weekly" => {
                    let take = match best_wk {
                        None => true,
                        Some((cur_u, cur_r)) => {
                            used_pct > cur_u || (used_pct == cur_u && cur_r.is_none() && b.resets_at_unix.is_some())
                        }
                    };
                    if take {
                        best_wk = Some((used_pct, b.resets_at_unix));
                    }
                }
                _ => {}
            }
        }
    }

    if let Some((used, reset)) = best_5h {
        report.window_5h.used_percent = Some(used);
        report.window_5h.window_minutes = Some(300);
        if reset.is_some() {
            report.window_5h.resets_at_unix = reset;
        }
    }
    if let Some((used, reset)) = best_wk {
        report.window_weekly.used_percent = Some(used);
        report.window_weekly.window_minutes = Some(10_080);
        if reset.is_some() {
            report.window_weekly.resets_at_unix = reset;
        }
    }
}

/// Executes `agy usage --json` natively with a strict timeout and parses Google's live quota response.
pub fn fetch_agy_usage_live(
    program: &str,
    env: &[(String, String)],
    unset_env: &[String],
) -> Result<AgyQuotaSnapshot, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let caller_path = env
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| v.as_str());
    let merged_path = agy_augmented_path(caller_path);
    let resolved = resolve_agy_executable(program, &merged_path);

    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Command handles .cmd/.bat quoting, including a spaced path AND spaced arguments.
        let mut c = Command::new(&resolved);
        c.args(["usage", "--json"]);
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut direct = Command::new(&resolved);
        direct.args(["usage", "--json"]);
        direct
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for k in unset_env {
        cmd.env_remove(k);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    if !merged_path.is_empty() {
        cmd.env("PATH", &merged_path);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not run `{program} usage --json`: {e}"))?;

    // Drain stdout & stderr on tiny reader threads so pipe buffers never deadlock.
    let stdout_h = child.stdout.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = s.read_to_string(&mut buf);
            buf
        })
    });
    let stderr_h = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = s.read_to_string(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Timed out fetching Antigravity quota (`agy usage --json`)".into());
                }
                std::thread::sleep(Duration::from_millis(35));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for `{program} usage`: {e}"));
            }
        }
    };

    let stdout = stdout_h.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = stderr_h.and_then(|h| h.join().ok()).unwrap_or_default();
    let now_unix = unix_secs(SystemTime::now());
    if let Some(snap) = parse_agy_usage_json(&stdout, now_unix) {
        return Ok(snap);
    }
    if !status.success() {
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .or_else(|| stdout.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("agy usage returned an error");
        return Err(msg.trim().to_string());
    }
    Err("Antigravity CLI returned unexpected usage format".into())
}

fn agy_augmented_path(caller_path: Option<&str>) -> String {
    use std::ffi::OsStr;
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(raw) = caller_path {
        dirs.extend(std::env::split_paths(OsStr::new(raw)));
    }
    if let Some(proc_path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&proc_path));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|h| !h.as_os_str().is_empty() && h.is_absolute());
    if let Some(home) = &home {
        for rel in [
            ".local/bin",
            ".antigravity/bin",
            ".cargo/bin",
            ".bun/bin",
            ".npm-global/bin",
            "bin",
        ] {
            dirs.push(home.join(rel));
        }
    }
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
    } else {
        for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            dirs.push(PathBuf::from(extra));
        }
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    dirs.retain(|d| {
        if d.as_os_str().is_empty() {
            return false;
        }
        let s = d.to_string_lossy();
        let key = if cfg!(windows) {
            s.trim_end_matches(['\\', '/']).to_ascii_lowercase()
        } else {
            s.trim_end_matches('/').to_string()
        };
        seen.insert(key)
    });
    std::env::join_paths(dirs)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| caller_path.unwrap_or_default().to_string())
}

fn resolve_agy_executable(program: &str, path_env: &str) -> PathBuf {
    let p = Path::new(program);
    if p.is_absolute() || program.contains('/') || program.contains('\\') {
        return p.to_path_buf();
    }
    #[cfg(windows)]
    if let Some(found) = tc_core::agent::windows_agent_path(program, path_env) {
        return found;
    }
    #[cfg(not(windows))]
    for dir in std::env::split_paths(std::ffi::OsStr::new(path_env)) {
        {
            use std::os::unix::fs::PermissionsExt;
            let candidate = dir.join(program);
            if std::fs::metadata(&candidate)
                .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
                .unwrap_or(false)
            {
                return candidate;
            }
        }
    }
    p.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn age(path: &Path, secs: u64) {
        let t = SystemTime::now() - Duration::from_secs(secs);
        File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    #[test]
    fn resume_commands_keep_the_preset_flags() {
        let id = "d30064f0-e749-483a-b48c-6f7ecaa61ffc";
        assert_eq!(resume_command(AgentKind::Claude, "claude --model opus ", id).unwrap(), format!("claude --model opus --resume {id}"));
        assert_eq!(resume_command(AgentKind::Codex, "codex", "01a1"), Some("codex resume 01a1".into()));
        assert_eq!(resume_command(AgentKind::Gemini, "gemini", "f23b"), Some("gemini --resume f23b".into()));
        assert_eq!(resume_command(AgentKind::OpenCode, "opencode", "ses_x"), Some("opencode --session ses_x".into()));
        assert_eq!(resume_command(AgentKind::Custom, "custom-agent", "x"), None);
        assert_eq!(resume_command(AgentKind::Claude, "claude", "x; rm -rf ~"), None);
    }

    #[test]
    fn claude_folder_names() {
        assert_eq!(claude_dir_name(Path::new("/Users/me/Developments/RUST/ternarycode")), "-Users-me-Developments-RUST-ternarycode");
        assert_eq!(claude_dir_name(Path::new("/a/my_app.v2 x")), "-a-my-app-v2-x");
    }

    #[test]
    fn devin_history_is_project_scoped_and_resumes_by_id() {
        let rows = br#"[
            {"id":"d_123","working_directory":"/p","title":"First\nSecond","last_activity_at":123},
            {"id":"other","working_directory":"/p2","title":"Elsewhere","last_activity_at":124},
            {"id":"bad;id","working_directory":"/p","last_activity_at":125}
        ]"#;
        let sessions = parse_devin_sessions(rows, Path::new("/p")).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "First");
        assert_eq!(resume_command(AgentKind::Devin, "devin", &sessions[0].id).as_deref(), Some("devin --resume d_123"));
    }

    #[test]
    fn claude_sessions_newest_first_with_their_titles() {
        let home = tempfile::tempdir().unwrap();
        let project = Path::new("/work/shop");
        let dir = home.path().join(".claude/projects/-work-shop");
        let a = dir.join("11111111-1111-1111-1111-111111111111.jsonl");
        write(
            &a,
            concat!(
                "{\"type\":\"user\",\"isMeta\":true,\"message\":{\"content\":\"<command-name>/init</command-name>\"},\"gitBranch\":\"main\"}\n",
                "{\"type\":\"user\",\"message\":{\"content\":\"fix the   checkout\\nbug\"},\"gitBranch\":\"main\"}\n",
                "{\"type\":\"ai-title\",\"aiTitle\":\"Checkout bug\"}\n",
                "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"more\"}]},\"gitBranch\":\"fix/checkout\"}\n",
            ),
        );
        let b = dir.join("22222222-2222-2222-2222-222222222222.jsonl");
        write(
            &b,
            concat!(
                "{\"type\":\"user\",\"message\":{\"content\":\"add search\"},\"gitBranch\":\"main\"}\n",
                "{\"type\":\"ai-title\",\"aiTitle\":\"Search\"}\n",
                "{\"type\":\"custom-title\",\"customTitle\":\"My search work\"}\n",
            ),
        );
        // No conversation, and not a session file.
        write(&dir.join("33333333-3333-3333-3333-333333333333.jsonl"), "{\"type\":\"mode\",\"mode\":\"normal\"}\n");
        write(&dir.join("notes.jsonl"), "{\"type\":\"user\",\"message\":{\"content\":\"x\"}}\n");
        age(&a, 10);
        age(&b, 100);
        let got = list(AgentKind::Claude, project, &Roots::under(home.path()), 20);
        let short: Vec<(&str, &str, Option<&str>)> = got.iter().map(|s| (&s.id[..8], s.title.as_str(), s.branch.as_deref())).collect();
        assert_eq!(short, [("11111111", "Checkout bug", Some("fix/checkout")), ("22222222", "My search work", Some("main"))]);
        // A session without titles is named by its first prompt.
        let c = dir.join("44444444-4444-4444-4444-444444444444.jsonl");
        write(&c, "{\"type\":\"user\",\"message\":{\"content\":\"rename the   API\"}}\n");
        let got = list(AgentKind::Claude, project, &Roots::under(home.path()), 1);
        assert_eq!((got.len(), got[0].title.as_str()), (1, "rename the API"));
    }

    #[test]
    fn claude_reads_the_end_of_long_sessions() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".claude/projects/-p/55555555-5555-5555-5555-555555555555.jsonl");
        let mut text = String::from("{\"type\":\"user\",\"message\":{\"content\":\"start\"},\"gitBranch\":\"main\"}\n");
        let filler = format!("{{\"type\":\"assistant\",\"x\":\"{}\"}}\n", "y".repeat(1000));
        for _ in 0..2000 {
            text.push_str(&filler);
        }
        text.push_str("{\"type\":\"ai-title\",\"aiTitle\":\"Late title\"}\n");
        write(&path, &text);
        let got = list(AgentKind::Claude, Path::new("/p"), &Roots::under(home.path()), 5);
        assert_eq!(got[0].title, "Late title");
    }

    #[test]
    fn codex_recent_activity_in_an_old_rollout_beats_newer_folders() {
        let home = tempfile::tempdir().unwrap();
        let roots = Roots::under(home.path());
        let records = |id: &str, prompt: &str| {
            [
                serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":"/work/example"}}),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_text","text":"# AGENTS.md instructions for /work/example"}]}}),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_image"},{"type":"input_text","text":prompt}]}}),
            ].map(|v| v.to_string()).join("\n")
        };
        let newer = roots.codex.join("sessions/2026/11/02/rollout-b.jsonl");
        write(&newer, &records("bbb", "other"));
        age(&newer, 120);
        write(&roots.codex.join("sessions/2026/01/01/rollout-a.jsonl"), &records("aaa", "resume here"));
        let rows = list(AgentKind::Codex, Path::new("/work/example"), &roots, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "aaa");
        assert_eq!(rows[0].title, "resume here");
    }

    #[test]
    fn codex_sessions_of_the_project_only() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".codex");
        let meta = |id: &str, cwd: &str| {
            format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{cwd}\",\"git\":{{\"branch\":\"dev\"}}}}}}\n")
        };
        write(&root.join("sessions/2026/11/02/rollout-a.jsonl"), &(meta("aaa", "/work/shop") + "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"add tests\"}}\n"));
        write(&root.join("sessions/2026/11/05/rollout-b.jsonl"), &meta("bbb", "/work/shop"));
        write(&root.join("sessions/2026/11/06/rollout-c.jsonl"), &meta("ccc", "/elsewhere"));
        write(&root.join("sessions/2026/11/06/rollout-child.jsonl"), concat!(
            r#"{"type":"session_meta","payload":{"id":"child","cwd":"/work/shop","source":{"subagent":"review"}}}"#, "\n",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"private task"}}"#, "\n"
        ));
        // The same session in a second file.
        write(&root.join("sessions/2026/11/01/rollout-b2.jsonl"), &meta("bbb", "/work/shop"));
        age(&root.join("sessions/2026/11/01/rollout-b2.jsonl"), 900);
        write(&root.join("session_index.jsonl"), "{\"id\":\"bbb\",\"thread_name\":\"Old name\"}\n{\"id\":\"bbb\",\"thread_name\":\"Deploy\"}\n");
        age(&root.join("sessions/2026/11/02/rollout-a.jsonl"), 500);
        let got = list(AgentKind::Codex, Path::new("/work/shop"), &Roots::under(home.path()), 20);
        let short: Vec<(&str, &str, Option<&str>)> = got.iter().map(|s| (s.id.as_str(), s.title.as_str(), s.branch.as_deref())).collect();
        assert_eq!(short, [("bbb", "Deploy", Some("dev")), ("aaa", "add tests", Some("dev"))]);
    }

    #[test]
    fn gemini_sessions_through_its_project_map() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".gemini");
        write(&root.join("projects.json"), "{\"projects\":{\"/work/shop\":\"shop\"}}");
        write(
            &root.join("tmp/shop/chats/session-2026-05-12T10-55-f23b3f01.jsonl"),
            concat!(
                "{\"sessionId\":\"f23b3f01-abed\",\"kind\":\"main\"}\n",
                "{\"type\":\"user\",\"content\":[{\"text\":\"/init\"}]}\n",
                "{\"type\":\"user\",\"content\":[{\"text\":\"explain the cart\"}]}\n",
            ),
        );
        let got = list(AgentKind::Gemini, Path::new("/work/shop"), &Roots::under(home.path()), 20);
        assert_eq!(got.iter().map(|s| (s.id.as_str(), s.title.as_str())).collect::<Vec<_>>(), [("f23b3f01-abed", "explain the cart")]);
        // Without the map, the folder that names the project.
        fs::remove_file(root.join("projects.json")).unwrap();
        write(&root.join("tmp/shop/.project_root"), "/work/shop");
        assert_eq!(list(AgentKind::Gemini, Path::new("/work/shop"), &Roots::under(home.path()), 20).len(), 1);
        assert!(list(AgentKind::OpenCode, Path::new("/work/shop"), &Roots::under(home.path()), 20).is_empty());
    }

    #[test]
    fn copy_session_between_roots_and_usage() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("claude1");
        let to = dir.path().join("claude2");
        let proj = Path::new("/work/app");
        let sid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let src = from.join("projects/-work-app").join(format!("{sid}.jsonl"));
        write(
            &src,
            concat!(
                "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":1200,\"cache_read_input_tokens\":300,\"output_tokens\":450}}}\n",
                "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":800,\"output_tokens\":250}}}\n",
            ),
        );
        let usage = profile_usage(AgentKind::Claude, &from).recent_24h;
        assert_eq!(usage.input, 2000);
        assert_eq!(usage.cache_read, 300);
        assert_eq!(usage.output, 700);
        assert_eq!(usage.total(), 2700);
        assert!(copy_session_between_roots(AgentKind::Claude, proj, &from, &to, sid));
        let dst = to.join("projects/-work-app").join(format!("{sid}.jsonl"));
        assert!(dst.is_file());
        assert_eq!(profile_usage(AgentKind::Claude, &to).recent_24h.total(), 0);
        // The resumed account only pays for new turns, even after a round trip.
        let newer = concat!(
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":500,\"output_tokens\":10}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":500,\"output_tokens\":120}}}\n",
        );
        let original = fs::read_to_string(&dst).unwrap();
        fs::write(&dst, original + newer).unwrap();
        // Deduplicating by message.id keeps the FINAL/max output tokens (120, not 10!).
        let dedup = profile_usage(AgentKind::Claude, &to).recent_24h;
        assert_eq!((dedup.input, dedup.output), (500, 120));
        age(&src, 60);
        assert!(copy_session_between_roots(AgentKind::Claude, proj, &to, &from, sid));
        assert!(fs::read_to_string(&src).unwrap().contains("\"output_tokens\":120"));
        assert_eq!(profile_usage(AgentKind::Claude, &from).recent_24h.total(), 2700);

        let before = fs::read(&dst).unwrap();
        let fork = fs::read_to_string(&src).unwrap().replace("1200", "1234");
        fs::write(&src, fork).unwrap();
        assert!(!copy_session_between_roots(AgentKind::Claude, proj, &from, &to, sid));
        assert_eq!(fs::read(&dst).unwrap(), before);
        assert_eq!(profile_usage(AgentKind::Claude, &to).recent_24h.total(), 620);

        // Leading dash (CLI flag injection) and path traversal must be rejected.
        assert!(!copy_session_between_roots(AgentKind::Claude, proj, &from, &to, "../evil"));
        assert!(!copy_session_between_roots(AgentKind::Claude, proj, &from, &to, "--model"));
        assert!(resume_command(AgentKind::Claude, "claude", "--dangerously-skip-permissions").is_none());

        // Gemini session copy between isolated profile roots.
        let gfrom = dir.path().join("gemini1");
        let gto = dir.path().join("gemini2");
        write(&gfrom.join(".gemini/projects.json"), "{\"projects\":{\"/work/app\":\"app\"}}");
        write(
            &gfrom.join(".gemini/tmp/app/chats/session-2026-11-23-g123.jsonl"),
            "{\"sessionId\":\"g123-abcd\",\"kind\":\"main\"}\n{\"type\":\"user\",\"content\":[{\"text\":\"hello\"}]}\n",
        );
        assert!(copy_session_between_roots(AgentKind::Gemini, proj, &gfrom, &gto, "g123-abcd"));
        assert!(gto.join(".gemini/tmp/app/chats/session-2026-11-23-g123.jsonl").is_file());
    }

    #[test]
    fn codex_only_continues_the_latest_local_interrupted_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("target");
        let path = source.join("sessions/2026/12/18/rollout-2026-12-18T08-18-18-review.jsonl");
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"review","cwd":tmp.path(),"source":"cli"}});
        let stamp = "2026-12-18T08:19:56Z";
        let failure = serde_json::json!({"type":"event_msg","timestamp":stamp,"payload":{"type":"task_complete",
            "error":{"codex_error_info":"usage_limit_exceeded","message":"You’ve hit your usage limit."}}});
        write(&path, &format!("{meta}\n{failure}\n"));
        assert_eq!(codex_interrupted_at(&source, "review"), parse_iso_unix(stamp));
        assert!(copy_codex_project_session(tmp.path(), &source, &target, "review"));
        assert_eq!(codex_interrupted_at(&target, "review"), None);
        for kind in ["task_started", "task_complete", "turn_aborted"] {
            let newer = serde_json::json!({"type":"event_msg","timestamp":stamp,"payload":{"type":kind}});
            write(&path, &format!("{meta}\n{failure}\n{newer}\n"));
            assert_eq!(codex_interrupted_at(&source, "review"), None);
        }
    }

    #[test]
    fn codex_project_import_keeps_the_selected_title_and_isolates_logins() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("My Project");
        let a = tmp.path().join("Account A");
        let b = tmp.path().join("Account B");
        fs::create_dir(&project).unwrap();
        let path = "sessions/2026/12/16/rollout-2026-12-16T08-02-01-demo.jsonl";
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"demo","cwd":project}});
        write(&a.join(path), &format!("{meta}\n"));
        write(&a.join("auth.json"), "source");
        write(&b.join("auth.json"), "destination");
        write(&a.join("session_index.jsonl"), concat!(
            "{\"id\":\"demo\",\"thread_name\":\"Old\"}\n",
            "{\"id\":\"private\",\"thread_name\":\"Other\"}\n",
            "{\"id\":\"demo\",\"thread_name\":\"Selected\",\"extra\":\"private\"}\n"
        ));
        let index = b.join("session_index.jsonl");
        write(&index, "{\"id\":\"local\",\"thread_name\":\"Existing\"}");
        assert!(!copy_codex_project_session(tmp.path(), &a, &b, "demo"));
        assert!(!b.join(path).exists());
        for _ in 0..2 {
            assert!(copy_codex_project_session(&project, &a, &b, "demo"));
        }
        let names = fs::read_to_string(index).unwrap();
        assert_eq!(names.lines().count(), 2);
        assert!(names.contains("Existing") && !names.contains("private"));
        assert_eq!(codex(&project, &b, 10)[0].title, "Selected");
        assert_eq!(fs::read_to_string(b.join("auth.json")).unwrap(), "destination");
        assert_eq!(fs::read_to_string(a.join("auth.json")).unwrap(), "source");
    }

    #[test]
    fn codex_switch_finds_old_rollouts_and_rejects_unrelated_or_divergent_history() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("a");
        let to = tmp.path().join("b");
        let day = "sessions/2026/01/02";
        let file = Path::new(day).join("rollout-0000-topic.jsonl");
        let header = |id| format!("{}\n", serde_json::json!({"payload":{"id":id}}));
        write(&from.join(&file), &header("topic"));
        for i in 1..=405 {
            write(&from.join(day).join(format!("rollout-{i:04}-other.jsonl")), &header("other"));
        }
        write(&from.join(day).join("rollout-9999-topic.jsonl"), &header("wrong"));
        let transfer = || copy_session_between_roots(AgentKind::Codex, tmp.path(), &from, &to, "topic");
        assert!(transfer());
        assert_eq!(fs::read_to_string(to.join(&file)).unwrap(), header("topic"));
        assert!(!to.join(day).join("rollout-9999-topic.jsonl").exists());
        let conflict = header("topic") + "different turn\n";
        write(&to.join(&file), &conflict);
        assert!(!transfer());
        assert_eq!(fs::read_to_string(to.join(file)).unwrap(), conflict);
    }

    #[test]
    fn codex_recovery_rejects_old_ambiguous_and_child_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let since = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let put = |id: &str, source: Value, timestamp: &str| {
            let meta = serde_json::json!({"payload":{"id":id,"cwd":root,"timestamp":timestamp,"source":source}});
            write(&root.join(format!("sessions/2024/01/02/rollout-{id}.jsonl")), &meta.to_string());
        };
        let recent = "2024-01-02T09:03:01Z";
        put("old", Value::Null, "2020-01-02T09:03:01Z");
        put("child", serde_json::json!({"subagent":"review"}), recent);
        assert!(unique_codex_session(root, root, since).is_none());
        put("one", Value::from("cli"), recent);
        assert_eq!(unique_codex_session(root, root, since).as_deref(), Some("one"));
        put("two", Value::from("cli"), recent);
        assert!(unique_codex_session(root, root, since).is_none());
    }

    #[test]
    fn codex_handoff_keeps_quota_and_cumulative_deltas_local() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let file = "sessions/2026/12/01/rollout-1.jsonl";
        let row = |total, pct, reset| format!("{}\n", serde_json::json!({
            "payload": {"info":{"total_token_usage":{"input_tokens":total}},
                "rate_limits":{"primary":{"used_percent":pct,"window_minutes":300,"resets_at":reset}}}
        }));
        let now = unix_secs(SystemTime::now());
        let prefix = format!("{{\"payload\":{{\"id\":\"worker\"}}}}\n{}", row(500, 81, now + 60));
        write(&a.join(file), &prefix);
        assert!(copy_session_between_roots(AgentKind::Codex, tmp.path(), &a, &b, "worker"));
        let imported = profile_usage(AgentKind::Codex, &b);
        assert!(imported.quota_fetched_at_unix.is_none());
        assert_eq!(imported.recent_24h.total(), 0);
        let next = prefix + &row(700, 12, now + 90);
        write(&b.join(file), &next);
        let rep = profile_usage(AgentKind::Codex, &b);
        assert_eq!(rep.recent_24h.total(), 200);
        assert_eq!(rep.window_5h.used_percent, Some(12.0));
        assert!(rep.quota_fetched_at_unix.is_some());
        assert!(copy_session_between_roots(AgentKind::Codex, tmp.path(), &b, &a, "worker"));
        let original = profile_usage(AgentKind::Codex, &a);
        assert_eq!(original.window_5h.used_percent, Some(81.0));
        assert_eq!(original.recent_24h.total(), 500);
        write(&b.join(file), &(next + &row(710, 97, now - 1)));
        let reset = profile_usage(AgentKind::Codex, &b);
        assert_eq!(reset.window_5h.used_percent, None);
        assert_eq!(reset.window_5h.resets_at_unix, None);
    }

    #[test]
    fn profile_usage_parses_5h_and_weekly_windows_and_codex_rate_limits() {
        let dir = tempfile::tempdir().unwrap();
        let now = unix_secs(SystemTime::now());
        // Codex: auth.json + server-reported 5h primary & 7d weekly secondary rate_limits.
        let codex_root = dir.path().join("codex-plus");
        write(&codex_root.join("auth.json"), "{\"access_token\":\"ok\"}");
        write(
            &codex_root.join("sessions/2026/11/23/rollout-2026-11-23-test.jsonl"),
            &format!(
                concat!(
                    "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"total_token_usage\":{{\"input_tokens\":5000,\"output_tokens\":1200}}}},",
                    "\"rate_limits\":{{\"plan_type\":\"plus\",\"primary\":{{\"used_percent\":64.0,\"window_minutes\":300,\"resets_at\":{}}},\"secondary\":{{\"used_percent\":28.5,\"window_minutes\":10080,\"resets_at\":{}}}}}}}}}\n"
                ),
                now + 7200,
                now + 3 * 86_400
            ),
        );
        let rep = profile_usage(AgentKind::Codex, &codex_root);
        assert_eq!(rep.signed_in, Some(true));
        assert_eq!(rep.plan_type.as_deref(), Some("plus"));
        assert_eq!(rep.window_5h.used_percent, Some(64.0));
        assert_eq!(rep.window_5h.window_minutes, Some(300));
        assert_eq!(rep.window_5h.resets_at_unix, Some(now + 7200));
        assert_eq!(rep.window_weekly.used_percent, Some(28.5));
        assert_eq!(rep.window_weekly.window_minutes, Some(10080));
        assert_eq!(rep.window_weekly.resets_at_unix, Some(now + 3 * 86_400));
        assert_eq!(rep.window_5h.tokens.total(), 6200);
        assert_eq!(rep.window_weekly.tokens.total(), 6200);

        // Unsigned isolated Codex profile reports signed_in = Some(false).
        let empty_codex = dir.path().join("codex-empty");
        fs::create_dir_all(&empty_codex).unwrap();
        assert_eq!(profile_usage(AgentKind::Codex, &empty_codex).signed_in, Some(false));

        // Codex Free plan (30d primary only, secondary: null): does NOT fabricate a 5h window,
        // and extracts account_email + fallback plan from `tokens.id_token` JWT payload.
        let codex_free = dir.path().join("codex-free");
        // Header `{"alg":"none"}` + payload `{"email":"dev@openai.test","https://api.openai.com/auth":{"chatgpt_plan_type":"plus"}}`
        let fake_jwt = "eyJhbGciOiJub25lIn0.eyJlbWFpbCI6ImRldkBvcGVuYWkudGVzdCIsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X3BsYW5fdHlwZSI6InBsdXMifX0.sig";
        write(
            &codex_free.join("auth.json"),
            &format!("{{\"tokens\":{{\"access_token\":\"ok\",\"id_token\":\"{fake_jwt}\"}}}}"),
        );
        write(
            &codex_free.join("sessions/2026/11/23/rollout-free.jsonl"),
            &format!(
                concat!(
                    "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"total_token_usage\":{{\"input_tokens\":1000,\"output_tokens\":500}}}},",
                    "\"rate_limits\":{{\"plan_type\":\"free\",\"primary\":{{\"used_percent\":7.0,\"window_minutes\":43200,\"resets_at\":{}}},\"secondary\":null}}}}}}\n"
                ),
                now + 20 * 86_400
            ),
        );
        let free_rep = profile_usage(AgentKind::Codex, &codex_free);
        assert_eq!(free_rep.account_email.as_deref(), Some("dev@openai.test"));
        assert_eq!(free_rep.plan_type.as_deref(), Some("free"));
        assert_eq!(free_rep.window_5h.used_percent, None);
        assert_eq!(free_rep.window_5h.window_minutes, None);
        assert_eq!(free_rep.window_5h.resets_at_unix, None);
        assert_eq!(free_rep.window_weekly.used_percent, Some(7.0));
        assert_eq!(free_rep.window_weekly.window_minutes, Some(43200));

        // Codex with only auth.json (no sessions yet): falls back to JWT plan_type + email.
        let codex_fresh = dir.path().join("codex-fresh");
        write(
            &codex_fresh.join("auth.json"),
            &format!("{{\"tokens\":{{\"access_token\":\"ok\",\"id_token\":\"{fake_jwt}\"}}}}"),
        );
        let fresh_rep = profile_usage(AgentKind::Codex, &codex_fresh);
        assert_eq!(fresh_rep.account_email.as_deref(), Some("dev@openai.test"));
        assert_eq!(fresh_rep.plan_type.as_deref(), Some("plus"));

        // Claude Code: reads real `cachedUsageUtilization` & `oauthAccount.planDisplayName` from `.claude.json`.
        let claude_home = dir.path().join("claude-home");
        let claude_root = claude_home.join(".claude");
        fs::create_dir_all(&claude_root).unwrap();
        write(
            &claude_home.join(".claude.json"),
            concat!(
                "{",
                "\"oauthAccount\":{\"accountUuid\":\"acct-1\",\"planDisplayName\":\"Ultra\"},",
                "\"cachedUsageUtilization\":{\"utilization\":{",
                "\"five_hour\":{\"utilization\":12,\"resets_at\":\"2099-01-01T06:00:00+00:00\"},",
                "\"seven_day\":{\"utilization\":4,\"resets_at\":\"2099-01-07T16:00:00+00:00\"}",
                "}}}"
            ),
        );
        let claude_rep = profile_usage(AgentKind::Claude, &claude_root);
        assert_eq!(claude_rep.signed_in, Some(true));
        assert_eq!(claude_rep.plan_type.as_deref(), Some("Ultra"));
        assert_eq!(claude_rep.window_5h.used_percent, Some(12.0));
        assert!(claude_rep.window_5h.resets_at_unix.is_some());
        assert_eq!(claude_rep.window_weekly.used_percent, Some(4.0));
        assert!(claude_rep.window_weekly.resets_at_unix.is_some());

        // ISO timestamp parser sanity check.
        assert_eq!(parse_iso_unix("1970-01-01T00:00:00Z"), Some(0));
        assert!(parse_iso_unix("2026-11-20T04:44:38.403Z").is_some());
        let t_utc = parse_iso_unix("2026-11-20T04:00:00Z").unwrap();
        let t_off = parse_iso_unix("2026-11-20T11:00:00+07:00").unwrap();
        assert_eq!(t_utc, t_off);

        // Antigravity CLI session listing & resume from history.jsonl.
        let agy_home = dir.path().join("agy-home");
        write(
            &agy_home.join(".gemini/antigravity-cli/history.jsonl"),
            concat!(
                "{\"display\":\"fix sidebar scroll\",\"timestamp\":1795378000000,\"workspace\":\"/work/app\",\"conversationId\":\"4a5903a6-3a74-4a07-873a-9905821e63e8\"}\n",
                "{\"display\":\"p\",\"timestamp\":1795378500000,\"workspace\":\"/work/app\",\"conversationId\":\"4a5903a6-3a74-4a07-873a-9905821e63e8\"}\n",
                "{\"display\":\"other repo\",\"timestamp\":1795379000000,\"workspace\":\"/work/other\",\"conversationId\":\"99999999-1111-2222-3333-444444444444\"}\n",
            ),
        );
        let agy_sessions = list(AgentKind::Antigravity, Path::new("/work/app"), &Roots::under(&agy_home), 10);
        assert_eq!(agy_sessions.len(), 1);
        assert_eq!(agy_sessions[0].id, "4a5903a6-3a74-4a07-873a-9905821e63e8");
        assert_eq!(agy_sessions[0].title, "fix sidebar scroll");
        assert_eq!(
            resume_command(AgentKind::Antigravity, "agy", "4a5903a6-3a74-4a07-873a-9905821e63e8").as_deref(),
            Some("agy --conversation 4a5903a6-3a74-4a07-873a-9905821e63e8")
        );

        // Non-cached TokenUsage::total() excludes cache_read so repeated prompt-cache reads don't inflate totals 80x.
        let tok = TokenUsage { input: 1_200, output: 800, cache_read: 950_000 };
        assert_eq!(tok.total(), 2_000);

        // Top-level timestamp extraction ignores embedded payloads and preserves timezone offset.
        let line = r#"{"payload":{"timestamp":"2020-01-01T00:00:00Z"},"text":"\"timestamp\":\"2019-01-01T00:00:00Z\"","timestamp":"2026-11-20T11:00:00+07:00"}"#;
        assert_eq!(top_level_json_str(line, "timestamp"), Some("2026-11-20T11:00:00+07:00"));
        assert_eq!(parse_iso_unix(top_level_json_str(line, "timestamp").unwrap()), Some(t_utc));

        // Antigravity CLI profile usage scans real per-turn transcript tokens & cli.log auth email.
        let agy_root = agy_home.join(".gemini/antigravity-cli");
        write(
            &agy_root.join("cli.log"),
            "I1123 19:25:59.409664 275 server_oauth.go:221] applyAuthResult: email=dev@example.com, authMethod=consumer, quotaProject=\n",
        );
        // Use a recent RFC3339 UTC timestamp matching `now` so both 5h and 7d windows include it.
        let now_s = {
            let days = now / 86_400;
            let rem = now % 86_400;
            // Civil date from Unix days (Howard Hinnant algorithm).
            let z = days + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = mp + if mp < 10 { 3 } else { -9 };
            let y = y + i64::from(m <= 2);
            format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
        };
        write(
            &agy_root.join("brain/conv-1/.system_generated/logs/transcript.jsonl"),
            &format!(
                concat!(
                    "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"{now_s}\"}}\n",
                    "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"{now_s}\",\"input_tokens\":10000,\"output_tokens\":2000,\"cache_read_tokens\":50000}}\n",
                    "{{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"{now_s}\",\"input_tokens\":2000,\"output_tokens\":1000,\"cache_read_tokens\":30000}}\n"
                ),
                now_s = now_s
            ),
        );
        let agy_rep = profile_usage(AgentKind::Antigravity, &agy_root);
        assert_eq!(agy_rep.signed_in, Some(true));
        assert_eq!(agy_rep.account_email.as_deref(), Some("dev@example.com"));
        assert_eq!(agy_rep.window_5h.tokens.total(), 15_000);
        assert_eq!(agy_rep.window_5h.tokens.cache_read, 80_000);
        // Counts real user turns (`USER_INPUT`), not every internal planner tool step.
        assert_eq!(agy_rep.window_5h.turns, 1);
        assert_eq!(agy_rep.window_weekly.tokens.total(), 15_000);
        assert_eq!(agy_rep.window_5h.used_percent, None);
        // Does not fabricate a rolling reset clock that differs from Google's server quota window.
        assert_eq!(agy_rep.window_5h.resets_at_unix, None);
        assert_eq!(agy_rep.window_weekly.resets_at_unix, None);

        // Per-file usage cache hit stays identical, and appending a new turn invalidates cleanly!
        let agy_rep_cached = profile_usage(AgentKind::Antigravity, &agy_root);
        assert_eq!(agy_rep_cached.window_5h.tokens.total(), 15_000);
        write(
            &agy_root.join("brain/conv-1/.system_generated/logs/transcript.jsonl"),
            &format!(
                concat!(
                    "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"{now_s}\"}}\n",
                    "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"{now_s}\",\"input_tokens\":10000,\"output_tokens\":2000,\"cache_read_tokens\":50000}}\n",
                    "{{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"{now_s}\",\"input_tokens\":2000,\"output_tokens\":1000,\"cache_read_tokens\":30000}}\n",
                    "{{\"step_index\":3,\"type\":\"USER_INPUT\",\"created_at\":\"{now_s}\"}}\n",
                    "{{\"step_index\":4,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"{now_s}\",\"input_tokens\":4000,\"output_tokens\":1000,\"cache_read_tokens\":0}}\n"
                ),
                now_s = now_s
            ),
        );
        let agy_rep_updated = profile_usage(AgentKind::Antigravity, &agy_root);
        assert_eq!(agy_rep_updated.window_5h.tokens.total(), 20_000);
        assert_eq!(agy_rep_updated.window_5h.turns, 2);

        // Switching Google accounts in a newer `log/cli-*.log` overrides an older `cli.log` email!
        age(&agy_root.join("cli.log"), 120);
        write(
            &agy_root.join("log/cli-20261125-150000.log"),
            "I1125 15:00:01.100 310 server_oauth.go:221] applyAuthResult: email=fresh@example.com, authMethod=consumer, quotaProject=\n",
        );
        let agy_rep_switched = profile_usage(AgentKind::Antigravity, &agy_root);
        assert_eq!(agy_rep_switched.account_email.as_deref(), Some("fresh@example.com"));

        // `agy acp --login` writes `applyAuthResult` to `log/acp-login-*.log`; verify `antigravity_auth_email_since` reads it cleanly!
        let cutoff = SystemTime::now() - Duration::from_secs(10);
        age(&agy_root.join("cli.log"), 300);
        age(&agy_root.join("log/cli-20261125-150000.log"), 300);
        write(
            &agy_root.join("log/acp-login-20261209_004358-66205.log"),
            "I1209 00:44:06.508 72 server_oauth.go:221] applyAuthResult: email=newprofile@example.com, authMethod=consumer, quotaProject=\n",
        );
        assert_eq!(
            antigravity_auth_email_since(&agy_root, Some(cutoff)).as_deref(),
            Some("newprofile@example.com")
        );
    }

    #[test]
    fn parses_real_agy_usage_json_and_applies_to_profile_report() {
        let sample = r#"{"conversation_id":"","status":"SUCCESS","command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"Refreshes in 5 days.","window":"weekly","remaining_fraction":0.722965,"reset_time":"2026-12-13T01:33:20Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","description":"Refreshes in 3 hours.","window":"5h","remaining_fraction":0.978806,"reset_time":"2026-12-07T18:31:03Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
        let snap = parse_agy_usage_json(sample, 1_796_655_000).expect("must parse agy usage json");
        assert_eq!(snap.groups.len(), 2);
        assert_eq!(snap.groups[0].name, "Gemini Models");
        // 5h is sorted before weekly
        assert_eq!(snap.groups[0].buckets[0].window, "5h");
        assert_eq!(snap.groups[0].buckets[1].window, "weekly");
        assert!(snap.groups[0].buckets[0].resets_at_unix.is_some());
        // Epoch 1970-01-01 reset_time is ignored cleanly
        assert_eq!(snap.groups[1].buckets[0].resets_at_unix, None);

        let mut report = ProfileUsageReport::default();
        apply_agy_quota(&mut report, &snap);
        assert_eq!(report.quota_groups.len(), 2);
        let u5 = report.window_5h.used_percent.expect("5h used %");
        let uw = report.window_weekly.used_percent.expect("weekly used %");
        assert!((u5 - 2.12).abs() < 0.1, "got {u5}");
        assert!((uw - 27.70).abs() < 0.1, "got {uw}");
        assert!(report.window_5h.resets_at_unix.is_some());
        assert!(report.window_weekly.resets_at_unix.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn usage_runs_the_windows_launcher_beside_an_npm_script() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("agy tools");
        write(&bin.join("test-agy"), "#!/bin/sh\nexit 1");
        write(&bin.join("test-agy.cmd"), r#"@echo off
if not "%1 %2"=="usage --json" exit /b 1
echo {"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.7,"reset_time":"2099-12-15T10:00:00Z"}]}]}}}
"#);
        let env = [("PATH".into(), bin.to_string_lossy().into_owned())];
        fetch_agy_usage_live("test-agy", &env, &[]).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fetch_agy_usage_live_runs_mock_cli_and_replaces_stale_pro_groups_on_switch() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock-agy");
        fs::write(
            &script,
            r#"#!/bin/sh
if [ "$1" = "usage" ] && [ "$2" = "--json" ]; then
  if [ "$MOCK_AGY_ACCOUNT" = "agy5" ]; then
    printf '%s\n' '{"conversation_id":"","status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Hydrogen","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.99,"reset_time":"2099-12-15T10:00:00Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.985,"reset_time":"2099-12-15T10:00:00Z"}]}]}}}'
  else
    printf '%s\n' '{"conversation_id":"","status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Hydrogen","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.70,"reset_time":"2099-12-15T10:00:00Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.90,"reset_time":"2099-12-15T10:00:00Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5","buckets":[{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.50,"reset_time":"2099-12-15T10:00:00Z"}]}]}}}'
  fi
  exit 0
fi
exit 2
"#,
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let prog = script.to_string_lossy().into_owned();
        let mut report = ProfileUsageReport::default();

        let snap_pro = fetch_agy_usage_live(
            &prog,
            &[("MOCK_AGY_ACCOUNT".into(), "agy1".into())],
            &[],
        )
        .expect("pro usage subprocess");
        apply_agy_quota(&mut report, &snap_pro);
        assert_eq!(report.quota_groups.len(), 2);
        assert!(report.quota_groups.iter().any(|g| g.name == "Claude and GPT models"));

        // Switching to Hydrogen-only `agy5` must completely replace Pro quota groups and update windows.
        let snap_free = fetch_agy_usage_live(
            &prog,
            &[("MOCK_AGY_ACCOUNT".into(), "agy5".into())],
            &[],
        )
        .expect("hydrogen-only usage subprocess");
        apply_agy_quota(&mut report, &snap_free);
        assert_eq!(report.quota_groups.len(), 1);
        assert_eq!(report.quota_groups[0].name, "Gemini Models");
        let desc = report.quota_groups[0].description.as_deref().unwrap_or("");
        assert!(desc.contains("Gemini 4 Hydrogen"));
        assert!(!desc.contains("Neon"));
        let u5 = report.window_5h.used_percent.expect("updated 5h %");
        assert!((u5 - 1.5).abs() < 0.1, "expected 1.5% used on agy5, got {u5}");
    }

    #[test]
    fn strip_verbatim_decode_uri_and_claude_session_type_dispatch() {
        assert_eq!(strip_verbatim_str(r"\\?\C:\Users\me\repo"), r"C:\Users\me\repo");
        assert_eq!(strip_verbatim_str(r"\\?\UNC\srv\share\repo"), r"\\srv\share\repo");
        assert_eq!(
            claude_dir_name(Path::new(&strip_verbatim_str(r"\\?\C:\Users\me\repo"))),
            "C--Users-me-repo"
        );

        assert_eq!(decode_workspace_uri("file:///Users/me/My%20App"), PathBuf::from("/Users/me/My App"));
        assert_eq!(
            decode_workspace_uri("file:///c:/Users/me/My%20App"),
            PathBuf::from(if cfg!(windows) { r"C:\Users\me\My App" } else { "C:/Users/me/My App" })
        );

        // Assistant line containing nested `"type":"user"` must not be mistaken for a user prompt,
        // and user line containing nested `"type":"custom-title"` must still extract `first` and `gitBranch`.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("12345678-1234-1234-1234-1234567890ab.jsonl");
        let lines = concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","input":{"type":"user"}},{"type":"text","text":"Assistant reply"}]}}"#,
            "\n",
            r#"{"type":"user","gitBranch":"feat/fix","message":{"content":"Investigate {\"type\":\"custom-title\"} parsing"}}"#,
            "\n"
        );
        fs::write(&file, lines).unwrap();
        let sess = claude_session(&file, SystemTime::UNIX_EPOCH).expect("session parsed");
        assert_eq!(sess.branch.as_deref(), Some("feat/fix"));
        assert!(sess.title.starts_with("Investigate"));
    }
}

#[cfg(test)]
mod begun_with_tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tc-begun-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(path: &Path, lines: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.iter().map(|v| format!("{v}\n")).collect::<String>()).unwrap();
    }

    /// 2026-01-01T10:00:00Z plus `secs`.
    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_261_600 + secs)
    }

    const PROMPT: &str = "Run the nightly checks\nand report.";

    #[test]
    fn claude_by_its_first_prompt_and_start() {
        let home = tmp("claude");
        let roots = Roots::under(&home);
        let project = Path::new("/work/app");
        let dir = home.join(".claude/projects").join(claude_dir_name(project));
        let conv = |id: &str, ts: &str, prompt: &str| {
            write(
                &dir.join(format!("{id}.jsonl")),
                &[
                    json!({"type":"user","isMeta":true,"timestamp":ts,"message":{"content":"<local-command-caveat>x</local-command-caveat>"}}),
                    json!({"type":"user","timestamp":ts,"message":{"content":prompt}}),
                    json!({"type":"ai-title","aiTitle":"Nightly checks"}),
                ],
            )
        };
        conv("aaaaaaaa-0000-4000-8000-000000000001", "2026-01-01T10:00:30Z", "Run the nightly  checks and report.");
        conv("aaaaaaaa-0000-4000-8000-000000000002", "2026-01-01T10:00:10Z", "Something else entirely");
        conv("aaaaaaaa-0000-4000-8000-000000000003", "2026-01-01T12:00:00Z", PROMPT);
        // The run's (10:00–10:05): the one begun with its prompt then, whatever its title.
        assert_eq!(begun_with(AgentKind::Claude, project, &roots, PROMPT, at(0), Some(at(300))).as_deref(), Some("aaaaaaaa-0000-4000-8000-000000000001"));
        // A later run (11:59–): its own, not the earlier one.
        assert_eq!(begun_with(AgentKind::Claude, project, &roots, PROMPT, at(7140), None).as_deref(), Some("aaaaaaaa-0000-4000-8000-000000000003"));
        // Another prompt: none rather than a guess.
        assert_eq!(begun_with(AgentKind::Claude, project, &roots, "Fix the flaky test", at(0), None), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_by_folder_prompt_and_start() {
        let home = tmp("codex");
        let roots = Roots::under(&home);
        let day = home.join(".codex/sessions/2026/01/01");
        let conv = |id: &str, cwd: &str, ts: &str, prompt: &str| {
            write(
                &day.join(format!("rollout-2026-01-01T10-00-00-{id}.jsonl")),
                &[
                    json!({"type":"session_meta","timestamp":ts,"payload":{"id":id,"cwd":cwd,"timestamp":ts}}),
                    json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}),
                    json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":prompt}]}}}),
                ],
            )
        };
        conv("01a20000-0000-7000-8000-000000000001", "/work/other", "2026-01-01T10:00:05Z", PROMPT);
        conv("01a20000-0000-7000-8000-000000000002", "/work/app", "2026-01-01T10:00:20Z", PROMPT);
        assert_eq!(
            begun_with(AgentKind::Codex, Path::new("/work/app"), &roots, PROMPT, at(0), Some(at(300))).as_deref(),
            Some("01a20000-0000-7000-8000-000000000002")
        );
        assert_eq!(begun_with(AgentKind::Codex, Path::new("/work/app"), &roots, PROMPT, at(600), None), None, "begun before the run");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn antigravity_by_its_request() {
        let home = tmp("agy");
        let roots = Roots::under(&home);
        let brain = home.join(".gemini/antigravity-cli/brain");
        let conv = |id: &str, ts: &str, request: &str| {
            write(
                &brain.join(id).join(".system_generated/logs/transcript.jsonl"),
                &[
                    json!({"step_index":0,"type":"USER_INPUT","created_at":ts,"content":format!("<USER_REQUEST>\n{request}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: x.\n</ADDITIONAL_METADATA>")}),
                    json!({"step_index":1,"type":"SYSTEM_MESSAGE","created_at":ts,"content":"x"}),
                ],
            )
        };
        conv("95eaec6d-8234-44c8-ac04-9fcd338a0dd4", "2026-01-01T10:00:40Z", PROMPT);
        conv("95eaec6d-8234-44c8-ac04-9fcd338a0dd5", "2026-01-01T10:00:50Z", "Reply with only DONE");
        assert_eq!(
            begun_with(AgentKind::Antigravity, Path::new("/anywhere"), &roots, PROMPT, at(0), Some(at(300))).as_deref(),
            Some("95eaec6d-8234-44c8-ac04-9fcd338a0dd4")
        );
        let _ = fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;
    use serde_json::json;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tc-title-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(path: &Path, lines: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.iter().map(|v| format!("{v}\n")).collect::<String>()).unwrap();
    }

    #[test]
    fn claude_names_a_conversation_as_its_resume_list_does() {
        let home = tmp("claude");
        let roots = Roots::under(&home);
        let project = Path::new("/work/app");
        let id = "aaaaaaaa-0000-4000-8000-000000000001";
        let path = home.join(".claude/projects").join(claude_dir_name(project)).join(format!("{id}.jsonl"));
        // Nothing written yet: no name.
        assert_eq!(title(AgentKind::Claude, project, &roots, id), None);
        let mut lines = vec![
            json!({"type":"user","message":{"content":"fix the login form"}}),
            json!({"type":"user","message":{"content":"now the signup form too"}}),
            json!({"type":"last-prompt","lastPrompt":"now the signup form too"}),
        ];
        write(&path, &lines);
        // Before it makes a title: the first prompt, not the latest.
        assert_eq!(title(AgentKind::Claude, project, &roots, id).as_deref(), Some("fix the login form"));
        lines.push(json!({"type":"ai-title","aiTitle":"Login form fix"}));
        write(&path, &lines);
        assert_eq!(title(AgentKind::Claude, project, &roots, id).as_deref(), Some("Login form fix"));
        lines.push(json!({"type":"custom-title","customTitle":"Auth forms"}));
        lines.push(json!({"type":"ai-title","aiTitle":"Signup form"}));
        write(&path, &lines);
        assert_eq!(title(AgentKind::Claude, project, &roots, id).as_deref(), Some("Auth forms"));
        // Ran in another folder (the shell moved since): found there.
        assert_eq!(title(AgentKind::Claude, Path::new("/work/app/src"), &roots, id).as_deref(), Some("Auth forms"));
        assert_eq!(title(AgentKind::Claude, project, &roots, "../etc"), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_names_a_conversation_by_its_thread_name_else_its_first_prompt() {
        let home = tmp("codex");
        let roots = Roots::under(&home);
        let id = "01a22646-57d4-7422-b286-9d3b54d1f20d";
        write(
            &home.join(".codex/sessions/2026/11/29").join(format!("rollout-2026-11-29T07-47-00-{id}.jsonl")),
            &[
                json!({"type":"session_meta","payload":{"id":id,"cwd":"/work/app"}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"list the numbers 1 to 150"}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"and now backwards"}}),
            ],
        );
        let cwd = Path::new("/work/app");
        assert_eq!(title(AgentKind::Codex, cwd, &roots, id).as_deref(), Some("list the numbers 1 to 150"));
        write(
            &home.join(".codex/session_index.jsonl"),
            &[
                json!({"id":"01a22649-031b-7590-a905-3ef9901060e8","thread_name":"Another one"}),
                json!({"id":id,"thread_name":"List whole numbers 1–150"}),
                json!({"id":id,"thread_name":"Numbers, renamed"}),
            ],
        );
        assert_eq!(title(AgentKind::Codex, cwd, &roots, id).as_deref(), Some("Numbers, renamed"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn antigravity_names_a_conversation_by_its_annotation_else_its_first_request() {
        let home = tmp("agy");
        let roots = Roots::under(&home);
        let base = home.join(".gemini/antigravity-cli");
        let id = "1b619112-94ee-41de-a9e4-59b695ac02d6";
        write(
            &antigravity_log(&base.join("brain").join(id)),
            &[json!({"type":"USER_INPUT","created_at":"2026-11-29T07:51:00Z","content":"<USER_REQUEST>\nrun curl -sI https://example.com\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"})],
        );
        let cwd = Path::new("/work/app");
        assert_eq!(title(AgentKind::Antigravity, cwd, &roots, id).as_deref(), Some("run curl -sI https://example.com"));
        fs::create_dir_all(base.join("annotations")).unwrap();
        fs::write(base.join("annotations").join(format!("{id}.pbtxt")), "title:\"Run \\\"Curl\\\" Check \\303\\251t\\xc3\\xa9\"\n").unwrap();
        assert_eq!(title(AgentKind::Antigravity, cwd, &roots, id).as_deref(), Some("Run \"Curl\" Check été"));
        assert_eq!(title(AgentKind::Antigravity, cwd, &roots, "0200291e-797f-4b1d-91f6-89b4d7cf9a46"), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn antigravity_isolates_by_origin_workspace_filters_slash_and_reads_last_cache() {
        let home = tmp("agy-iso");
        let roots = Roots::under(&home);
        let base = home.join(".gemini/antigravity-cli");
        let path_a = home.join("work/project-a");
        let path_b = home.join("work/project-b");
        fs::create_dir_all(&path_a).unwrap();
        fs::create_dir_all(&path_b).unwrap();

        let conv_a = "11111111-1111-4111-8111-111111111111";
        let conv_b = "22222222-2222-4222-8222-222222222222";
        let conv_slash = "33333333-3333-4333-8333-333333333333";
        let conv_headless_a = "44444444-4444-4444-8444-444444444444";

        // `conv_a` started in path_a, then later received a prompt from path_b (cross-workspace `/resume`).
        // `conv_slash` only ran `/usage` and `/resume` and must never appear as a session.
        write(
            &base.join("history.jsonl"),
            &[
                json!({"display": "build auth api", "timestamp": 1_796_000_001_000u64, "workspace": path_a, "conversationId": conv_a}),
                json!({"display": "/usage", "timestamp": 1_796_000_002_000u64, "workspace": path_a, "conversationId": conv_slash, "type": "slash_command"}),
                json!({"display": "/resume", "timestamp": 1_796_000_003_000u64, "workspace": path_a, "conversationId": conv_slash}),
                json!({"display": "fix css grid", "timestamp": 1_796_000_004_000u64, "workspace": path_b, "conversationId": conv_b}),
                json!({"display": "continued from b", "timestamp": 1_796_000_005_000u64, "workspace": path_b, "conversationId": conv_a}),
            ],
        );

        // `conv_headless_a` started via `agy -p` / external CLI (only in `last_conversations.json` + `brain/`).
        fs::create_dir_all(base.join("cache")).unwrap();
        let mut last = serde_json::Map::new();
        last.insert(path_a.to_string_lossy().into_owned(), json!(conv_headless_a));
        last.insert(path_b.to_string_lossy().into_owned(), json!(conv_a)); // cross-workspace cache must not leak conv_a into path_b
        fs::write(base.join("cache/last_conversations.json"), serde_json::to_string(&last).unwrap()).unwrap();
        write(
            &antigravity_log(&base.join("brain").join(conv_headless_a)),
            &[json!({"type":"USER_INPUT","created_at":"2026-12-06T08:00:00Z","content":"<USER_REQUEST>\nheadless audit task\n</USER_REQUEST>"})],
        );
        fs::create_dir_all(base.join("annotations")).unwrap();
        fs::write(base.join("annotations").join(format!("{conv_headless_a}.pbtxt")), "title:\"Headless Audit Task\"\n").unwrap();

        let list_a = list(AgentKind::Antigravity, &path_a, &roots, 10);
        let ids_a: Vec<&str> = list_a.iter().map(|s| s.id.as_str()).collect();
        assert!(ids_a.contains(&conv_a), "conv_a should belong to path_a: {ids_a:?}");
        assert!(ids_a.contains(&conv_headless_a), "headless conv in last_conversations.json should sync to path_a: {ids_a:?}");
        assert!(!ids_a.contains(&conv_b), "path_b session must not leak into path_a");
        assert!(!ids_a.contains(&conv_slash), "slash-command-only session must be filtered out");
        assert_eq!(
            list_a.iter().find(|s| s.id == conv_headless_a).map(|s| s.title.as_str()),
            Some("Headless Audit Task")
        );

        let list_b = list(AgentKind::Antigravity, &path_b, &roots, 10);
        let ids_b: Vec<&str> = list_b.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids_b, vec![conv_b], "path_b must strictly isolate away conv_a from path_a");

        // `latest_for_workspace` resolves `agy -c` strictly per workspace.
        assert_eq!(
            latest_for_workspace(AgentKind::Antigravity, &path_a, &roots).map(|s| s.id),
            Some(conv_headless_a.to_string())
        );
        // `title` falls back to `history.jsonl` for a conversation without annotations/brain yet.
        assert_eq!(title(AgentKind::Antigravity, &path_b, &roots, conv_b).as_deref(), Some("fix css grid"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn gemini_title_resolves_from_project_chats() {
        let home = tmp("gemini-title");
        let roots = Roots::under(&home);
        let project = home.join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(home.join(".gemini/tmp/proj/chats")).unwrap();
        fs::write(
            home.join(".gemini/projects.json"),
            json!({"projects": { project.to_string_lossy().as_ref(): "proj" }}).to_string(),
        )
        .unwrap();
        let sid = "gem-session-1234";
        write(
            &home.join(".gemini/tmp/proj/chats/session-1.jsonl"),
            &[
                json!({"sessionId": sid}),
                json!({"type": "user", "content": "refactor router middleware"}),
            ],
        );
        assert_eq!(title(AgentKind::Gemini, &project, &roots, sid).as_deref(), Some("refactor router middleware"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn antigravity_auth_email_ignores_pre_switch_acp_server_and_scans_past_six_logs() {
        let root = tmp("agy-auth-filter");
        let log_dir = root.join("log");
        fs::create_dir_all(&log_dir).unwrap();

        let srv_log = log_dir.join("acp-server-20261209_001000-111.log");
        fs::write(&srv_log, "applyAuthResult: email=stale@example.com\n").unwrap();
        let base_t = fs::metadata(&srv_log)
            .and_then(|m| m.created())
            .unwrap_or_else(|_| SystemTime::now());
        let cutoff = base_t + std::time::Duration::from_secs(5);
        File::options()
            .write(true)
            .open(&srv_log)
            .unwrap()
            .set_modified(base_t + std::time::Duration::from_secs(10))
            .unwrap();

        if fs::metadata(&srv_log).and_then(|m| m.created()).is_ok() {
            assert_eq!(antigravity_auth_email_since(&root, Some(cutoff)), None);
        }

        let login_log = log_dir.join("acp-login-20261209_001500-99.log");
        fs::write(&login_log, "applyAuthResult: email=fresh@example.com\n").unwrap();
        File::options()
            .write(true)
            .open(&login_log)
            .unwrap()
            .set_modified(base_t + std::time::Duration::from_secs(15))
            .unwrap();

        for i in 0..8 {
            let noise = log_dir.join(format!("cli-20261209_00200{i}-200.log"));
            fs::write(&noise, "Error: Please sign in\n").unwrap();
            File::options()
                .write(true)
                .open(&noise)
                .unwrap()
                .set_modified(base_t + std::time::Duration::from_secs(20))
                .unwrap();
        }

        assert_eq!(
            antigravity_auth_email_since(&root, Some(cutoff)).as_deref(),
            Some("fresh@example.com")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
