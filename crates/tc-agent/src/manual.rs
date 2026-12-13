//! Manual invocations in interactive shells use the same pane-local MCP bridge as Run Agent.
//! Pass argv directly: a prompt is never reparsed as shell input.

use std::process::Command;

use tc_core::agent::AgentKind;
use tc_core::model::{Integration, Settings};

use crate::integrate::{self, ENV_CLAUDE_INSTALLED_SETTINGS, ENV_CLAUDE_MCP, ENV_CLAUDE_SETTINGS,
    ENV_CODEX_GUIDE, ENV_CODEX_HOOKS, ENV_CODEX_MCP, ENV_CODEX_NOTIFY};

pub fn modes(settings: &Settings) -> Vec<(String, String)> {
    [AgentKind::Claude, AgentKind::Codex, AgentKind::Devin].into_iter().map(|agent| {
        let mode = match settings.integration(agent) {
            Integration::Off => "off",
            Integration::Installed => "installed",
            Integration::PerLaunch => "launch",
        };
        (format!("TC_MANUAL_{}", agent.slug().to_ascii_uppercase()), mode.into())
    }).collect()
}

fn flags(agent: AgentKind, args: &[String], mode: &str, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut flags = Vec::new();
    let first = args.first().map(String::as_str).unwrap_or("");
    if mode == "off" || matches!(first, "-h" | "--help" | "-V" | "--version" | "help" | "mcp" | "auth" |
        "login" | "logout" | "update" | "doctor" | "completion" | "setup" | "install" | "plugin" | "plugins" | "list" | "models") {
        return flags;
    }
    let installed = mode == "installed";
    match agent {
        AgentKind::Claude if !args.iter().any(|s| matches!(s.split('=').next(), Some("--mcp-config" | "--strict-mcp-config" | "--bare" | "--settings"))) => {
            let settings = if installed { ENV_CLAUDE_INSTALLED_SETTINGS } else { ENV_CLAUDE_SETTINGS };
            if let (Some(mcp), Some(file)) = (env(ENV_CLAUDE_MCP), env(settings)) {
                flags.extend(["--mcp-config".into(), mcp, "--settings".into(), file]);
            }
        }
        AgentKind::Codex if !args.iter().any(|s| s.starts_with("mcp_servers.ternarycode") || s.starts_with("developer_instructions=")) => {
            let mut override_key = |key| {
                if let Some(value) = env(key) {
                    flags.extend(["-c".into(), value]);
                }
            };
            if !installed {
                let config = std::env::var_os("CODEX_HOME").map(std::path::PathBuf::from)
                    .or_else(|| std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                        .map(|home| std::path::PathBuf::from(home).join(".codex")))
                    .and_then(|d| std::fs::read_to_string(d.join("config.toml")).ok()).unwrap_or_default();
                if !integrate::codex_has_own_hooks(&config) && !args.iter().any(|s| s.starts_with("hooks=")) {
                    override_key(ENV_CODEX_HOOKS);
                }
                if !integrate::codex_has_own_notify(&config) && !args.iter().any(|s| s.starts_with("notify=")) {
                    override_key(ENV_CODEX_NOTIFY);
                }
                override_key(ENV_CODEX_MCP);
            }
            override_key(ENV_CODEX_GUIDE);
        }
        AgentKind::Devin if !args.iter().any(|s| s.starts_with("--process-model") || s == "--cloud") => {
            flags.extend(["--process-model".into(), "in-process".into()]);
        }
        _ => {}
    }
    flags
}

pub fn run(argv: &[String]) -> i32 {
    let Some((name, args)) = argv.split_first() else { return 2 };
    let Some(agent @ (AgentKind::Claude | AgentKind::Codex | AgentKind::Devin)) = AgentKind::from_slug(name) else { return 2 };
    let mode = std::env::var(format!("TC_MANUAL_{}", name.to_ascii_uppercase())).unwrap_or_default();
    let mut cmd = Command::new(name);
    if crate::mcp::pane_from_env(None).is_some() {
        cmd.args(flags(agent, args, &mode, |k| std::env::var(k).ok()));
    }
    cmd.args(args);
    #[cfg(unix)]
    let error = {
        use std::os::unix::process::CommandExt;
        cmd.exec()
    };
    #[cfg(not(unix))]
    let error = match cmd.status() {
        Ok(status) => return status.code().unwrap_or(1),
        Err(err) => err,
    };
    eprintln!("{name}: {error}");
    127
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_launch_keeps_management_and_already_integrated_argv_intact() {
        let env = |k: &str| Some(format!("path with spaces/{k}"));
        for (agent, arg) in [(AgentKind::Claude, "--mcp-config"), (AgentKind::Claude, "--settings=personal.json"),
                             (AgentKind::Codex, "mcp_servers.ternarycode={}"),
                             (AgentKind::Devin, "--process-model"), (AgentKind::Codex, "login")] {
            assert!(flags(agent, &[arg.into()], "launch", env).is_empty());
        }
        assert!(flags(AgentKind::Claude, &[], "off", env).is_empty());
        assert_eq!(flags(AgentKind::Claude, &[], "launch", env), [
            "--mcp-config", "path with spaces/TC_CLAUDE_MCP", "--settings", "path with spaces/TC_CLAUDE_SETTINGS",
        ]);
        assert_eq!(flags(AgentKind::Codex, &["resume".into()], "installed", env), ["-c", "path with spaces/TC_CODEX_GUIDE"]);
        assert_eq!(flags(AgentKind::Devin, &[], "launch", env), ["--process-model", "in-process"]);
    }
}
