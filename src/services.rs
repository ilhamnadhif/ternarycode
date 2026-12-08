//! Declarative per-worktree dev services & deterministic auto-port isolation.
//!
//! Repositories declare services in `<repo>/.ternarycode.toml` via `[services.<name>]` or
//! `[[services]]`. Service commands are strictly gated behind a SHA-256 trust digest stored on
//! the root project (`trusted_services_hash`) and are never auto-executed until the user
//! explicitly trusts them.
//!
//! When running services across parallel git worktrees, each worktree receives a deterministic
//! slot index (`TC_WORKTREE_INDEX=1, 2, ...`, `TC_PORT_OFFSET = slot * 10`) and free-port
//! probing starting at `base_port + offset` so parallel dev servers never collide on
//! `EADDRINUSE`.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tc_core::ProjectId;

use crate::app::{App, AppMsg};
use crate::i18n::{t, tf};
use crate::project::Project;
use crate::worktree::sha256_hex;

/// Maximum log lines retained per managed service.
pub const MAX_SERVICE_LOG_LINES: usize = 1000;
/// Maximum byte length of `.ternarycode.toml` read for services.
const MAX_TOML_BYTES: u64 = 64 * 1024;
/// Maximum ports probed above the preferred port before giving up.
const MAX_PORT_PROBES: u16 = 100;
/// Port offset step per worktree slot (root = +0, worktree 1 = +10, worktree 2 = +20, ...).
pub const PORT_OFFSET_STEP: u16 = 10;

/// Monotonic run counter so delayed output/exit events from a stopped service run are ignored.
static SERVICE_RUN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_service_run_id() -> u64 {
    SERVICE_RUN_SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Declarative definition of one managed dev service from `.ternarycode.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceSpec {
    pub name: String,
    pub command: String,
    /// Preferred base port for the primary repo (worktrees offset automatically by `slot * 10`).
    pub port: Option<u16>,
    /// Optional relative subdirectory inside the project/worktree root.
    pub cwd: Option<String>,
    /// Optional URL template (supports `$PORT`, `${PORT}`, `$TC_WORKTREE_INDEX`, `$TC_PORT_OFFSET`).
    pub url: Option<String>,
    /// Optional static environment variables from `.ternarycode.toml`.
    pub env: BTreeMap<String, String>,
}

/// Parsed `[services]` section from `.ternarycode.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoServicesConfig {
    pub services: Vec<ServiceSpec>,
    /// Canonical lowercase hex SHA-256 over all service commands, cwds, ports, urls, and envs.
    pub sha256: Option<String>,
}

/// Live execution state of one service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServiceStatus {
    #[default]
    Stopped,
    Running,
    Failed(i32),
}

/// Live runtime state for one managed service inside a project/worktree.
pub struct ServiceRuntime {
    pub spec: ServiceSpec,
    pub status: ServiceStatus,
    pub pid: Option<u32>,
    pub assigned_port: Option<u16>,
    pub detected_url: Option<String>,
    pub started_at: Option<Instant>,
    pub logs: VecDeque<String>,
    pub run_id: u64,
    pub cancel: Option<Arc<AtomicBool>>,
    pub scanner: tc_term::servers::ServerScanner,
}

impl ServiceRuntime {
    pub fn new(spec: ServiceSpec) -> Self {
        Self {
            spec,
            status: ServiceStatus::Stopped,
            pid: None,
            assigned_port: None,
            detected_url: None,
            started_at: None,
            logs: VecDeque::new(),
            run_id: 0,
            cancel: None,
            scanner: tc_term::servers::ServerScanner::new(),
        }
    }

    /// Best clickable URL for this running service (detected stdout URL, or expanded template, or
    /// `http://127.0.0.1:<port>` when running with an assigned port).
    pub fn active_url(&self, slot: u16) -> Option<String> {
        if self.status != ServiceStatus::Running {
            return None;
        }
        if let Some(u) = &self.detected_url {
            return Some(u.clone());
        }
        if let Some(tpl) = &self.spec.url {
            let expanded = expand_url_template(tpl, self.assigned_port, slot);
            if !expanded.is_empty() && !expanded.contains("$PORT") && !expanded.contains("${PORT}") {
                return Some(expanded);
            }
        }
        self.assigned_port.map(|p| format!("http://127.0.0.1:{p}"))
    }

    pub fn push_log(&mut self, line: String) {
        let clipped = clip_service_line(&line, 2_000);
        if self.logs.len() >= MAX_SERVICE_LOG_LINES {
            self.logs.pop_front();
        }
        self.logs.push_back(clipped);
    }
}

/// All configured & running services plus resizable layout state for one project/worktree.
pub struct ProjectServices {
    pub loaded_path: PathBuf,
    pub loaded_at: Instant,
    pub config_hash: Option<String>,
    pub parse_error: Option<String>,
    pub runtimes: Vec<ServiceRuntime>,
    pub selected: usize,
    pub list_width: f32,
    pub list_ratio: f32,
    pub list_collapsed: bool,
}

