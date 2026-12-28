//! Provider catalogs for Run Agent and terminal delegation. Only canonical IDs enter a command.

use std::ffi::OsString;
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde_json::{Value, json};
use tc_core::agent::{AgentKind, Preset, split_command_line};
use tc_core::model::AgentProfile;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;

use crate::app::App;
use crate::i18n::{t, tf};
use crate::{paths, platform, profiles};

const LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];
const CLAUDE_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub fn valid_id(s: &str) -> bool {
    s.len() <= 128 && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

pub fn valid_level(s: &str) -> bool {
    LEVELS.contains(&s)
}

fn key(s: &str) -> String {
    s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-").to_ascii_lowercase()
}

/// Only a recognized status line, never text from the conversation or a launch command.
pub fn agy_footer(screen: &str) -> Option<String> {
    let mut lines = screen.lines().rev().map(str::trim).filter(|s| !s.is_empty());
    let mut line = lines.next()?;
    if line.contains("shift+tab to cycle") { line = lines.next()?; }
    let mut fields = line.trim().rsplitn(3, " \u{b7} ");
    let effort = fields.next()?.trim().to_ascii_lowercase();
    let name = fields.next()?.trim();
    let mode = fields.next()?.split("   ").last()?.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "auto" | "plan" | "accept-edits" | "accept edits") || !valid_level(&effort)
        || !(name.starts_with("Gemini ") || name.starts_with("Claude "))
        || name.len() > 80 || name.chars().any(|c| !c.is_ascii_alphanumeric() && !" .-".contains(c))
    {
        return None;
    }
    Some(format!("{}-{effort}", key(name)))
}

/// Devin prints the model at the left of the last row, separated from shortcuts
/// by a wide gutter. Only compare labels with an unambiguous base-tier spelling.
pub fn devin_footer(screen: &str) -> Option<String> {
    let line = screen.lines().rev().find(|l| !l.trim().is_empty())?.trim();
    let (label, _) = line.split_once("    ")?;
    let label = label.strip_suffix(" \u{b7} bypass").unwrap_or(label);
    let name = label.strip_suffix(" Thinking").unwrap_or(label);
    if !["SWE-", "Claude ", "GPT-", "Gemini "].iter().any(|s| name.starts_with(s))
        || name.contains("Ultrafast") || name.contains("Priority") || name.contains("Fast")
        || name.chars().any(|c| !c.is_ascii_alphanumeric() && !" .-".contains(c))
    {
        return None;
    }
    let id = key(name);
    id.rsplit_once('-').is_some_and(|(_, level)| valid_level(level)).then_some(id)
}

/// CLI catalogs pack Agy's effort into the model ID. ACP exposes two fields.
pub(crate) fn chat_selection<'a>(agent: AgentKind, model: Option<&'a str>, effort: Option<&'a str>) -> (Option<&'a str>, Option<&'a str>) {
    if agent == AgentKind::Antigravity
        && let Some((base, level)) = model.and_then(|m| m.rsplit_once('-'))
        && valid_level(level)
    {
        return (Some(base), Some(level));
    }
    (model, effort)
}

pub fn tier_mismatch(expected: &str, actual: &str) -> bool {
    let expected = key(expected);
    let Some((base, level)) = expected.rsplit_once('-') else { return false };
    valid_level(level) && expected != actual
        && !(base == "gemini-4-hydrogen" && actual.strip_prefix("gemini-hydrogen-") == Some(level))
}

#[derive(Clone, Serialize)]
pub struct Model {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    /// None means the catalog does not declare tool support, not that tools are unavailable.
    pub tool_calls: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
}

impl Model {
    fn new(id: &str, label: Option<&str>) -> Self {
        let label = label.filter(|l| !l.is_empty() && l.len() <= 160 && !l.chars().any(char::is_control)).unwrap_or(id);
        Self { id: id.into(), label: label.into(), efforts: Vec::new(), tool_calls: None, aliases: Vec::new() }
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        [self.id.as_str(), self.label.as_str()].into_iter().chain(self.aliases.iter().map(String::as_str))
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = key(query);
        self.names().any(|name| {
            let name = key(name);
            query.split('-').all(|q| name.split('-').any(|s| s.starts_with(q)))
        })
    }
}

pub struct Catalog {
    pub models: Vec<Model>,
    pub source: &'static str,
    provider: AgentKind,
    pub external: Option<External>,
    cli: Option<Value>,
}

