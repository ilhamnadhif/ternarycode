//! Cross-platform non-blocking NDJSON line subprocess transport.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

const MAX_STDERR_TAIL: usize = 8192;

/// A running NDJSON subprocess with async line writer and bounded stderr capture.
pub struct NdjsonProcess {
    pub stdin_tx: mpsc::UnboundedSender<String>,
    pub stdout_rx: mpsc::UnboundedReceiver<String>,
    pub stderr_tail: Arc<Mutex<String>>,
    pub child: Child,
}

impl NdjsonProcess {
    /// Spawns `program` with `args` in `cwd`, inheriting `env` and removing `unset_env`.
    /// On Windows, resolves `.exe`/`.cmd`/`.bat` shims via `PATH` and hides the console window.
    pub fn spawn(
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &BTreeMap<String, String>,
        unset_env: &[String],
    ) -> std::io::Result<Self> {
        let path_env = env
            .get("PATH")
            .cloned()
            .or_else(|| std::env::var("PATH").ok());
        let resolved = resolve_executable(program, path_env.as_deref());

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
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    p.to_path_buf()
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
}