impl ProjectServices {
    fn new(path: PathBuf) -> Self {
        Self {
            loaded_path: path,
            loaded_at: Instant::now(),
            config_hash: None,
            parse_error: None,
            runtimes: Vec::new(),
            selected: 0,
            list_width: 320.0,
            list_ratio: 0.40,
            list_collapsed: false,
        }
    }
}

/// Messages streamed from service process threads back to the UI thread.
pub enum ServiceMsg {
    Output {
        project: ProjectId,
        name: String,
        run_id: u64,
        line: String,
    },
    Exited {
        project: ProjectId,
        name: String,
        run_id: u64,
        code: i32,
    },
}

fn clip_service_line(s: &str, max_chars: usize) -> String {
    let clean = s.trim_end_matches(['\r', '\n']);
    if clean.len() <= max_chars {
        return clean.to_string();
    }
    match clean.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}…", &clean[..idx]),
        None => clean.to_string(),
    }
}

/// Sanitizes an optional relative working directory from `.ternarycode.toml`.
/// Rejects absolute paths and any `.` / `..` traversal components.
fn sanitize_relative_cwd(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || Path::new(trimmed).is_absolute() {
        return None;
    }
    if trimmed
        .split(['/', '\\'])
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(trimmed.replace('\\', "/"))
}

/// Canonical SHA-256 digest over all service definitions so any edit invalidates prior trust.
pub fn services_config_sha256(services: &[ServiceSpec]) -> Option<String> {
    if services.is_empty() {
        return None;
    }
    let mut sorted = services.to_vec();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut payload = String::new();
    for s in &sorted {
        payload.push_str(&format!(
            "service:{}\0cmd:{}\0port:{:?}\0cwd:{:?}\0url:{:?}\0",
            s.name, s.command, s.port, s.cwd, s.url
        ));
        for (k, v) in &s.env {
            payload.push_str(&format!("env:{k}={v}\0"));
        }
        payload.push('\n');
    }
    Some(sha256_hex(payload.as_bytes()))
}

/// Parses `[services.<name>]` table-of-tables OR `[[services]]` array-of-tables from `.ternarycode.toml`.
pub fn parse_repo_services(src: &str) -> Result<RepoServicesConfig, String> {
    let value: toml::Value = toml::from_str(src).map_err(|e| e.to_string())?;
    let Some(services_val) = value.get("services") else {
        return Ok(RepoServicesConfig::default());
    };
    let mut out: Vec<ServiceSpec> = Vec::new();
    match services_val {
        toml::Value::Table(map) => {
            for (name, entry) in map {
                let Some(tbl) = entry.as_table() else {
                    continue;
                };
                if let Some(spec) = parse_service_table(Some(name.as_str()), tbl) {
                    out.push(spec);
                }
            }
        }
        toml::Value::Array(arr) => {
            for entry in arr {
                let Some(tbl) = entry.as_table() else {
                    continue;
                };
                if let Some(spec) = parse_service_table(None, tbl)
                    && !out.iter().any(|existing| existing.name == spec.name)
                {
                    out.push(spec);
                }
            }
        }
        _ => return Err("Expected [services.<name>] or [[services]] in .ternarycode.toml".to_string()),
    }
    let sha256 = services_config_sha256(&out);
    Ok(RepoServicesConfig { services: out, sha256 })
}

fn parse_service_table(fallback_name: Option<&str>, tbl: &toml::map::Map<String, toml::Value>) -> Option<ServiceSpec> {
    let name = tbl
        .get("name")
        .and_then(|v| v.as_str())
        .or(fallback_name)?
        .trim()
        .to_string();
    let command = tbl
        .get("command")
        .or_else(|| tbl.get("cmd"))
        .or_else(|| tbl.get("run"))
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    if name.is_empty() || command.is_empty() {
        return None;
    }
    let port = tbl
        .get("port")
        .and_then(|v| v.as_integer())
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&p| p > 0);
    let cwd = sanitize_relative_cwd(tbl.get("cwd").and_then(|v| v.as_str()).map(str::to_string));
    let url = tbl
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut env = BTreeMap::new();
    if let Some(env_tbl) = tbl.get("env").and_then(|v| v.as_table()) {
        for (k, v) in env_tbl {
            let key = k.trim();
            if key.is_empty() || key.contains('=') || key.contains('\0') {
                continue;
            }
            if let Some(s) = v.as_str() {
                env.insert(key.to_string(), s.to_string());
            } else if let Some(n) = v.as_integer() {
                env.insert(key.to_string(), n.to_string());
            } else if let Some(b) = v.as_bool() {
                env.insert(key.to_string(), b.to_string());
            }
        }
    }
    Some(ServiceSpec { name, command, port, cwd, url, env })
}