// Report only recognised command names and option spellings, never free-form help
// text, defaults, environment values or example commands from an external executable.
fn cli_capabilities(help: &str, program: &str) -> Value {
    const COMMANDS: &[&str] = &["agent", "auth", "config", "debug", "doctor", "help", "list", "login", "logout",
        "mcp", "models", "plugin", "plugins", "providers", "resume", "run", "session", "sessions", "skills", "tools"];
    const FLAGS: &[&str] = &["--agent", "--approval-mode", "--auto", "--config", "--continue", "--conversation",
        "--dangerously-bypass-approvals-and-sandbox", "--dangerously-skip-permissions", "--effort", "--list-models",
        "--mcp-config", "--model", "--no-auto-update", "--permission-mode", "--process-model", "--prompt",
        "--prompt-interactive", "--resume", "--sandbox", "--session", "--skip-trust", "--trust", "--variant", "--yolo"];
    let mut commands = Vec::new();
    let mut flags = Vec::new();
    for line in help.lines() {
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else { continue };
        let cmd = if first == program { words.next().unwrap_or_default() } else { first.trim_end_matches(',') };
        // A deeply indented continuation of an option description isn't a subcommand.
        if line.len() - line.trim_start().len() <= 8 && COMMANDS.contains(&cmd) && !commands.contains(&cmd) {
            commands.push(cmd);
        }
        if !first.starts_with('-') { continue; }
        for flag in line.split_whitespace().take_while(|s| s.starts_with('-')).map(|s| s.split([',', '=', '<', '[']).next().unwrap_or("")) {
            if FLAGS.contains(&flag) && !flags.contains(&flag) { flags.push(flag); }
        }
    }
    let mcp = commands.contains(&"mcp") || flags.contains(&"--mcp-config");
    json!({"source":"--help","commands":commands,"flags":flags,"mcp_advertised":mcp})
}

pub struct External {
    pub exe: std::path::PathBuf,
    pub no_update: bool,
    pub yolo: bool,
    pub trust: bool,
    pub prompt_flag: Option<&'static str>,
    pub version: Option<String>,
}

impl Catalog {
    pub fn list(&self, query: &str, profile: Option<&str>) -> Value {
        let mut models: Vec<_> = if let Some(model) = self.models.iter().find(|m| m.id == query.trim()) {
            vec![model]
        } else {
            self.models.iter().filter(|m| m.matches(query)).collect()
        };
        let matched = models.len();
        let missed = matched == 0 && !self.models.is_empty();
        // A task description can miss every model name. Show small catalogs in
        // full without selecting a model or changing an explicit tier request.
        if missed && self.models.len() <= 12 {
            models.extend(&self.models);
        }
        let mut data = self.listing(&models, profile);
        data["matched"] = json!(matched);
        if missed {
            data["next"] = if models.is_empty() {
                json!("No model name matched. The catalog is not empty. Retry agent_models with a model name or omit query. Check worker_tools separately for capabilities.")
            } else {
                json!("No model name matched. Showing the full catalog. Check worker_tools separately for capabilities. Never substitute a requested model or effort.")
            };
        }
        data
    }

    /// A legacy status lookup comes from a proposed launch, not a free-text
    /// search. Don't mix a standalone model with composites containing its ID.
    pub fn legacy_list(&self, query: &str, effort: Option<&str>, profile: Option<&str>) -> Value {
        const LIMIT: usize = 12;
        let mut models: Vec<_> = if let Ok((id, _)) = self.resolve(query, effort) {
            self.models.iter().filter(|m| m.id == id).collect()
        } else {
            // The old client may omit a vendor prefix ("sonnet-5.5-low").
            let mut suffix = format!("-{}", key(query));
            if matches!(self.provider, AgentKind::Devin | AgentKind::Antigravity)
                && let Some(level) = effort && !valid_level(suffix.rsplit('-').next().unwrap_or_default())
            {
                suffix.push('-');
                suffix.push_str(level);
            }
            self.models.iter().filter(|m| !query.is_empty() && key(&m.id).ends_with(&suffix)).take(LIMIT + 1).collect()
        };
        if models.is_empty() {
            models.extend(self.models.iter().filter(|m| m.matches(query)).take(LIMIT + 1));
        }
        let mut data = self.listing(&models[..models.len().min(LIMIT)], profile);
        data["query"] = json!(query);
        data["truncated"] = json!(models.len() > LIMIT);
        data
    }

    fn listing(&self, models: &[&Model], profile: Option<&str>) -> Value {
        let rule = match self.provider {
            AgentKind::Devin | AgentKind::Antigravity => "Choose the exact ID including the requested effort. Do not substitute a different tier or speed.",
            AgentKind::Claude | AgentKind::Codex | AgentKind::OpenCode => "Choose a model and optionally one of its listed efforts. Never drop a requested effort or change provider on failure.",
            _ => "Use the listed ID without a separate effort.",
        };
        json!({"provider":self.provider.slug(), "profile":profile, "source":self.source, "models":models,
            "rule":rule, "availability_verified":false, "total":self.models.len(), "cli":self.cli,
            "tool_calls_note":"true/false = declared by the model catalog; null = unknown. Check CLI integration separately. Neither proves login, access, or a working tool call."})
    }

