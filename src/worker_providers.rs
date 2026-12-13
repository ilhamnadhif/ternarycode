//! Resolve a provider name to a trusted executable, never to a command supplied by a model.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};
use tc_core::agent::{AgentKind, Preset, split_command_line};
use tc_core::ProjectId;

use crate::app::App;
use crate::model_catalog::Target;
use crate::{paths, profiles};

pub const COMMAND_CODE: &str = "command-code";
const COMMAND_NAMES: [&str; 3] = [COMMAND_CODE, "commandcode", if cfg!(windows) { "cmdc" } else { "cmd" }];

fn slug(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    if name.len() > 64 || !name.as_bytes().first()?.is_ascii_alphanumeric()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || name == "custom"
    { return None; }
    Some(match name.as_str() {
        "claude-code" | "cc" => "claude".into(),
        "agy" | "antigravity-cli" => "antigravity".into(),
        "open-code" => "opencode".into(),
        "devin-cli" => "devin".into(),
        "gemini-cli" => "gemini".into(),
        "commandcode" | "cmdc" | "cmd" => COMMAND_CODE.into(),
        _ => name,
    })
}

pub fn kind(name: &str) -> Option<AgentKind> {
    Some(AgentKind::from_slug(&slug(name)?).unwrap_or(AgentKind::Custom))
}

fn direct(p: &Preset) -> Option<String> {
    let (program, args) = split_command_line(&p.command)?;
    if !args.is_empty() || program.chars().any(char::is_control) { return None; }
    let path = Path::new(&program);
    (path.is_absolute() || slug(&program).is_some()).then_some(program)
}

pub fn executable(program: &str, path: &OsString) -> Option<PathBuf> {
    let exe = tc_lsp::servers::resolve(program, path).filter(|p| p.is_absolute())?;
    #[cfg(debug_assertions)]
    if let Some(root) = std::env::var_os("TERNARYCODE_AGENT_HOME") && !exe.starts_with(root) { return None; }
    Some(exe)
}

// An installed Node CLI can describe itself as a coding agent in its package metadata.
// Require the exact bin mapping, not just a similarly named executable somewhere on PATH.
fn installed_agent(name: &str, exe: &Path) -> bool {
    let Ok(real) = exe.canonicalize() else { return false };
    let Some(package) = real.ancestors().take(6).find(|p| p.parent().is_some_and(|d|
        d.ends_with("node_modules") || d.file_name().is_some_and(|s| s.to_string_lossy().starts_with('@'))
            && d.parent().is_some_and(|a| a.ends_with("node_modules")))) else { return false };
    let file = package.join("package.json");
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= 256 * 1024) { return false; }
    let Some(doc) = std::fs::read(file).ok().and_then(|s| serde_json::from_slice::<Value>(&s).ok()) else { return false };
    let Some(bin) = doc["bin"][name].as_str().or_else(|| doc["bin"].as_str().filter(|_| doc["name"] == name)) else { return false };
    let description = doc["description"].as_str().unwrap_or("").to_ascii_lowercase();
    ["coding agent", "coding assistant", "ai coding", "code assistant"].iter().any(|s| description.contains(s))
        && package.join(bin).canonicalize().is_ok_and(|p| p == real)
}

impl Target {
    pub fn provider_id(&self) -> &str {
        match self.preset.agent {
            Some(a) if a != AgentKind::Custom => a.slug(),
            _ => &self.preset.id,
        }
    }
}

impl App {
    pub(crate) fn worker_path(&self) -> Option<OsString> {
        #[cfg(debug_assertions)]
        if let Some(root) = std::env::var_os("TERNARYCODE_AGENT_HOME") {
            return Some(PathBuf::from(root).join("bin").into_os_string());
        }
        self.lsp.path_env.clone().or_else(|| std::env::var_os("PATH"))
    }

    pub(crate) fn worker_target(&self, name: &str, project: ProjectId, profile: Option<&str>) -> Result<Target, String> {
        let id = slug(name).ok_or("Use a provider ID from agent_providers, not a shell command.")?;
        if let Some(agent) = AgentKind::from_slug(&id) {
            return self.model_target(self.preset_for_agent(agent), Some(project), profile);
        }
        if profile.is_some() { return Err("External CLIs use their own login, not another provider's account.".into()); }
        let mut presets = self.presets().into_iter().filter(|p| p.agent == Some(AgentKind::Custom)
            && (slug(&p.id).as_ref() == Some(&id) || slug(&p.name).as_ref() == Some(&id)
                || direct(p).and_then(|s| slug(&s)).as_ref() == Some(&id)));
        let custom = presets.next();
        if presets.next().is_some() { return Err("Several presets match. Use a unique preset ID.".into()); }
        let path = self.worker_path().ok_or("CLI search path is not ready.")?;
        let (program, mut preset) = if let Some(p) = custom {
            let cmd = direct(&p).ok_or("Worker discovery requires a direct agent executable without shell arguments.")?;
            (cmd, p)
        } else {
            let command_code = id == COMMAND_CODE;
            let program = if command_code {
                // Never use Windows cmd.exe as an agent.
                COMMAND_NAMES
                    .into_iter().find(|s| executable(s, &path).is_some()).ok_or(
                        "Command Code is not installed or not on PATH. Requires Node.js 22+ and command-code. Do not install without permission.")?.to_string()
            } else { id.clone() };
            let exe = executable(&program, &path).ok_or_else(|| format!("{id} is not installed or not on PATH. Check the CLI name."))?;
            if !command_code && !installed_agent(&id, &exe) {
                return Err(format!("{id} is installed but is not a recognized coding CLI. Add a direct agent preset in Settings > Agents first."));
            }
            let preset = Preset { id: id.clone(), name: if command_code { "Command Code".into() } else { id },
                agent: Some(AgentKind::Custom), command: String::new(), resume: None, env: Default::default(), builtin: false };
            (program, preset)
        };
        let exe = executable(&program, &path).ok_or_else(|| format!("{} is not installed or not on PATH.", preset.name))?;
        let program = exe.to_str().filter(|s| !s.chars().any(char::is_control) && !s.contains('"')).ok_or("Unsupported executable path.")?;
        // Parsed by split_command_line for discovery, not passed to the shell.
        preset.command = format!("\"{program}\"");
        Ok(Target::external(preset))
    }