/// Finds the enclosing git repository root by walking parent directories for `.git` without
/// spawning a blocking `git rev-parse` subprocess on the UI thread.
fn enclosing_git_root(dir: &Path) -> Option<PathBuf> {
    let mut cur = Some(dir);
    while let Some(d) = cur {
        if d.join(".git").exists() {
            return Some(d.to_path_buf());
        }
        cur = d.parent();
    }
    None
}

/// Reads `<repo>/.ternarycode.toml` (falling back to the enclosing git repo root), bounded to 64 KB.
pub fn read_repo_services(repo: &Path) -> Result<RepoServicesConfig, String> {
    let direct = repo.join(".ternarycode.toml");
    let candidate = if direct.is_file() {
        direct
    } else if let Some(root) = enclosing_git_root(repo) {
        let p = root.join(".ternarycode.toml");
        if p.is_file() { p } else { return Ok(RepoServicesConfig::default()) }
    } else {
        return Ok(RepoServicesConfig::default());
    };
    let meta = std::fs::metadata(&candidate).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Ok(RepoServicesConfig::default());
    }
    if meta.len() > MAX_TOML_BYTES {
        return Err(t(".ternarycode.toml exceeds 64 KB limit.").to_string());
    }
    let text = std::fs::read_to_string(&candidate).map_err(|e| e.to_string())?;
    parse_repo_services(&text)
}

/// Computes the deterministic worktree slot for `project_id`:
/// - Primary (root) project -> `0` (`TC_WORKTREE_INDEX=0`, `TC_PORT_OFFSET=0`)
/// - Sibling worktrees of the same parent -> `1, 2, 3, ...` ordered stably by `ProjectId`.
pub fn worktree_slot(projects: &[Project], project_id: ProjectId) -> u16 {
    let Some(proj) = projects.iter().find(|p| p.id == project_id) else {
        return 0;
    };
    let Some(parent) = proj.parent else {
        return 0;
    };
    let mut siblings: Vec<ProjectId> = projects
        .iter()
        .filter(|p| p.parent == Some(parent))
        .map(|p| p.id)
        .collect();
    siblings.sort_unstable();
    siblings
        .iter()
        .position(|&id| id == project_id)
        .map_or(1, |idx| (idx as u16).saturating_add(1))
}

/// Probes for an available TCP port on `127.0.0.1` starting at `base_port + slot * 10`, skipping
/// any ports already reserved by other running managed services.
pub fn allocate_port(base_port: Option<u16>, slot: u16, reserved: &HashSet<u16>) -> Option<u16> {
    let base = base_port?;
    let preferred = base.saturating_add(slot.saturating_mul(PORT_OFFSET_STEP)).max(1024);
    for delta in 0..MAX_PORT_PROBES {
        let Some(cand) = preferred.checked_add(delta) else {
            break;
        };
        if cand == 0 || reserved.contains(&cand) {
            continue;
        }
        if TcpListener::bind(("127.0.0.1", cand)).is_ok() {
            return Some(cand);
        }
    }
    // Fallback: ask the OS for an ephemeral port if the probe window is completely saturated.
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
        .filter(|p| !reserved.contains(p))
}

/// Expands `$PORT`, `${PORT}`, `$TC_WORKTREE_INDEX`, `${TC_WORKTREE_INDEX}`, `$TC_PORT_OFFSET`,
/// `${TC_PORT_OFFSET}` inside a service URL template.
pub fn expand_url_template(tpl: &str, port: Option<u16>, slot: u16) -> String {
    let mut out = tpl.to_string();
    let offset = slot.saturating_mul(PORT_OFFSET_STEP).to_string();
    let idx = slot.to_string();
    if let Some(p) = port {
        let ps = p.to_string();
        out = out.replace("${PORT}", &ps).replace("$PORT", &ps);
    }
    out = out
        .replace("${TC_WORKTREE_INDEX}", &idx)
        .replace("$TC_WORKTREE_INDEX", &idx)
        .replace("${TC_PORT_OFFSET}", &offset)
        .replace("$TC_PORT_OFFSET", &offset);
    out
}

/// Formats the tail of a service's logs into a concise prompt for the active AI coding agent.
pub fn format_service_logs_prompt(service_name: &str, command: &str, port: Option<u16>, status: ServiceStatus, logs: &VecDeque<String>) -> String {
    let mut out = format!("The dev service `{service_name}` (`{command}`");
    if let Some(p) = port {
        out.push_str(&format!(", PORT={p}"));
    }
    match status {
        ServiceStatus::Failed(code) => out.push_str(&format!(") exited with code {code}.\n")),
        ServiceStatus::Running => out.push_str(") is reporting errors in its logs.\n"),
        ServiceStatus::Stopped => out.push_str(") stopped.\n"),
    }
    out.push_str("Please diagnose and fix the issue based on these recent service logs:\n\n```\n");
    let skip = logs.len().saturating_sub(80);
    let mut bytes = 0usize;
    for line in logs.iter().skip(skip) {
        if bytes + line.len() + 1 > 10_000 {
            break;
        }
        out.push_str(line);
        out.push('\n');
        bytes += line.len() + 1;
    }
    out.push_str("```\n");
    out
}