    /// Resolve labels before validating the shell argument. A family must never select the
    /// first (possibly faster or more expensive) variant just because it is first in the list.
    pub fn resolve(&self, model: &str, effort: Option<&str>) -> Result<(String, Option<String>), String> {
        let model = model.trim();
        if !model.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            || model.len() > 160 || !model.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._:/-()".contains(&b))
        {
            return Err("Use a listed model name or ID, not command arguments.".into());
        }
        let effort = effort.map(|s| s.trim().to_ascii_lowercase());
        let level = effort.as_deref();
        if level.is_some_and(|e| !valid_level(e)) {
            return Err("Unsupported effort. Use agent_models to check this provider.".into());
        }
        let packed = matches!(self.provider, AgentKind::Antigravity | AgentKind::Devin);
        let mut wanted = key(model);
        if packed && let Some(level) = level {
            let tail = wanted.rsplit('-').next().unwrap_or_default();
            if valid_level(tail) && tail != level {
                return Err("Conflicting model variant and effort. Choose one listed ID from agent_models.".into());
            }
            if tail != level { wanted.push('-'); wanted.push_str(level); }
        }
        let exact = self.models.iter().find(|m| m.id.eq_ignore_ascii_case(model));
        if let Some(m) = exact && (!packed || level.is_none() || key(&m.id) == wanted) {
            return self.choice(m, level);
        }
        let matches: Vec<_> = self.models.iter().filter(|m| m.names().any(|n| key(n) == wanted)).collect();
        if let [m] = matches.as_slice() {
            return self.choice(m, level);
        }
        let stem = wanted.rsplit_once('-').filter(|(_, s)| valid_level(s)).map_or(&*wanted, |(s, _)| s);
        let mut choices: Vec<_> = self.models.iter().filter(|m| m.names().any(|n| key(n).contains(stem))).take(8).map(|m| &*m.id).collect();
        if choices.is_empty() { choices.extend(self.models.iter().take(6).map(|m| &*m.id)); }
        Err(format!("No unique matching model for {}. Use agent_models and ask which exact ID to use. Choices: {}.", self.provider.slug(), choices.join(", ")))
    }

    fn choice(&self, model: &Model, level: Option<&str>) -> Result<(String, Option<String>), String> {
        if matches!(self.provider, AgentKind::Antigravity | AgentKind::Devin) {
            return Ok((model.id.clone(), None));
        }
        if let Some(level) = level && !model.efforts.iter().any(|e| e == level) {
            let choices = if model.efforts.is_empty() { "omit effort".to_string() } else { model.efforts.join(", ") };
            return Err(format!("Unsupported effort for {}. Choices: {choices}.", model.id));
        }
        Ok((model.id.clone(), level.map(String::from)))
    }

    fn parse(provider: AgentKind, raw: &str) -> Option<Self> {
        let mut models = Vec::new();
        let source = match provider {
            AgentKind::Devin => {
                let doc: Value = serde_json::from_str(raw).ok()?;
                for family in doc["families"].as_array()? {
                    let slug = family["slug"].as_str().unwrap_or("");
                    if hidden(family) { continue; }
                    for variant in family["variants"].as_array().into_iter().flatten() {
                        if hidden(variant) { continue; }
                        let Some(id) = variant["model_uid"].as_str().filter(|s| valid_id(s)) else { continue };
                        let mut m = Model::new(id, variant["label"].as_str());
                        m.tool_calls = variant["supports_tool_calls"].as_bool();
                        // Only the base speed tier inherits a family shortcut, never Fast/Priority.
                        if let Some(rest) = key(id).strip_prefix(&key(slug))
                            && (rest.is_empty() || rest.strip_prefix('-').is_some_and(valid_level))
                        {
                            for alias in family["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s| valid_id(s)) {
                                m.aliases.push(format!("{alias}{rest}"));
                            }
                        }
                        models.push(m);
                    }
                }
                "devin models list --format json"
            }
            AgentKind::Antigravity => {
                for line in raw.lines() {
                    let Some((id, label)) = line.trim().split_once(char::is_whitespace) else { continue };
                    if !valid_id(id) || !id.contains('-') || label.trim().is_empty() { continue; }
                    let mut m = Model::new(id, Some(label.trim()));
                    let parts: Vec<_> = id.split('-').collect();
                    if parts.len() >= 3 && parts[0] == "gemini" && parts[1].parse::<u32>().is_ok() {
                        m.aliases.push(format!("gemini-{}", parts[2..].join("-")));
                    }
                    models.push(m);
                }
                "agy models"
            }
            AgentKind::Codex => {
                let doc: Value = serde_json::from_str(raw).ok()?;
                for row in doc["models"].as_array()? {
                    let Some(id) = row["slug"].as_str().filter(|s| valid_id(s)) else { continue };
                    if hidden(row) || row["visibility"].as_str().is_some_and(|s| s != "list") { continue; }
                    let mut m = Model::new(id, row["display_name"].as_str());
                    m.tool_calls = row["supports_tool_calls"].as_bool().or_else(|| match row["tool_mode"].as_str()? {
                        "code_mode_only" | "function_calling" => Some(true),
                        "none" => Some(false),
                        _ => None,
                    });
                    m.efforts = row["supported_reasoning_levels"].as_array().into_iter().flatten()
                        .filter_map(|v| v["effort"].as_str()).filter(|s| valid_level(s)).map(String::from).collect();
                    models.push(m);
                }
                "codex debug models"
            }
            AgentKind::OpenCode => {
                // Each ID is followed by a JSON document, not a single JSON array.
                let mut rest = raw.trim_start();
                while !rest.is_empty() {
                    let (line, tail) = rest.split_once('\n').unwrap_or((rest, ""));
                    let id = line.trim();
                    rest = tail.trim_start();
                    if !valid_id(id) || !id.contains('/') { continue; }
                    let mut m = Model::new(id, None);
                    if rest.starts_with('{') {
                        let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
                        let meta = stream.next()?.ok()?;
                        rest = rest[stream.byte_offset()..].trim_start();
                        if id != format!("{}/{}", meta["providerID"].as_str()?, meta["id"].as_str()?) { return None; }
                        if hidden(&meta) { continue; }
                        m.tool_calls = meta["capabilities"]["toolcall"].as_bool();
                        if let Some(variants) = meta["variants"].as_object() {
                            m.efforts = variants.iter().filter(|(k, v)| valid_level(k) && v["disabled"] != true)
                                .map(|(k, _)| k.clone()).collect();
                        }
                    }
                    models.push(m);
                }
                "opencode models --pure --verbose"
            }
            _ => return None,
        };
        if models.is_empty() && matches!(provider, AgentKind::Antigravity | AgentKind::OpenCode) && !raw.trim().is_empty() {
            return None;
        }
        Some(Self { provider, models, source, external: None, cli: None })
    }

