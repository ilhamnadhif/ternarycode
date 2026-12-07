//! Cross-platform non-blocking NDJSON line subprocess transport.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

const MAX_STDERR_TAIL: usize = 8192;

/// Cached login-shell `PATH` probed once on Unix (or seeded from `tc-lsp`'s background probe).
static SEEDED_USER_PATH: OnceLock<OsString> = OnceLock::new();
#[cfg(unix)]
static LOGIN_SHELL_PATH: OnceLock<Option<OsString>> = OnceLock::new();

/// Seeds the user's login-shell `PATH` (e.g. from `tc_lsp::servers::user_path()`) so `tc-chat`
/// avoids probing the login shell a second time.
pub fn seed_user_path(path: impl Into<OsString>) {
    let p = path.into();
    if !p.is_empty() {
        let _ = SEEDED_USER_PATH.set(p);
    }
}

/// Returns the user's augmented `PATH` merging:
/// 1. Non-system overrides from `caller_path` (e.g. preset `PATH` additions, app bundle bin, test dirs),
/// 2. The user's interactive login shell `PATH` (crucial for macOS `.app` bundles launched from Finder/Dock),
/// 3. The current process `PATH`,
/// 4. Standard CLI installation directories (`~/.local/bin`, `/opt/homebrew/bin`, `~/.cargo/bin`, etc.),
/// 5. Remaining system entries from `caller_path` (`/usr/bin`, `/bin`, ...).
pub fn merge_user_path(caller_path: Option<&str>) -> String {
    let mut caller_priority: Vec<PathBuf> = Vec::new();
    let mut caller_system: Vec<PathBuf> = Vec::new();
    if let Some(raw) = caller_path {
        for dir in std::env::split_paths(OsStr::new(raw)) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            if is_bare_system_dir(&dir) {
                caller_system.push(dir);
            } else {
                caller_priority.push(dir);
            }
        }
    }

    let mut dirs: Vec<PathBuf> = Vec::new();
    dirs.extend(caller_priority);

    if let Some(seeded) = SEEDED_USER_PATH.get() {
        dirs.extend(std::env::split_paths(seeded));
    } else if let Some(shell_path) = cached_login_shell_path() {
        dirs.extend(std::env::split_paths(&shell_path));
    }

    if let Some(proc_path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&proc_path));
    }

    dirs.extend(standard_tool_dirs());
    dirs.extend(caller_system);

    let mut seen: HashSet<String> = HashSet::new();
    dirs.retain(|d| {
        if d.as_os_str().is_empty() {
            return false;
        }
        let s = d.to_string_lossy();
        let key = if cfg!(windows) {
            s.trim_end_matches(['\\', '/']).to_ascii_lowercase()
        } else {
            let trimmed = s.trim_end_matches('/');
            if trimmed.is_empty() {
                "/".to_string()
            } else {
                trimmed.to_string()
            }
        };
        seen.insert(key)
    });

    std::env::join_paths(dirs)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| caller_path.unwrap_or_default().to_string())
}

fn is_bare_system_dir(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        matches!(
            dir.to_str(),
            Some("/usr/bin" | "/bin" | "/usr/sbin" | "/sbin")
        )
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        false
    }
}

fn cached_login_shell_path() -> Option<OsString> {
    #[cfg(unix)]
    {
        LOGIN_SHELL_PATH.get_or_init(probe_login_shell_path).clone()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(unix)]
fn probe_login_shell_path() -> Option<OsString> {
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::time::Duration;

    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".to_string()
            } else {
                "/bin/sh".to_string()
            }
        });
    let is_fish = Path::new(&shell)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "fish");
    let script = if is_fish {
        "printf '\\n__TC_PATH__%s__TC_END__\\n' (string join : -- $PATH)"
    } else {
        "printf '\\n__TC_PATH__%s__TC_END__\\n' \"$PATH\""
    };
    let mut child = std::process::Command::new(&shell)
        .args(["-ilc", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    const START_MARK: &[u8] = b"__TC_PATH__";
    const END_MARK: &[u8] = b"__TC_END__";
    const MAX_OUT: usize = 256 * 1024;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 {
                break;
            }
            let prev = out.len();
            let take = n.min(MAX_OUT.saturating_sub(prev));
            out.extend_from_slice(&buf[..take]);
            let scan_from = prev.saturating_sub(END_MARK.len());
            if out[scan_from..]
                .windows(END_MARK.len())
                .any(|w| w == END_MARK)
                || out.len() >= MAX_OUT
            {
                break;
            }
        }
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(Duration::from_secs(4));
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let _ = child.wait();
    let out = out.ok()?;
    let start = out.windows(START_MARK.len()).position(|w| w == START_MARK)? + START_MARK.len();
    let end = out[start..]
        .windows(END_MARK.len())
        .position(|w| w == END_MARK)?
        + start;
    let bytes = out[start..end].to_vec();
    if bytes.is_empty() {
        return None;
    }
    Some(OsString::from_vec(bytes))
}