/// Starter `.ternarycode.toml` content created by the 1-click "Create .ternarycode.toml" button.
pub const STARTER_SERVICES_TOML: &str = r#"# Declarative dev services for TernaryCode.
# Each git worktree automatically gets an isolated PORT (+10 per worktree slot)
# along with TC_WORKTREE_INDEX and TC_PORT_OFFSET environment variables.

[services.web]
command = "npm run dev -- --port $PORT"
port = 3000
url = "http://localhost:$PORT"
# cwd = "frontend"

# [services.api]
# command = "cargo run"
# port = 8080
# url = "http://localhost:$PORT"
"#;

fn kill_service_pid(pid: u32, force: bool) {
    #[cfg(unix)]
    {
        if pid <= 1 || pid > i32::MAX as u32 {
            return;
        }
        let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: sending signals to a validated spawned service process group / pid.
        unsafe {
            libc::kill(-(pid as i32), sig);
            libc::kill(pid as i32, sig);
        }
    }
    #[cfg(windows)]
    {
        let _ = force;
        if pid == 0 {
            return;
        }
        std::thread::spawn(move || {
            let _ = crate::platform::command("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
    }
}

/// Spawns one service process cleanly in its own process group, streaming stdout + stderr lines
/// back via `AppMsg::Service`.
#[allow(clippy::too_many_arguments)]
fn spawn_service_process(
    project: ProjectId,
    spec: &ServiceSpec,
    project_root: &Path,
    assigned_port: Option<u16>,
    slot: u16,
    path_env: Option<&std::ffi::OsStr>,
    run_id: u64,
    tx: std::sync::mpsc::Sender<AppMsg>,
    ctx: eframe::egui::Context,
) -> Result<(u32, Arc<AtomicBool>), String> {
    let cwd = match &spec.cwd {
        Some(rel) => {
            let full = project_root.join(rel);
            if !full.is_dir() {
                return Err(tf("Service working directory '{}' does not exist.", &[rel]));
            }
            full
        }
        None => project_root.to_path_buf(),
    };

    #[cfg(unix)]
    let mut cmd = {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("/bin/sh");
        c.args(["-lc", &spec.command]);
        c.process_group(0);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = crate::platform::command("cmd");
        c.args(["/C", &spec.command]);
        c
    };

    cmd.current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.env("TC_WORKTREE_INDEX", slot.to_string());
    cmd.env("TC_PORT_OFFSET", slot.saturating_mul(PORT_OFFSET_STEP).to_string());
    cmd.env("TC_SERVICE_NAME", &spec.name);
    cmd.env("TC_PROJECT_DIR", project_root);
    if let Some(port) = assigned_port {
        cmd.env("PORT", port.to_string());
    }

    let mut child = cmd.spawn().map_err(|e| tf("Failed to start service '{}': {}", &[&spec.name, &e.to_string()]))?;
    let pid = child.id();
    let cancel = Arc::new(AtomicBool::new(false));

    // Stream stdout and stderr lines off-thread.
    let spawn_reader = |reader: Box<dyn std::io::Read + Send>, name: String, tx: std::sync::mpsc::Sender<AppMsg>, ctx: eframe::egui::Context| {
        std::thread::spawn(move || {
            let mut br = BufReader::new(reader);
            let mut buf = Vec::with_capacity(256);
            loop {
                buf.clear();
                match br.read_until(b'\n', &mut buf) {
                    Ok(0) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf).into_owned();
                        let _ = tx.send(AppMsg::Service(ServiceMsg::Output { project, name: name.clone(), run_id, line }));
                        ctx.request_repaint();
                    }
                    Err(_) => break,
                }
            }
        });
    };
    if let Some(stdout) = child.stdout.take() {
        spawn_reader(Box::new(stdout), spec.name.clone(), tx.clone(), ctx.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_reader(Box::new(stderr), spec.name.clone(), tx.clone(), ctx.clone());
    }

    // Reaper / cancel watcher thread: escalates SIGTERM -> SIGKILL before reaping so PIDs cannot be recycled.
    let cancel_w = Arc::clone(&cancel);
    let name_w = spec.name.clone();
    std::thread::spawn(move || {
        let mut killed_at: Option<Instant> = None;
        let code = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st.code().unwrap_or(if cancel_w.load(Ordering::Relaxed) { 0 } else { 1 }),
                Ok(None) => {
                    if cancel_w.load(Ordering::Relaxed) {
                        match killed_at {
                            None => {
                                kill_service_pid(pid, false);
                                killed_at = Some(Instant::now());
                            }
                            Some(at) if at.elapsed() >= Duration::from_millis(450) => {
                                kill_service_pid(pid, true);
                                let _ = child.kill();
                                let _ = child.wait();
                                break 0;
                            }
                            _ => {}
                        }
                    }
                    std::thread::sleep(Duration::from_millis(35));
                }
                Err(_) => break 1,
            }
        };
        let _ = tx.send(AppMsg::Service(ServiceMsg::Exited { project, name: name_w, run_id, code }));
        ctx.request_repaint();
    });

    Ok((pid, cancel))
}