    fn external_models(raw: &str, command_code: bool) -> Vec<Model> {
        let mut models = Vec::new();
        if let Ok(doc) = serde_json::from_str::<Value>(raw) {
            for row in doc.as_array().or_else(|| doc["models"].as_array()).into_iter().flatten() {
                if hidden(row) || row["headless_only"] == true { continue; }
                let Some(id) = row.as_str().or_else(|| row["id"].as_str()).filter(|s| valid_id(s)) else { continue };
                let mut m = Model::new(id, row["name"].as_str());
                m.tool_calls = row["supports_tool_calls"].as_bool().or_else(|| row["capabilities"]["toolcall"].as_bool());
                models.push(m);
            }
            return models;
        }
        for line in raw.lines().map(str::trim) {
            if line.starts_with("Pass the full id") || line.contains("(headless only)") { break; }
            let Some(id) = line.split_whitespace().next().filter(|s| valid_id(s)) else { continue };
            if !id.contains(['/', '-', '.']) || id.contains("://") || line.contains("headless only") { continue; }
            if !command_code && line != id && !line[id.len()..].starts_with("  ") && !line[id.len()..].starts_with('\t') { continue; }
            let mut m = Model::new(id, None);
            if command_code && let Some((_, short)) = id.rsplit_once('/') { m.aliases.push(short.into()); }
            models.push(m);
        }
        models
    }

    // These two CLIs have an interactive /model picker, not a non-interactive catalog.
    fn local(provider: AgentKind, settings: &Value) -> Self {
        let claude = provider == AgentKind::Claude;
        let allowed = settings["availableModels"].as_array().filter(|_| claude);
        let defaults: &[&str] = if claude { &["sonnet", "opus", "fable", "haiku"] } else { &["auto", "pro", "flash", "flash-lite"] };
        let mut ids = match allowed {
            Some(list) => list.iter().filter_map(Value::as_str).collect::<Vec<_>>(),
            None => defaults.to_vec(),
        };
        if allowed.is_none() && let Some(current) = settings["model"].as_str().or_else(|| settings["model"]["name"].as_str())
            && !ids.contains(&current)
        {
            ids.push(current);
        }
        let models = ids.into_iter().filter(|s| valid_id(s)).map(|id| {
            let mut m = Model::new(id, None);
            if claude && !id.contains("haiku") { m.efforts = CLAUDE_LEVELS.iter().map(|s| s.to_string()).collect(); }
            m
        }).collect();
        Self { models, provider, external: None, cli: None, source: t("Local settings and CLI aliases; check /model for account access") }
    }
}

fn hidden(item: &Value) -> bool {
    item["hidden"] == true || item["is_hidden"] == true || item["available"] == false || item["is_available"] == false
        || matches!(item["visibility"].as_str(), Some("hide" | "hidden" | "unlisted"))
}

pub type Lookup = oneshot::Receiver<Result<Catalog, String>>;

#[derive(Default)]
pub struct Picker {
    pub target: Option<Target>,
    pub pending: Option<Lookup>,
    pub catalog: Option<Result<Catalog, String>>,
    pub selected: Option<Model>,
    pub effort: Option<String>,
    pub filter: String,
}

impl Picker {
    pub fn reset_catalog(&mut self) {
        self.pending = None;
        self.catalog = None;
        self.target = None;
        self.filter.clear();
    }

    pub fn saved(id: &str, effort: Option<String>) -> Self {
        let mut model = Model::new(id, None);
        model.efforts.extend(effort.iter().cloned());
        Self { selected: Some(model), effort, ..Default::default() }
    }

    pub fn selection(&self) -> Option<crate::actions::ModelSelection> {
        Some(crate::actions::ModelSelection {
            id: self.selected.as_ref()?.id.clone(), effort: self.effort.clone(),
            profile: self.target.as_ref()?.profile.as_ref().map(|p| p.id.clone()),
        })
    }
}

#[derive(Clone, PartialEq)]
pub struct Target {
    pub preset: Preset,
    pub profile: Option<AgentProfile>,
    switched_at: Option<SystemTime>,
}