fn standard_tool_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|h| !h.as_os_str().is_empty() && h.is_absolute());

    if let Some(home) = &home {
        for rel in [
            ".local/bin",
            ".opencode/bin",
            ".antigravity/bin",
            ".claude/local/bin",
            ".cargo/bin",
            ".bun/bin",
            ".deno/bin",
            ".volta/bin",
            ".mise/shims",
            ".local/share/mise/shims",
            ".asdf/shims",
            ".npm-global/bin",
            ".nvm/current/bin",
            "go/bin",
            "bin",
        ] {
            dirs.push(home.join(rel));
        }
        // If nvm is installed without a `current` symlink, include the newest installed Node bin.
        let nvm_versions = home.join(".nvm/versions/node");
        if let Ok(entries) = std::fs::read_dir(&nvm_versions) {
            let mut versions: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin"))
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            if let Some(newest) = versions.pop() {
                dirs.push(newest);
            }
        }
    }

    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            dirs.push(base.join("Programs"));
            dirs.push(base.join("Volta/bin"));
            dirs.push(base.join("pnpm"));
        }
    } else {
        for extra in [
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/usr/local/sbin",
            "/usr/local/go/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ] {
            dirs.push(PathBuf::from(extra));
        }
    }
    dirs
}

/// Builds a blocking `std::process::Command` with user-PATH binary resolution, augmented `PATH`,
/// Windows `.cmd`/`.bat` shim support, and `CREATE_NO_WINDOW`.
pub fn std_command(program: &str, args: &[&str], env_path: Option<&str>) -> std::process::Command {
    let merged_path = merge_user_path(env_path);
    let resolved = resolve_executable(program, Some(&merged_path));
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let is_batch = resolved
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        let mut c = if is_batch {
            let mut batch = std::process::Command::new("cmd.exe");
            batch.arg("/C").arg(&resolved).args(args);
            batch
        } else {
            let mut direct = std::process::Command::new(&resolved);
            direct.args(args);
            direct
        };
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut direct = std::process::Command::new(&resolved);
        direct.args(args);
        direct
    };
    cmd.env("PATH", &merged_path);
    cmd
}

/// A running NDJSON subprocess with async line writer and bounded stderr capture.
pub struct NdjsonProcess {
    pub stdin_tx: mpsc::UnboundedSender<String>,
    pub stdout_rx: mpsc::UnboundedReceiver<String>,
    pub stderr_tail: Arc<Mutex<String>>,
    pub child: Child,
}