impl App {
    /// Opens the Services right navigator for the active project and ensures `.ternarycode.toml` is loaded.
    pub fn open_services(&mut self) {
        let Some(pid) = self.active else { return };
        self.exit_zen_mode();
        self.review_close = false;
        self.drawer_maximized = false;
        self.services_view = Some(pid);
        if let Some(p) = self.project_mut(pid) {
            p.panel.rail = Some(crate::project::RightRail::Services);
            p.clear_stage_tools();
        }
        self.show_focus();
        self.ensure_project_services(pid, false);
        // Only focus a Service Logs tab automatically if a service is already running or has
        // output; otherwise let the user inspect/trust/start a service from the right rail first.
        let active_service = self.services.get(&pid).and_then(|ps| {
            let pick = ps
                .runtimes
                .get(ps.selected)
                .filter(|r| r.status == ServiceStatus::Running || !r.logs.is_empty())
                .or_else(|| {
                    ps.runtimes
                        .iter()
                        .find(|r| r.status == ServiceStatus::Running || !r.logs.is_empty())
                });
            pick.map(|r| r.spec.name.clone())
        });
        if let Some(name) = active_service
            && let Some(p) = self.project_mut(pid)
        {
            p.open_stage_tool(crate::project::StageTool::ServiceLogs(name));
        }
    }

    /// Keeps Dev Services synced with the active project whenever its right rail shows Services
    /// or its Center Stage shows a Service logs tab.
    pub fn services_follow(&mut self) {
        let Some(pid) = self.active else {
            self.services_view = None;
            return;
        };
        let wants = self.project(pid).is_some_and(|p| {
            p.panel.rail == Some(crate::project::RightRail::Services)
                || matches!(p.stage_view, crate::project::StageView::ServiceLogs(_))
        });
        if wants {
            self.services_view = Some(pid);
            self.ensure_project_services(pid, false);
        } else {
            self.services_view = None;
        }
    }

    /// Loads or refreshes `.ternarycode.toml` `[services]` for `project`, preserving live runtimes
    /// of any running services whose command did not disappear.
    pub fn ensure_project_services(&mut self, project: ProjectId, force: bool) {
        let Some(path) = self.project(project).map(|p| p.path.clone()) else { return };
        let needs_load = force
            || self.services.get(&project).is_none_or(|ps| {
                ps.loaded_path != path || ps.loaded_at.elapsed() >= Duration::from_secs(15)
            });
        if !needs_load {
            return;
        }
        let parsed = read_repo_services(&path);
        let entry = self.services.entry(project).or_insert_with(|| ProjectServices::new(path.clone()));
        entry.loaded_path = path;
        entry.loaded_at = Instant::now();
        match parsed {
            Ok(cfg) => {
                entry.parse_error = None;
                entry.config_hash = cfg.sha256;
                // Merge specs into existing runtimes so running services keep their logs & PIDs.
                let mut old = std::mem::take(&mut entry.runtimes);
                let mut next = Vec::with_capacity(cfg.services.len());
                for spec in cfg.services {
                    if let Some(pos) = old.iter().position(|r| r.spec.name == spec.name) {
                        let mut rt = old.remove(pos);
                        rt.spec = spec;
                        next.push(rt);
                    } else {
                        next.push(ServiceRuntime::new(spec));
                    }
                }
                // Stop any removed service that was still running.
                for mut gone in old {
                    if gone.status == ServiceStatus::Running {
                        if let Some(flag) = gone.cancel.take() {
                            flag.store(true, Ordering::Relaxed);
                        }
                        if let Some(pid) = gone.pid.take() {
                            kill_service_pid(pid, false);
                        }
                    }
                }
                entry.runtimes = next;
                if entry.selected >= entry.runtimes.len() {
                    entry.selected = 0;
                }
            }
            Err(e) => {
                entry.parse_error = Some(e);
            }
        }
    }

    /// Returns whether the currently loaded `.ternarycode.toml` `[services]` hash for `project`
    /// has been explicitly trusted by the user (checking both the project and its root repo).
    pub fn is_services_trusted(&self, project: ProjectId) -> bool {
        let Some(hash) = self.services.get(&project).and_then(|s| s.config_hash.as_deref()) else {
            return false;
        };
        if self.project(project).is_some_and(|p| p.trusted_services_hash.as_deref() == Some(hash)) {
            return true;
        }
        self.root_project(project)
            .is_some_and(|r| r.trusted_services_hash.as_deref() == Some(hash))
    }