impl App {
    pub fn model_target(&self, preset: Preset, project: Option<tc_core::ProjectId>, requested: Option<&str>) -> Result<Target, String> {
        let agent = preset.agent.filter(|a| *a != AgentKind::Custom).ok_or("Choose a supported CLI provider.")?;
        let agy = agent == AgentKind::Antigravity;
        if agy && (self.agy_vault_busy || self.agy_login_pending.is_some()) {
            return Err(t("Wait for the device login change to finish.").into());
        }
        let profile = if let Some(id) = requested {
            Some(self.profile_by_id(id).filter(|p| p.enabled && p.agent == agent && (!agy || self.is_agy_profile_active(&p.id)))
                .ok_or(t("Choose an enabled account for this provider (active login for Antigravity)."))?)
        } else {
            self.preferred_profile_for(agent, project)
        };
        Ok(Target { preset, profile, switched_at: if agy { self.agy_switched_at } else { None } })
    }

    pub fn load_models(&self, target: &Target, inspect_cli: bool) -> Lookup {
        let target = target.clone();
        let path = self.lsp.path_env.clone();
        let ctx = self.ctx.clone();
        let (mut tx, rx) = oneshot::channel();
        self.rt.spawn(async move {
            let result = tokio::select! {
                _ = tx.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(12), target.read(path, inspect_cli)) =>
                    result.unwrap_or_else(|_| Err(t("Model lookup timed out. Check the CLI login, then retry.").into())),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        rx
    }
}

/// Keep catalog discovery and scheduled model launches on the same direct CLI.
pub(crate) fn direct_cli(agent: AgentKind, command: &str) -> Result<(String, String), String> {
    let (program, _) = split_command_line(command).ok_or("Empty preset")?;
    let base = program.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
    let name = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".cmd")).or_else(|| base.strip_suffix(".bat")).unwrap_or(&base);
    if agent != AgentKind::Custom && name != profiles::default_command(agent) && !(agent == AgentKind::Devin && name == "devin-cli") {
        return Err(t("Model discovery needs a direct CLI preset, not a shell wrapper.").into());
    }
    Ok((program, name.to_owned()))
}

impl Target {
    pub(crate) fn external(preset: Preset) -> Self {
        Self { preset, profile: None, switched_at: None }
    }

    pub(crate) fn config_roots(&self) -> tc_agent::sessions::Roots {
        let profile = self.profile.as_ref();
        let mut roots = profiles::session_roots(profile, &paths::home_dir(), paths::data_dir());
        let isolated = profile.is_some_and(|p| !p.use_default_auth || profiles::has_custom_config_dir(p));
        let value = |key: &str| {
            let val = profile.and_then(|p| p.extra_env.get(key))
                .or_else(|| (!isolated && (profile.is_none() || std::env::var_os(key).is_none())).then(|| self.preset.env.get(key)).flatten())?;
            let path = std::path::PathBuf::from(val);
            path.is_absolute().then_some(path)
        };
        if let Some(dir) = value("CLAUDE_CONFIG_DIR") { roots.claude = dir; }
        if let Some(dir) = value("CODEX_HOME") { roots.codex = dir; }
        if let Some(dir) = value("AGY_DATA_DIR") { roots.antigravity = dir; }
        if let Some(dir) = value("GEMINI_CONFIG_DIR").or_else(|| value("GEMINI_CLI_HOME").map(|p| p.join(".gemini"))) {
            roots.gemini = dir;
        }
        roots
    }

    async fn read(self, path: Option<OsString>, inspect_cli: bool) -> Result<Catalog, String> {
        let agent = self.preset.agent.ok_or("Missing provider")?;
        let (program, name) = direct_cli(agent, &self.preset.command)?;
        let home = paths::home_dir();
        let roots = self.config_roots();
        let path = match path {
            Some(p) => p,
            None => tokio::task::spawn_blocking(tc_lsp::servers::user_path).await.map_err(|_| "Could not read PATH.")?,
        };
        let exe = tc_lsp::servers::resolve(&program, &path).filter(|p| p.is_absolute())
            .ok_or_else(|| tf("{} is not installed or not on PATH.", &[agent.label()]))?;
        #[cfg(debug_assertions)]
        if let Some(root) = std::env::var_os("TERNARYCODE_AGENT_HOME") && !exe.starts_with(root) {
            return Err("No fixture for this CLI.".into());
        }
        let empty = || tf("{} listed no selectable models. Check the account or use the preset default.", &[agent.label()]);
        if agent == AgentKind::Custom {
            return self.discover_external(exe, &path).await;
        }
        let command = |args: &[&str]| {
            let mut cmd = platform::command(&exe);
            cmd.args(args).current_dir(&home).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
            cmd.env("PATH", &path).envs(&self.preset.env);
            if let Some(p) = &self.profile {
                for k in profiles::profile_unset_env(p) {
                    if !self.preset.env.contains_key(k) { cmd.env_remove(k); }
                }
                cmd.envs(profiles::profile_env(p, &home, paths::data_dir()));
            }
            cmd.env("NO_COLOR", "1");
            cmd
        };
        let cli = if inspect_cli {
            cli_help(command(&["--help"])).await.map(|help| cli_capabilities(&help, &name))
        } else { None };
        let args: &[&str] = match agent {
            AgentKind::Claude | AgentKind::Gemini => {
                let dir = if agent == AgentKind::Claude { roots.claude } else { roots.gemini };
                let invalid = || tf("Cannot read {} settings. Check settings.json, then retry.", &[agent.label()]);
                let settings = match std::fs::read(dir.join("settings.json")) {
                    Ok(raw) => serde_json::from_slice(&raw).map_err(|_| invalid())?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
                    Err(_) => return Err(invalid()),
                };
                let mut catalog = Catalog::local(agent, &settings);
                catalog.cli = cli;
                return (!catalog.models.is_empty()).then_some(catalog).ok_or_else(empty);
            }
            AgentKind::Copilot => return Err(t("Open a GitHub Copilot chat to choose a model from its live session.").into()),
            AgentKind::Devin => &["models", "list", "--format", "json"],
            AgentKind::Antigravity => &["models"],
            AgentKind::Codex => &["debug", "models"],
            AgentKind::OpenCode => &["models", "--pure", "--verbose"],
            _ => return Err("No model discovery for custom commands.".into()),
        };
        let error = || tf("Cannot read models from {}. Check the CLI version and sign-in, then retry.", &[agent.label()]);
        let raw = probe(command(args)).await.ok_or_else(error)?;
        if raw.trim().is_empty() { return Err(empty()); }
        let mut catalog = Catalog::parse(agent, &raw).ok_or_else(error)?;
        catalog.cli = cli;
        (!catalog.models.is_empty()).then_some(catalog).ok_or_else(empty)
    }