    pub(crate) fn provider_environment(&self, target: &Target) -> Value {
        let agent = target.preset.agent.unwrap_or(AgentKind::Custom);
        let profile = target.profile.as_ref();
        let roots = target.config_roots();
        let (config, models, updates) = match agent {
            AgentKind::Claude => (Some(roots.claude.join("settings.json")), "settings and aliases", "disabled"),
            AgentKind::Codex => (Some(roots.codex.join("config.toml")), "debug models", "disabled"),
            AgentKind::Antigravity => (Some(roots.antigravity.join("settings.json")), "models", "disabled"),
            AgentKind::Gemini => (Some(roots.gemini.join("settings.json")), "settings and aliases", "defaults only"),
            AgentKind::OpenCode => (None, "models --pure", "disabled"),
            AgentKind::Devin => (Some(tc_agent::integrate::devin_config_dir(&paths::home_dir()).join("config.json")), "models list --format json", "background"),
            AgentKind::Custom => (None, "inspect --help then list models", "probe required"),
        };
        let installed = self.worker_path().and_then(|path| {
            let (program, _) = split_command_line(&target.preset.command)?;
            Some(executable(&program, &path).is_some())
        });
        let isolated = profile.is_some_and(|p| !p.use_default_auth || profiles::has_custom_config_dir(p));
        let login = if agent == AgentKind::Antigravity { "shared device login" }
            else if isolated { "profile" } else { "CLI default" };
        let now = Instant::now();
        let accounts: Vec<_> = self.effective_profiles().into_iter().filter(|p| agent != AgentKind::Custom && p.enabled && p.agent == agent)
            .map(|p| {
                let rt = self.profiles_rt.get(&p.id);
                let active = agent != AgentKind::Antigravity || self.is_agy_profile_active(&p.id);
                let auth = match rt.filter(|_| active).map(|r| r.auth_status(&p)) {
                    Some(profiles::AuthStatus::ApiKey) => "configured",
                    Some(profiles::AuthStatus::SignedIn) => "signed_in",
                    Some(profiles::AuthStatus::NotSignedIn) => "not_signed_in",
                    _ => "unknown",
                };
                json!({"id":p.id,"selectable":active,"last_known_auth":auth,
                    "state":rt.map(|r| r.effective_state(now).slug()),
                    "retry_after_seconds":rt.and_then(|r| r.reset_at?.checked_duration_since(now)).map(|d| d.as_secs())})
            }).collect();
        json!({"provider":target.provider_id(),"name":target.preset.name,"installed":installed,
            "os":std::env::consts::OS,"architecture":std::env::consts::ARCH,"model_discovery":models,
            "selected_profile":profile.map(|p| &p.id),"profiles":accounts,"login_scope":login,"login_verified":false,
            "config_present":config.map(|p| p.is_file()),"preset_environment":!target.preset.env.is_empty(),
            "profile_environment":profile.is_some_and(|p| !p.extra_env.is_empty() || p.api_key.is_some()),
            "worker_full_access_requested":self.settings.worker_full_access,"worker_updates":updates,
            "browser_enabled":self.settings.browser_agents, "terminal_questions":matches!(agent, AgentKind::Claude | AgentKind::Antigravity),
            "integration":if agent == AgentKind::Custom { json!("terminal tools") } else { json!(self.settings.integration(agent)) }})
    }

    pub(crate) fn worker_providers(&self, project: ProjectId, args: &Value) -> Result<Value, String> {
        let mut names: Vec<String> = AgentKind::ALL.iter().filter(|a| **a != AgentKind::Custom).map(|a| a.slug().into()).collect();
        names.push(COMMAND_CODE.into());
        names.extend(self.presets().into_iter().filter(|p| p.agent == Some(AgentKind::Custom)).map(|p| p.id));
        if let Some(name) = args.get("provider") {
            names = vec![slug(name.as_str().ok_or("Expected a provider ID.")?).ok_or("Invalid provider ID.")?];
        }
        let providers: Vec<_> = names.into_iter().map(|id| {
            match self.worker_target(&id, project, None) {
                Ok(target) => self.provider_environment(&target),
                Err(reason) => {
                    let installed = self.worker_path().and_then(|path| {
                        if id == COMMAND_CODE { return Some(COMMAND_NAMES.iter().any(|s| executable(s, &path).is_some())); }
                        let preset = self.presets().into_iter().find(|p| p.id == id);
                        let program = match preset { Some(p) => direct(&p)?, None => id.clone() };
                        Some(executable(&program, &path).is_some())
                    });
                    json!({"provider":id,"installed":installed,"error":reason})
                }
            }
        }).collect();
        Ok(json!({"providers":providers,"next":"Call agent_models with the provider ID before launching. Installation does not prove login or model access."}))
    }
}