    /// Explicitly trusts the current `.ternarycode.toml` `[services]` SHA-256 hash on the root project.
    pub fn trust_project_services(&mut self, project: ProjectId) {
        let Some(hash) = self.services.get(&project).and_then(|s| s.config_hash.clone()) else {
            return;
        };
        let target_id = self.root_project(project).map(|p| p.id).unwrap_or(project);
        if let Some(p) = self.project_mut(target_id) {
            p.trusted_services_hash = Some(hash.clone());
        }
        if target_id != project
            && let Some(p) = self.project_mut(project)
        {
            p.trusted_services_hash = Some(hash);
        }
        self.mark_dirty();
        self.toast_ok(t("Trusted dev services for this repository.").to_string());
    }

    /// Deterministic worktree slot for `project` (`0` = primary repo, `1..` = worktrees).
    pub fn project_worktree_slot(&self, project: ProjectId) -> u16 {
        worktree_slot(&self.projects, project)
    }

    /// Ports currently reserved by all running managed services across the entire app.
    fn reserved_service_ports(&self) -> HashSet<u16> {
        self.services
            .values()
            .flat_map(|ps| ps.runtimes.iter())
            .filter(|rt| rt.status == ServiceStatus::Running)
            .filter_map(|rt| rt.assigned_port)
            .collect()
    }

    /// Starts one named service for `project` (strictly requires prior SHA-256 trust).
    pub fn start_service(&mut self, project: ProjectId, name: &str) {
        self.ensure_project_services(project, false);
        if !self.is_services_trusted(project) {
            self.toast_with(
                crate::app::ToastKind::Warn,
                t("Trust .ternarycode.toml services before starting them.").to_string(),
                None,
            );
            return;
        }
        let Some(project_root) = self.project(project).map(|p| p.path.clone()) else { return };
        let slot = self.project_worktree_slot(project);
        let reserved = self.reserved_service_ports();
        let Some(spec) = self
            .services
            .get(&project)
            .and_then(|ps| ps.runtimes.iter().find(|r| r.spec.name == name))
            .map(|r| (r.spec.clone(), r.status))
        else {
            return;
        };
        if spec.1 == ServiceStatus::Running {
            return;
        }
        let spec = spec.0;
        let assigned_port = allocate_port(spec.port, slot, &reserved);
        let run_id = next_service_run_id();
        let path_env = self.lsp.path_env.clone().or_else(|| Some(tc_lsp::servers::user_path()));
        match spawn_service_process(
            project,
            &spec,
            &project_root,
            assigned_port,
            slot,
            path_env.as_deref(),
            run_id,
            self.app_tx.clone(),
            self.ctx.clone(),
        ) {
            Ok((pid, cancel)) => {
                if let Some(rt) = self
                    .services
                    .get_mut(&project)
                    .and_then(|ps| ps.runtimes.iter_mut().find(|r| r.spec.name == name))
                {
                    rt.status = ServiceStatus::Running;
                    rt.pid = Some(pid);
                    rt.assigned_port = assigned_port;
                    rt.detected_url = None;
                    rt.started_at = Some(Instant::now());
                    rt.run_id = run_id;
                    rt.cancel = Some(cancel);
                    rt.scanner = tc_term::servers::ServerScanner::new();
                    let header = match assigned_port {
                        Some(p) => format!("[ternarycode] Started '{}' (PORT={p}, slot={slot}): {}", spec.name, spec.command),
                        None => format!("[ternarycode] Started '{}' (slot={slot}): {}", spec.name, spec.command),
                    };
                    rt.push_log(header);
                }
            }
            Err(e) => {
                if let Some(rt) = self
                    .services
                    .get_mut(&project)
                    .and_then(|ps| ps.runtimes.iter_mut().find(|r| r.spec.name == name))
                {
                    rt.status = ServiceStatus::Failed(1);
                    rt.push_log(format!("[ternarycode] Error: {e}"));
                }
                self.toast_err(e);
            }
        }
    }

    /// Stops one named service cleanly (signals its entire process group).
    pub fn stop_service(&mut self, project: ProjectId, name: &str) {
        let Some(rt) = self
            .services
            .get_mut(&project)
            .and_then(|ps| ps.runtimes.iter_mut().find(|r| r.spec.name == name))
        else {
            return;
        };
        if let Some(flag) = rt.cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(pid) = rt.pid.take() {
            kill_service_pid(pid, false);
        }
        rt.status = ServiceStatus::Stopped;
        rt.detected_url = None;
        rt.push_log(format!("[ternarycode] Stopped '{name}'."));
    }

    /// Restarts one named service cleanly.
    pub fn restart_service(&mut self, project: ProjectId, name: &str) {
        self.stop_service(project, name);
        self.start_service(project, name);
    }