    async fn discover_external(&self, exe: std::path::PathBuf, path: &OsString) -> Result<Catalog, String> {
        let command = |args: &[&str]| {
            let mut cmd = platform::command(&exe);
            cmd.args(args).current_dir(paths::home_dir()).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
            cmd.env("PATH", path).envs(&self.preset.env).env("NO_COLOR", "1");
            cmd
        };
        let help = cli_help(command(&["--help"])).await.ok_or("CLI installed but --help failed. Check the CLI version and runtime.")?;
        let has = |flag: &str| help.split(|c: char| c.is_whitespace() || ",=<[]()".contains(c)).any(|s| s == flag);
        let command_code = help.lines().take(5).any(|s| s.starts_with("Command Code"));
        if self.provider_id() == crate::worker_providers::COMMAND_CODE && !command_code {
            return Err("The executable did not identify itself as Command Code.".into());
        }
        let (list, source) = if has("--list-models") { ("--list-models", "--list-models") }
            else if help.lines().any(|l| l.trim_start().starts_with("models ")) { ("models", "models") }
            else { return Err("CLI installed but no supported model listing command was advertised.".into()); };
        if !has("--model") { return Err("CLI installed but does not advertise --model.".into()); }
        let prompt_flag = if has("--prompt-interactive") { Some("--prompt-interactive") }
            else if command_code || ["[prompt]", "[message]", "[query]"].iter().any(|s| help.contains(s)) { Some("") }
            else { None };
        let no_update = has("--no-auto-update");
        let args = if no_update { vec!["--no-auto-update", list] } else { vec![list] };
        let raw = probe(command(&args)).await.ok_or("CLI installed but model discovery failed. Check its login and configuration.")?;
        let models = Catalog::external_models(&raw, command_code);
        if models.is_empty() { return Err("CLI installed but no interactive model IDs were found.".into()); }
        let version = help.lines().take(3).flat_map(str::split_whitespace).find(|s| s.contains('.')
            && s.len() <= 32 && s.trim_start_matches('v').bytes().all(|b| b.is_ascii_digit() || b == b'.')).map(str::to_string);
        let external = External { exe, no_update, yolo: has("--yolo"), trust: command_code && has("--trust"), prompt_flag, version };
        let cli = Some(cli_capabilities(&help, self.provider_id()));
        Ok(Catalog { provider: AgentKind::Custom, source, models, external: Some(external), cli })
    }
}

async fn cli_help(mut cmd: std::process::Command) -> Option<String> {
    // OpenCode writes its help to stderr. Drain both streams, bounded and off the UI thread.
    tokio::time::timeout(Duration::from_secs(4), async {
        cmd.stderr(Stdio::piped());
        let mut child = tokio::process::Command::from(cmd).kill_on_drop(true).spawn().ok()?;
        let mut stdout = child.stdout.take()?.take(256 * 1024);
        let mut stderr = child.stderr.take()?.take(256 * 1024);
        let (mut out, mut err) = (String::new(), String::new());
        tokio::try_join!(stdout.read_to_string(&mut out), stderr.read_to_string(&mut err)).ok()?;
        if !child.wait().await.ok()?.success() { return None; }
        if out.trim().is_empty() { out = err; }
        (!out.trim().is_empty()).then_some(out)
    }).await.ok().flatten()
}

