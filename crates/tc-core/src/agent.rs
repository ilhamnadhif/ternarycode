//! AI coding agents: which ones TernaryCode knows, their presets, and recognising one from the
//! foreground process of a pane.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Claude,
    Codex,
    #[serde(alias = "opencode")]
    OpenCode,
    Gemini,
    Antigravity,
    Devin,
    Copilot,
    /// A program the user marked as an agent in a custom preset.
    Custom,
}

impl AgentKind {
    pub const ALL: [AgentKind; 8] = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::Gemini,
        AgentKind::Antigravity,
        AgentKind::Devin,
        AgentKind::Copilot,
        AgentKind::Custom,
    ];

    /// Two letters for it (a page's tab in the Browser panel).
    pub fn mark(self) -> &'static str {
        match self {
            AgentKind::Claude => "CC",
            AgentKind::Codex => "Cx",
            AgentKind::OpenCode => "OC",
            AgentKind::Gemini => "Gm",
            AgentKind::Antigravity => "AG",
            AgentKind::Devin => "Dv",
            AgentKind::Copilot => "CP",
            AgentKind::Custom => "AI",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Gemini => "Gemini CLI",
            AgentKind::Antigravity => "Antigravity CLI",
            AgentKind::Devin => "Devin CLI",
            AgentKind::Copilot => "GitHub Copilot",
            AgentKind::Custom => "Agent",
        }
    }

    /// The name used on the command line of `ternarycode hook <agent> <event>`.
    pub fn slug(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
            AgentKind::Gemini => "gemini",
            AgentKind::Antigravity => "antigravity",
            AgentKind::Devin => "devin",
            AgentKind::Copilot => "copilot",
            AgentKind::Custom => "custom",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.slug() == s)
    }
}

/// A way to start an agent (or any program) in a new pane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub agent: Option<AgentKind>,
    /// Typed into the pane's shell, as the user would.
    pub command: String,
    /// Typed by the Resume button after a restart (`claude --continue`); none: the command.
    #[serde(default)]
    pub resume: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Ships with the app (it can be edited but not deleted).
    #[serde(default)]
    pub builtin: bool,
}

/// Presets every installation starts with. Resume commands were checked against the installed
/// CLIs on 9 Nov 2026 (Claude Code 2.1.319, Codex 0.162.1, OpenCode 1.19.5) and Antigravity CLI's
/// documentation on 17 Nov 2026 (`agy --continue`; Gemini CLI, which it replaced, is no longer
/// one of them).
pub fn builtin_presets() -> Vec<Preset> {
    let p = |id: &str, name: &str, agent, command: &str, resume: &str| Preset {
        id: id.into(),
        name: name.into(),
        agent: Some(agent),
        command: command.into(),
        resume: Some(resume.into()),
        env: BTreeMap::new(),
        builtin: true,
    };
    vec![
        p(
            "claude",
            "Claude Code",
            AgentKind::Claude,
            "claude",
            "claude --continue",
        ),
        p(
            "codex",
            "Codex",
            AgentKind::Codex,
            "codex",
            "codex resume --last",
        ),
        p(
            "opencode",
            "OpenCode",
            AgentKind::OpenCode,
            "opencode",
            "opencode --continue",
        ),
        p(
            "antigravity",
            "Antigravity CLI",
            AgentKind::Antigravity,
            "agy",
            "agy --continue",
        ),
        p("copilot", "GitHub Copilot", AgentKind::Copilot, "copilot", "copilot --continue"),
        p("devin", "Devin CLI", AgentKind::Devin, "devin", "devin --continue"),
    ]
}

/// How to install an agent's program, typed in a pane of this system (from each agent's own
/// install instructions, November 2026). None: no usual way. On Windows npm is called as
/// `npm.cmd`: Windows PowerShell's default execution policy refuses `npm.ps1`.
pub fn install_command(agent: AgentKind) -> Option<&'static str> {
    let windows = cfg!(windows);
    Some(match agent {
        AgentKind::Claude if windows => "irm https://claude.ai/install.ps1 | iex",
        AgentKind::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
        AgentKind::Codex if windows => "npm.cmd install -g @openai/codex",
        AgentKind::Codex => "npm install -g @openai/codex",
        AgentKind::Gemini if windows => "npm.cmd install -g @google/gemini-cli",
        AgentKind::Gemini => "npm install -g @google/gemini-cli",
        AgentKind::OpenCode if windows => "npm.cmd install -g opencode-ai",
        AgentKind::OpenCode => "npm install -g opencode-ai",
        AgentKind::Antigravity if windows => "irm https://antigravity.google/cli/install.ps1 | iex",
        AgentKind::Antigravity => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        AgentKind::Copilot if windows => "npm.cmd install -g @github/copilot",
        AgentKind::Copilot => "npm install -g @github/copilot",
        AgentKind::Devin if windows => "irm https://cli.devin.ai/install.ps1 | iex",
        AgentKind::Devin => "curl -fsSL https://cli.devin.ai/install.sh | bash",
        AgentKind::Custom => return None,
    })
}