    /// Starts all configured services for `project`.
    pub fn start_all_services(&mut self, project: ProjectId) {
        self.ensure_project_services(project, false);
        if !self.is_services_trusted(project) {
            self.toast_with(
                crate::app::ToastKind::Warn,
                t("Trust .ternarycode.toml services before starting them.").to_string(),
                None,
            );
            return;
        }
        let names: Vec<String> = self
            .services
            .get(&project)
            .map(|ps| ps.runtimes.iter().map(|r| r.spec.name.clone()).collect())
            .unwrap_or_default();
        for name in names {
            self.start_service(project, &name);
        }
    }

    /// Stops every running managed service of `project`.
    pub fn stop_project_services(&mut self, project: ProjectId) {
        let Some(ps) = self.services.get_mut(&project) else { return };
        for rt in &mut ps.runtimes {
            if let Some(flag) = rt.cancel.take() {
                flag.store(true, Ordering::Relaxed);
            }
            if let Some(pid) = rt.pid.take() {
                kill_service_pid(pid, false);
            }
            if rt.status == ServiceStatus::Running {
                rt.status = ServiceStatus::Stopped;
                rt.detected_url = None;
            }
        }
    }

    /// Stops every managed service across all projects (called on app quit and restart).
    pub fn stop_all_services(&mut self) {
        let ids: Vec<ProjectId> = self.services.keys().copied().collect();
        for id in ids {
            self.stop_project_services(id);
        }
    }

    /// Handles live output and exit notifications from managed service threads.
    pub fn on_service_msg(&mut self, msg: ServiceMsg) {
        match msg {
            ServiceMsg::Output { project, name, run_id, line } => {
                let Some(rt) = self
                    .services
                    .get_mut(&project)
                    .and_then(|ps| ps.runtimes.iter_mut().find(|r| r.spec.name == name))
                else {
                    return;
                };
                if rt.run_id != run_id {
                    return;
                }
                let mut found = Vec::new();
                rt.scanner.scan(line.as_bytes(), &mut found);
                if let Some(first) = found.into_iter().last() {
                    rt.detected_url = Some(first.url);
                }
                rt.push_log(line);
            }
            ServiceMsg::Exited { project, name, run_id, code } => {
                let Some(rt) = self
                    .services
                    .get_mut(&project)
                    .and_then(|ps| ps.runtimes.iter_mut().find(|r| r.spec.name == name))
                else {
                    return;
                };
                if rt.run_id != run_id {
                    return;
                }
                let was_cancelled = rt.cancel.as_ref().is_some_and(|f| f.load(Ordering::Relaxed));
                rt.pid = None;
                rt.cancel = None;
                rt.detected_url = None;
                if was_cancelled || code == 0 {
                    rt.status = ServiceStatus::Stopped;
                    if !was_cancelled {
                        rt.push_log(format!("[ternarycode] '{}' exited (code 0).", name));
                    }
                } else {
                    rt.status = ServiceStatus::Failed(code);
                    rt.push_log(format!("[ternarycode] '{}' exited with code {code}.", name));
                }
            }
        }
    }

    /// Live `(url, label)` pairs for running managed services of `project` (surfaced in `server_chip`).
    pub fn project_service_urls(&self, project: ProjectId) -> Vec<(String, String)> {
        let Some(ps) = self.services.get(&project) else {
            return Vec::new();
        };
        let slot = self.project_worktree_slot(project);
        ps.runtimes
            .iter()
            .filter_map(|rt| {
                let url = rt.active_url(slot)?;
                Some((url, format!("service: {}", rt.spec.name)))
            })
            .collect()
    }

    /// Number of currently running managed services for `project`.
    pub fn running_services_count(&self, project: ProjectId) -> usize {
        self.services
            .get(&project)
            .map_or(0, |ps| ps.runtimes.iter().filter(|r| r.status == ServiceStatus::Running).count())
    }

    /// Sends the tail of a service's logs directly to the project's active agent/terminal pane.
    pub fn send_service_logs_to_agent(&mut self, ctx: &eframe::egui::Context, project: ProjectId, name: &str) {
        let Some(prompt) = self
            .services
            .get(&project)
            .and_then(|ps| ps.runtimes.iter().find(|r| r.spec.name == name))
            .map(|rt| format_service_logs_prompt(&rt.spec.name, &rt.spec.command, rt.assigned_port, rt.status, &rt.logs))
        else {
            return;
        };
        let target = self
            .ship_agent_pane(project)
            .map(|(id, _)| id)
            .or_else(|| self.project(project).and_then(Project::current_pane))
            .or_else(|| self.current_pane());
        let Some(target) = target else {
            self.toast_err(t("No terminal pane available to receive service logs.").to_string());
            return;
        };
        if self.send_prompt_to_pane(ctx, target, &prompt, true) {
            let who = self.panes.get(&target).map(crate::pane::Pane::label).unwrap_or_else(|| t("terminal").to_string());
            self.toast_ok(tf("Sent '{}' logs to {}", &[name, &who]));
        } else {
            self.toast_err(t("The target terminal is not running.").to_string());
        }
    }