async fn probe(cmd: std::process::Command) -> Option<String> {
    const MAX: u64 = 8 * 1024 * 1024;
    let mut child = tokio::process::Command::from(cmd).kill_on_drop(true).spawn().ok()?;
    let mut raw = String::new();
    child.stdout.take()?.take(MAX + 1).read_to_string(&mut raw).await.ok()?;
    if raw.len() as u64 > MAX || !child.wait().await.ok()?.success() { return None; }
    Some(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_agent::integrate::model_command;

    #[test]
    fn devin_resolves_real_uids_without_upgrading_speed_or_level() {
        let raw = json!({"families":[{"family_label":"SWE-2.1","slug":"swe-2.1","aliases":["swe"],"variants":[
            {"model_uid":"swe-2-1-high-lightning","label":"SWE-2.1 Ultrafast High"},
            {"model_uid":"swe-2-1","label":"SWE-2.1"},
            {"model_uid":"swe-2-1-high","label":"SWE-2.1 High"},
            {"model_uid":"swe-2-1-xhigh","label":"SWE-2.1 XHigh"},
            {"model_uid":"bad;cmd","label":"invalid"}
        ]}]});
        let c = Catalog::parse(AgentKind::Devin, &raw.to_string()).unwrap();
        assert_eq!(c.models.len(), 4);
        for (name, level) in [("swe 2.1 high", None), ("SWE-2.1", Some("High")), ("swe-2-1-high", Some("high")), ("swe", Some("high"))] {
            let (id, flag) = c.resolve(name, level).unwrap();
            assert_eq!(id, "swe-2-1-high");
            assert_eq!(model_command(AgentKind::Devin, "devin --model old --effort low", Some(&id), flag.as_deref()), "devin --model swe-2-1-high");
        }
        assert!(c.resolve("swe-2-1-xhigh", Some("high")).is_err());
        assert!(c.resolve("swe-2.1", Some("max")).is_err());
        assert!(c.resolve("swe-2.1 high;echo", None).is_err());
        assert_eq!(c.list("swe 2.1 high", None)["models"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn legacy_discovery_keeps_standalone_tiers_separate_from_composites() {
        let raw = json!({"families":[{"variants":[
            {"model_uid":"fusion-claude-sonnet-5-5-low-sidekick-swe-2-1-medium"},
            {"model_uid":"claude-sonnet-5-low"},
            {"model_uid":"claude-sonnet-5-5-low"},
            {"model_uid":"swe-2-1-low"}
        ]}]});
        let c = Catalog::parse(AgentKind::Devin, &raw.to_string()).unwrap();
        assert_eq!(c.list("claude-sonnet-5-5-low", None)["models"].as_array().unwrap().len(), 1);
        assert_eq!(c.list("sonnet", None)["models"].as_array().unwrap().len(), 3);
        for (query, effort, expected) in [
            ("sonnet-5.5-low", Some("low"), "claude-sonnet-5-5-low"),
            ("Sonnet 5.5", Some("low"), "claude-sonnet-5-5-low"),
            ("SWE 2.1 Low", None, "swe-2-1-low"),
            ("fusion-claude-sonnet-5-5-low-sidekick-swe-2-1-medium", None, &c.models[0].id[..]),
        ] {
            let data = c.legacy_list(query, effort, None);
            let rows = data["models"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["id"], expected);
        }
        assert_eq!(c.legacy_list("unavailable", None, None)["models"], json!([]));
    }

    #[test]
    fn hidden_models_and_unknown_local_names_are_not_choices() {
        let raw = json!({"families":[{"variants":[
            {"model_uid":"old","is_available":false},{"model_uid":"private","hidden":true}
        ]}]});
        assert!(Catalog::parse(AgentKind::Devin, &raw.to_string()).unwrap().models.is_empty());
        assert!(Catalog::parse(AgentKind::Devin, "{}").is_none());
        for (provider, id) in [(AgentKind::Claude, "claude-unknown"), (AgentKind::Gemini, "gemini-hydrogen")] {
            assert!(Catalog::local(provider, &Value::Null).resolve(id, None).is_err());
        }
    }

    #[test]
    fn model_search_distinguishes_no_match_from_an_empty_catalog() {
        let raw = "gemini-helium-high\tGemini Helium (High)\ngemini-4-hydrogen-low\tGemini Hydrogen (Low)\n";
        let c = Catalog::parse(AgentKind::Antigravity, raw).unwrap();
        let miss = c.list("news research browser web search", Some("agy1"));
        assert_eq!(miss["matched"], 0);
        assert_eq!(miss["total"], 2);
        assert_eq!(miss["profile"], "agy1");
        assert_eq!(miss["models"], c.list("", None)["models"]);
        assert!(miss["next"].as_str().unwrap().contains("full catalog"));
        assert!(c.resolve("news research browser web search", None).is_err());
        let hit = c.list("hydrogen low", None);
        assert_eq!(hit["matched"], 1);
        assert_eq!(hit["models"][0]["id"], "gemini-4-hydrogen-low");
        assert!(hit.get("next").is_none());
        let large = (0..13).map(|i| format!("gemini-{i}-low\tModel {i}\n")).collect::<String>();
        let miss = Catalog::parse(AgentKind::Antigravity, &large).unwrap().list("missing", None);
        assert_eq!(miss["models"], json!([]));
        assert_eq!(miss["total"], 13);
        assert!(miss["next"].as_str().unwrap().contains("Retry"));
        let empty = Catalog::parse(AgentKind::Antigravity, "").unwrap().list("missing", None);
        assert_eq!(empty["total"], 0);
        assert!(empty.get("next").is_none());
    }

    #[test]
    fn hydrogen_high_is_not_the_device_default_and_ambiguous_versions_need_a_choice() {
        let raw = "Fetching available models...\ngemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\ngemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n";
        let c = Catalog::parse(AgentKind::Antigravity, raw).unwrap();
        for (name, level) in [("gemini-hydrogen", Some("high")), ("Gemini Hydrogen High", None), ("Gemini 4 Hydrogen (High)", None)] {
            let (id, flag) = c.resolve(name, level).unwrap();
            assert_eq!(model_command(AgentKind::Antigravity, "agy --effort=xhigh -m old --model other", Some(&id), flag.as_deref()),
                "agy --model gemini-4-hydrogen-high");
        }
        assert!(c.resolve("gemini-hydrogen", None).is_err());
        assert!(c.resolve("gemini-hydrogen", Some("max")).is_err());
        let next = Catalog::parse(AgentKind::Antigravity, &format!("{raw}gemini-5-hydrogen-high\tGemini 5 Hydrogen (High)")).unwrap();
        assert!(next.resolve("gemini-hydrogen", Some("high")).is_err());
        let actual = agy_footer("    auto  \u{b7} Gemini 4 Hydrogen \u{b7} xhigh").unwrap();
        assert!(!tier_mismatch("gemini-4-hydrogen-low", "gemini-hydrogen-low"));
        assert!(tier_mismatch("gemini-4-hydrogen-high", "gemini-hydrogen-low"));
        assert!(tier_mismatch("gemini-4-hydrogen-high", &actual));
        assert!(!tier_mismatch("gemini-4-hydrogen-xhigh", &actual));
        assert!(agy_footer("Gemini 4 Hydrogen (High)").is_none());
        let actual = devin_footer("SWE-2.1 High                     ctrl+o to cycle modes").unwrap();
        assert!(tier_mismatch("swe-2-1-xhigh", &actual));
        assert!(!tier_mismatch("swe-2-1-high", &actual));
        assert!(devin_footer("Task: use SWE-2.1 High").is_none());
        assert!(devin_footer("SWE-2.1 Ultrafast High    shortcuts").is_none());
        assert_eq!(devin_footer("SWE-2.1 Low \u{b7} bypass        ctrl+v to paste image").as_deref(), Some("swe-2-1-low"));
    }

    #[test]
    fn opencode_capabilities_are_per_provider_and_unknown_is_not_false() {
        let raw = r#"deepseek/model
{"providerID":"deepseek","id":"model","capabilities":{"toolcall":true},
 "variants":{"low":{},"high":{},"max":{},"xhigh":{"disabled":true}}}
other/model
{"providerID":"other","id":"model","capabilities":{"toolcall":false},"options":{"key":"private"}}
old/model
"#;
        let c = Catalog::parse(AgentKind::OpenCode, raw).unwrap();
        assert!(c.resolve("deepseek/model", Some("low")).is_ok());
        assert!(c.resolve("deepseek/model", Some("xhigh")).is_err());
        assert!(c.resolve("other/model", Some("low")).is_err());
        let out = c.list("model", None);
        assert_eq!(out["models"][0]["tool_calls"], true);
        assert_eq!(out["models"][1]["tool_calls"], false);
        assert!(out["models"][2]["tool_calls"].is_null());
        assert!(!out.to_string().contains("private"));
        let help = cli_capabilities("  opencode mcp   manage servers\n  --auto     Auto\n  -m, --model  [default: private]\n  examples: --variant", "opencode");
        assert_eq!(help["commands"], json!(["mcp"]));
        assert_eq!(help["flags"], json!(["--auto","--model"]));
        assert!(!help.to_string().contains("private"));
    }

    #[test]
    fn codex_uses_visibility_and_per_model_levels_instead_of_a_global_limit() {
        let raw = json!({"models":[{"slug":"private","visibility":"hide"},{"slug":"gpt-luna","visibility":"list",
            "supported_reasoning_levels":[{"effort":"max"},{"effort":"low"}]}, {"slug":"other","supported_reasoning_levels":[]}]});
        let c = Catalog::parse(AgentKind::Codex, &raw.to_string()).unwrap();
        assert!(c.resolve("private", None).is_err());
        assert!(c.resolve("other", Some("low")).is_err());
        assert!(c.resolve("gpt-luna", Some("xhigh")).is_err());
        let (id, level) = c.resolve("GPT Luna", Some("max")).unwrap();
        assert_eq!(model_command(AgentKind::Codex, "codex -m old -c 'model_reasoning_effort=\"high\"' --config=model=old -c other=1",
            Some(&id), level.as_deref()), "codex -c other=1 --model gpt-luna -c model_reasoning_effort=max");
    }

    #[test]
    fn local_aliases_restrictions_and_opencode_ids() {
        let c = Catalog::local(AgentKind::Claude, &json!({"availableModels":["sonnet","haiku"]}));
        assert!(c.resolve("sonnet", Some("high")).is_ok());
        assert!(c.resolve("haiku", Some("max")).is_err());
        assert!(c.resolve("claude-opus-5", None).is_err());
        let c = Catalog::local(AgentKind::Gemini, &json!({"model":{"name":"gemini-example"}}));
        assert!(c.resolve("gemini-example", None).is_ok());
        assert!(c.resolve("auto", Some("high")).is_err());
        let c = Catalog::parse(AgentKind::OpenCode, "provider/model\nother/model\n").unwrap();
        assert!(c.resolve("provider/model", None).is_ok());
        assert!(c.resolve("model", None).is_err());
        assert!(c.resolve("other/model", Some("high")).is_err());
        for agent in AgentKind::ALL { assert!(Catalog::parse(agent, "not signed in").is_none()); }
    }
}