/// Whether an install command runs npm (it comes with Node.js).
pub fn needs_npm(command: &str) -> bool {
    command.starts_with("npm ") || command.starts_with("npm.cmd ")
}

/// How to install Node.js from a terminal, where there is a usual way (`brew`: Homebrew is
/// there).
pub fn node_install_command(brew: bool) -> Option<&'static str> {
    if cfg!(windows) {
        Some("winget install OpenJS.NodeJS.LTS")
    } else if cfg!(target_os = "macos") && brew {
        Some("brew install node")
    } else {
        None
    }
}

/// The program a preset's command starts: its first word.
pub fn command_program(command: &str) -> Option<&str> {
    // Installation checks must resolve the same quoted path as the chat driver.
    if let Some(rest) = command.trim_start().strip_prefix(['"', '\'']) {
        let quote = command.trim_start().chars().next()?;
        return rest.split(quote).next().filter(|program| !program.is_empty());
    }
    command.split_whitespace().next()
}

/// npm places a Unix shell script beside the Windows launcher. Never select the bare
/// script as a Win32 executable. Keep directory priority and the user's PATHEXT order.
#[cfg(windows)]
pub fn windows_agent_path(program: &str, path: &str) -> Option<std::path::PathBuf> {
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
    let extensions: Vec<_> = extensions.split(';')
        .map(str::to_ascii_lowercase)
        .filter(|e| matches!(e.as_str(), ".exe" | ".cmd" | ".bat" | ".com"))
        .collect();
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let direct = dir.join(program);
        if direct.extension().is_some() && direct.is_file() {
            return Some(direct);
        }
        for ext in &extensions {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// A preset's command as its program and its arguments, single and double quotes keeping a
/// word with spaces together (`"/opt/my tools/agy" --flag`). None for an empty command.
pub fn split_command_line(command: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in command.chars() {
        if !c.is_whitespace() || quote.is_some() {
            started = true;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if started {
                    started = false;
                    parts.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if started {
        parts.push(cur);
    }
    let mut it = parts.into_iter();
    let program = it.next()?;
    Some((program, it.collect()))
}

/// The file name in a path, also a Windows one, without `.exe`.
fn basename(s: &str) -> &str {
    let name = s.rsplit(['/', '\\']).next().unwrap_or(s);
    match name.len().checked_sub(4) {
        Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe") => &name[..i],
        _ => name,
    }
}

/// Which agent a process is, from its argument vector and executable path. Some agents run as
/// `node`/`bun` scripts, so the script path is looked at too; Claude Code's native build runs
/// from `…/claude/versions/<version>`.
pub fn recognize(argv: &[String], exe: Option<&str>) -> Option<AgentKind> {
    let by_name = |name: &str| -> Option<AgentKind> {
        match name.to_ascii_lowercase().as_str() {
            "claude" => Some(AgentKind::Claude),
            "codex"
            | "codex-aarch64-apple-darwin"
            | "codex-x86_64-apple-darwin"
            | "codex-x86_64-pc-windows-msvc"
            | "codex-aarch64-pc-windows-msvc"
            | "codex-x86_64-unknown-linux-gnu"
            | "codex-x86_64-unknown-linux-musl"
            | "codex-aarch64-unknown-linux-gnu"
            | "codex-aarch64-unknown-linux-musl" => {
                Some(AgentKind::Codex)
            }
            "opencode" => Some(AgentKind::OpenCode),
            "gemini" => Some(AgentKind::Gemini),
            "agy" | "antigravity" => Some(AgentKind::Antigravity),
            "copilot" => Some(AgentKind::Copilot),
            "devin" | "devin-cli" => Some(AgentKind::Devin),
            _ => None,
        }
    };
    let by_path = |path: &str| -> Option<AgentKind> {
        let path = path.replace('\\', "/");
        if path.contains("/devin/cli/_versions/") && path.ends_with("/bin/devin") {
            Some(AgentKind::Devin)
        } else if path.contains("/@anthropic-ai/claude-code/") || path.contains("/claude/versions/") {
            Some(AgentKind::Claude)
        } else if path.contains("/@openai/codex/") {
            Some(AgentKind::Codex)
        } else if path.contains("/@google/gemini-cli/") {
            Some(AgentKind::Gemini)
        } else if path.contains("/opencode-ai/") || path.contains("/node_modules/opencode/") || path.contains("/opencode/bin/") {
            Some(AgentKind::OpenCode)
        } else {
            None
        }
    };
    let first = argv.first().map(|s| basename(s.trim_start_matches('-')));
    if let Some(a) = first.and_then(by_name) {
        return Some(a);
    }
    if let Some(a) = exe.and_then(|e| by_name(basename(e)).or_else(|| by_path(e))) {
        return Some(a);
    }
    // Interpreters: the script is the first argument that is not an option.
    if let Some(f) = first {
        match f.to_ascii_lowercase().as_str() {
            "node" | "bun" | "deno" | "nodejs" => {
                // The next word after the script is user input, not another executable.
                if let Some(arg) = argv.iter().skip(1).find(|a| !a.starts_with('-'))
                    && let Some(a) = by_name(basename(arg)).or_else(|| by_path(arg))
                {
                    return Some(a);
                }
            }
            // POSIX shell wrapper scripts (`#!/bin/sh`, Homebrew/mise/asdf shims): inspect ONLY the
            // script path argument, never `-c` inline command strings or arguments passed to a
            // non-agent script.
            "sh" | "bash" | "zsh" | "dash" => {
                let mut expect_script = false;
                for arg in argv.iter().skip(1) {
                    if !expect_script && arg == "--" {
                        expect_script = true;
                        continue;
                    }
                    if !expect_script && arg.starts_with('-') {
                        if arg == "-s" || arg.contains('c') {
                            break;
                        }
                        continue;
                    }
                    return by_name(basename(arg)).or_else(|| by_path(arg));
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[cfg(windows)]
    #[test]
    fn quoted_windows_presets_use_the_full_program_for_install_checks() {
        for command in [r#"  "C:\Program Files\Claude\claude.exe" --verbose"#,
                        r"'C:\Program Files\Claude\claude.exe' --verbose"] {
            let (program, _) = split_command_line(command).unwrap();
            assert_eq!(command_program(command), Some(program.as_str()));
        }
    }

    #[test]
    fn splits_command_lines_with_quotes() {
        let (p, args) = split_command_line(r#"claude --model "claude-opus-4-6" --verbose"#).unwrap();
        assert_eq!(p, "claude");
        assert_eq!(args, vec!["--model", "claude-opus-4-6", "--verbose"]);
        let (p, args) = split_command_line(r#""/opt/my tools/agy" --flag"#).unwrap();
        assert_eq!(p, "/opt/my tools/agy");
        assert_eq!(args, vec!["--flag"]);
        assert_eq!(command_program(r#""/opt/my tools/agy" --flag"#), Some(p.as_str()));
        let (_, args) = split_command_line(r#"tool --option "" next ''"#).unwrap();
        assert_eq!(args, ["--option", "", "next", ""]);
        assert!(split_command_line("   ").is_none());
    }

    #[test]
    fn recognizes_agents_however_they_are_installed() {
        assert_eq!(recognize(&v(&["devin", "--model", "sonnet"]), None), Some(AgentKind::Devin));
        assert_eq!(recognize(&v(&[r"C:\bin\devin.exe"]), None), Some(AgentKind::Devin));
        assert_eq!(recognize(&v(&["node", "unknown-cli.js", "claude"]), None), None);
        assert_eq!(recognize(&v(&["claude"]), None), Some(AgentKind::Claude));
        // Windows: native builds and npm installs run through node.exe.
        assert_eq!(
            recognize(&v(&[r"C:\Users\me\.local\bin\claude.exe"]), None),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            recognize(
                &v(&[
                    r"C:\Program Files\nodejs\node.exe",
                    r"C:\Users\me\AppData\Roaming\npm\node_modules\@openai\codex\bin\codex.js"
                ]),
                None
            ),
            Some(AgentKind::Codex)
        );
        // Native build: argv[0] "claude", executable under versions/.
        assert_eq!(
            recognize(
                &v(&["claude", "--continue"]),
                Some("/Users/me/.local/share/claude/versions/2.1.319")
            ),
            Some(AgentKind::Claude)
        );
        // npm install, run through node.
        assert_eq!(
            recognize(
                &v(&[
                    "node",
                    "/opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js"
                ]),
                Some("/opt/homebrew/bin/node")
            ),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            recognize(&v(&["/opt/homebrew/bin/codex", "resume"]), None),
            Some(AgentKind::Codex)
        );
        assert_eq!(
            recognize(
                &v(&["node", "--no-warnings", "/usr/lib/node_modules/@google/gemini-cli/dist/index.js"]),
                None
            ),
            Some(AgentKind::Gemini)
        );
        assert_eq!(recognize(&v(&["opencode"]), None), Some(AgentKind::OpenCode));
        // A login shell's argv[0] starts with '-'.
        assert_eq!(recognize(&v(&["-zsh"]), Some("/bin/zsh")), None);
        assert_eq!(recognize(&v(&["cargo", "build"]), None), None);
        assert_eq!(recognize(&v(&["node", "server.js"]), None), None);
    }

    #[test]
    fn slugs_round_trip_and_presets_are_complete() {
        for a in AgentKind::ALL {
            assert_eq!(AgentKind::from_slug(a.slug()), Some(a));
        }
        let presets = builtin_presets();
        assert_eq!(presets.len(), 6);
        assert!(presets.iter().all(|p| p.resume.is_some() && p.builtin));
    }

    /// Every built-in preset's agent can be installed from a terminal, and its command starts
    /// the program the install puts on the PATH.
    #[test]
    fn built_in_agents_say_how_to_install_them() {
        for p in builtin_presets() {
            let agent = p.agent.unwrap();
            let install = install_command(agent).unwrap();
            // Antigravity CLI's program is `agy`.
            let program = if agent == AgentKind::Antigravity { "agy" } else { agent.slug() };
            assert_eq!(command_program(&p.command), Some(program));
            assert_eq!(recognize(&[program.to_string()], None), Some(agent));
            assert_eq!(needs_npm(install), !matches!(agent, AgentKind::Claude | AgentKind::Antigravity | AgentKind::Devin), "{install}");
        }
        // Gemini CLI is no longer one of them (Antigravity CLI replaced it), but it is still
        // recognised when typed.
        assert!(builtin_presets().iter().all(|p| p.agent != Some(AgentKind::Gemini)));
        assert_eq!(install_command(AgentKind::Custom), None);
        assert_eq!(command_program("  codex -c x"), Some("codex"));
        assert_eq!(command_program(""), None);
    }

    #[test]
    fn recognizes_case_insensitive_linux_triples_and_avoids_opencode_false_positives() {
        assert_eq!(recognize(&["CLAUDE.EXE".into()], None), Some(AgentKind::Claude));
        assert_eq!(recognize(&["NODE.EXE".into(), "C:\\tools\\codex".into()], None), Some(AgentKind::Codex));
        assert_eq!(recognize(&["codex-x86_64-unknown-linux-gnu".into()], None), Some(AgentKind::Codex));
        assert_eq!(recognize(&["codex-aarch64-unknown-linux-musl".into()], None), Some(AgentKind::Codex));
        assert_eq!(recognize(&["node".into(), "/projects/opencode/server.js".into()], None), None);
        assert_eq!(recognize(&["node".into(), "/usr/lib/node_modules/opencode/bin/opencode".into()], None), Some(AgentKind::OpenCode));
    }

    #[test]
    fn recognizes_shell_wrapper_scripts_without_false_positives() {
        assert_eq!(
            recognize(&v(&["/bin/sh", "/usr/local/bin/agy", "--conversation", "conv-1"]), Some("/bin/sh")),
            Some(AgentKind::Antigravity)
        );
        assert_eq!(
            recognize(&v(&["bash", "-e", "/opt/shims/claude", "--continue"]), None),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            recognize(&v(&["/bin/sh", "--", "/tmp/bin/codex"]), None),
            Some(AgentKind::Codex)
        );
        // Never misclassify `-c` command strings or arguments to unrelated shell scripts.
        assert_eq!(recognize(&v(&["/bin/sh", "-c", "ls /tmp/claude"]), None), None);
        assert_eq!(recognize(&v(&["/bin/zsh", "-lc", "echo /opt/bin/agy"]), None), None);
        assert_eq!(recognize(&v(&["/bin/sh", "/tmp/deploy.sh", "claude"]), None), None);
        assert_eq!(recognize(&v(&["/bin/sh", "-s", "agy"]), None), None);
    }
}