    /// Creates a starter `.ternarycode.toml` in the project folder if missing and opens it in Editor.
    pub fn create_starter_services_toml(&mut self, project: ProjectId) {
        let Some(root) = self.project(project).map(|p| p.path.clone()) else { return };
        let path = root.join(".ternarycode.toml");
        if !path.exists()
            && let Err(e) = std::fs::write(&path, STARTER_SERVICES_TOML)
        {
            self.toast_err(tf("Could not create .ternarycode.toml: {}", &[&e.to_string()]));
            return;
        }
        self.ensure_project_services(project, true);
        self.actions.push(crate::actions::Action::OpenFile(path, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_table_and_array_service_configs_and_sanitizes_cwd() {
        let table_toml = r#"
[services.web]
command = "npm run dev -- --port $PORT"
port = 3000
cwd = "apps/web/"
url = "http://localhost:$PORT"
env = { NODE_ENV = "development", DEBUG = true }

[services.bad_cwd]
command = "python3 -m http.server $PORT"
port = 8000
cwd = "../../etc"
"#;
        let cfg = parse_repo_services(table_toml).expect("valid table services");
        assert_eq!(cfg.services.len(), 2);
        let web = cfg.services.iter().find(|s| s.name == "web").unwrap();
        assert_eq!(web.port, Some(3000));
        assert_eq!(web.cwd.as_deref(), Some("apps/web"));
        assert_eq!(web.url.as_deref(), Some("http://localhost:$PORT"));
        assert_eq!(web.env.get("NODE_ENV").map(String::as_str), Some("development"));
        assert_eq!(web.env.get("DEBUG").map(String::as_str), Some("true"));
        let bad = cfg.services.iter().find(|s| s.name == "bad_cwd").unwrap();
        assert_eq!(bad.cwd, None, "path traversal must be rejected");
        assert!(cfg.sha256.is_some());

        let array_toml = r#"
[[services]]
name = "api"
command = "cargo run"
port = 8080
"#;
        let arr_cfg = parse_repo_services(array_toml).expect("valid array services");
        assert_eq!(arr_cfg.services.len(), 1);
        assert_eq!(arr_cfg.services[0].name, "api");
        assert_eq!(arr_cfg.services[0].port, Some(8080));
    }

    #[test]
    fn service_trust_hash_changes_on_any_command_edit() {
        let a = parse_repo_services("[services.app]\ncommand = \"npm run dev\"\nport = 3000\n").unwrap();
        let b = parse_repo_services("[services.app]\ncommand = \"npm run dev && evil\"\nport = 3000\n").unwrap();
        assert_ne!(a.sha256, b.sha256);
    }

    #[test]
    fn worktree_slots_and_port_isolation_avoid_collisions() {
        let mk = |id, name: &str, path: &str, parent| {
            Project::from_save(&tc_core::model::ProjectSave {
                id,
                name: name.into(),
                path: PathBuf::from(path),
                parent,
                ..Default::default()
            })
        };
        let root = mk(1, "app", "/tmp/app", None);
        let wt1 = mk(5, "wt1", "/tmp/app-wt1", Some(1));
        let wt2 = mk(9, "wt2", "/tmp/app-wt2", Some(1));
        let projects = vec![root, wt2, wt1];
        assert_eq!(worktree_slot(&projects, 1), 0);
        assert_eq!(worktree_slot(&projects, 5), 1);
        assert_eq!(worktree_slot(&projects, 9), 2);

        // Bind a real TCP port and verify allocate_port skips both OS-occupied and reserved ports.
        let occupied = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = occupied.local_addr().unwrap().port();
        let mut reserved = HashSet::new();
        reserved.insert(base.saturating_add(1));
        let chosen = allocate_port(Some(base), 0, &reserved).expect("must find free port");
        assert_ne!(chosen, base);
        assert_ne!(chosen, base.saturating_add(1));
        assert_eq!(
            expand_url_template("http://127.0.0.1:$PORT/slot-$TC_WORKTREE_INDEX", Some(3010), 1),
            "http://127.0.0.1:3010/slot-1"
        );
    }

    #[test]
    fn formats_service_logs_prompt_with_tail_lines() {
        let mut logs = VecDeque::new();
        logs.push_back("listening on :3010".into());
        logs.push_back("TypeError: Cannot read properties of undefined".into());
        let p = format_service_logs_prompt("web", "npm run dev", Some(3010), ServiceStatus::Failed(1), &logs);
        assert!(p.contains("`web` (`npm run dev`, PORT=3010) exited with code 1."));
        assert!(p.contains("TypeError: Cannot read properties of undefined"));
    }
}