impl NdjsonProcess {
    /// Spawns `program` with `args` in `cwd`, inheriting `env` and removing `unset_env`.
    /// Augments `PATH` with the user's login shell & standard tool dirs (so macOS `.app` bundles
    /// launched from Finder/Dock always find `agy`, `claude`, `codex`, `opencode`, `gemini`, `node`, etc.).
    /// On Windows, resolves `.exe`/`.cmd`/`.bat` shims via `PATH` and hides the console window.
    pub async fn spawn(
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &BTreeMap<String, String>,
        unset_env: &[String],
    ) -> std::io::Result<Self> {
        let caller_path = env.get("PATH").cloned();
        let merged_path = if user_path_is_cached() {
            merge_user_path(caller_path.as_deref())
        } else {
            tokio::task::spawn_blocking(move || merge_user_path(caller_path.as_deref()))
                .await
                .unwrap_or_else(|_| std::env::var("PATH").unwrap_or_default())
        };
        let resolved = resolve_executable(program, Some(&merged_path));

        let mut cmd = build_command(&resolved, args);
        cmd.current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        for key in unset_env {
            cmd.env_remove(key);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        // Always propagate the augmented user PATH so agent CLIs (`#!/usr/bin/env node`) and tools
        // they invoke (`git`, `cargo`, `python3`, `gh`) resolve reliably even from GUI launches.
        if !merged_path.is_empty() {
            cmd.env("PATH", &merged_path);
        }

        let mut child = cmd.spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("child stdin not piped"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("child stdout not piped"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("child stderr not piped"))?;

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(mut line) = stdin_rx.recv().await {
                if !line.ends_with('\n') {
                    line.push('\n');
                }
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        let (stdout_tx, stdout_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut reader = BufReader::with_capacity(64 * 1024, stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end_matches(['\r', '\n']);
                        if !trimmed.is_empty() && stdout_tx.send(trimmed.to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let tail_clone = Arc::clone(&stderr_tail);
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]);
                        if let Ok(mut guard) = tail_clone.lock() {
                            guard.push_str(&chunk);
                            if guard.len() > MAX_STDERR_TAIL {
                                let mut cut = guard.len() - MAX_STDERR_TAIL;
                                while cut < guard.len() && !guard.is_char_boundary(cut) {
                                    cut += 1;
                                }
                                guard.drain(..cut);
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            stdin_tx,
            stdout_rx,
            stderr_tail,
            child,
        })
    }

    pub fn send_json(&self, value: &serde_json::Value) -> bool {
        serde_json::to_string(value)
            .ok()
            .is_some_and(|line| self.stdin_tx.send(line).is_ok())
    }

    pub fn stderr_snapshot(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|g| g.trim().to_string())
            .unwrap_or_default()
    }
}

/// Resolves an executable against `PATH`, preferring native binaries and handling Windows `.cmd`/`.exe`.
pub fn resolve_executable(program: &str, path_env: Option<&str>) -> PathBuf {
    let p = Path::new(program);
    if p.is_absolute() || program.contains('/') || program.contains('\\') {
        return p.to_path_buf();
    }
    let Some(path_str) = path_env else {
        return p.to_path_buf();
    };
    #[cfg(windows)]
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into())
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();

    for dir in std::env::split_paths(&OsString::from(path_str)) {
        #[cfg(windows)]
        {
            let direct = dir.join(program);
            if direct.is_file() {
                return direct;
            }
            for ext in &exts {
                let candidate = dir.join(format!("{program}{ext}"));
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        #[cfg(not(windows))]
        {
            let candidate = dir.join(program);
            if is_executable_file(&candidate) {
                return candidate;
            }
        }
    }
    p.to_path_buf()
}

fn user_path_is_cached() -> bool {
    if SEEDED_USER_PATH.get().is_some() {
        return true;
    }
    #[cfg(unix)]
    {
        LOGIN_SHELL_PATH.get().is_some()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(not(windows))]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn build_command(resolved: &Path, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        let is_batch = resolved
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        if is_batch {
            let mut cmd = Command::new("cmd.exe");
            cmd.arg("/C").arg(resolved).args(args);
            return cmd;
        }
    }
    let mut cmd = Command::new(resolved);
    cmd.args(args);
    cmd
}

/// Splits a preset command string into `(program, extra_args)`, supporting simple single/double quotes.
pub fn split_command_line(command: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    let mut it = parts.into_iter();
    let program = it.next()?;
    Some((program, it.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_command_lines_with_quotes() {
        let (p, args) = split_command_line(r#"claude --model "claude-opus-4-6" --verbose"#).unwrap();
        assert_eq!(p, "claude");
        assert_eq!(args, vec!["--model", "claude-opus-4-6", "--verbose"]);
        assert!(split_command_line("   ").is_none());
    }

    #[test]
    fn merge_user_path_augments_minimal_gui_path_and_preserves_custom_priority() {
        #[cfg(unix)]
        {
            let merged = merge_user_path(Some("/usr/bin:/bin:/custom/override/bin:/usr/sbin"));
            let dirs: Vec<PathBuf> = std::env::split_paths(OsStr::new(&merged)).collect();
            let custom_ix = dirs
                .iter()
                .position(|d| d == Path::new("/custom/override/bin"))
                .expect("custom caller dir preserved");
            let hb_ix = dirs
                .iter()
                .position(|d| d == Path::new("/opt/homebrew/bin"))
                .expect("homebrew bin included");
            let usr_bin_ix = dirs
                .iter()
                .position(|d| d == Path::new("/usr/bin"))
                .expect("/usr/bin retained");
            assert_eq!(custom_ix, 0, "custom caller override must stay first");
            assert!(
                hb_ix < usr_bin_ix || dirs.iter().any(|d| d.ends_with(".local/bin")),
                "user/homebrew dirs should appear in augmented PATH"
            );
            if let Some(home) = std::env::var_os("HOME") {
                let local_bin = PathBuf::from(home).join(".local/bin");
                assert!(dirs.contains(&local_bin), "~/.local/bin must be present");
            }
        }
        #[cfg(windows)]
        {
            let merged = merge_user_path(Some(r"C:\CustomTools;C:\Windows\System32"));
            let dirs: Vec<PathBuf> = std::env::split_paths(OsStr::new(&merged)).collect();
            assert_eq!(dirs[0], PathBuf::from(r"C:\CustomTools"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_executable_skips_non_executable_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let non_exec = dir_a.path().join("my-agent");
        let exec = dir_b.path().join("my-agent");
        std::fs::write(&non_exec, "#!/bin/sh\necho no\n").unwrap();
        std::fs::write(&exec, "#!/bin/sh\necho yes\n").unwrap();
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path_str = format!("{}:{}", dir_a.path().display(), dir_b.path().display());
        assert_eq!(resolve_executable("my-agent", Some(&path_str)), exec);
    }
}
