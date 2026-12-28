//! The message `ternarycode-hook` sends over the socket (one JSON object per line), and how each
//! agent's hook events map to a status signal (PRD section 8, adapter table).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_core::agent::AgentKind;
use tc_core::status::HookSignal;

/// Longest message kept from a payload.
pub const MAX_MESSAGE: usize = 240;

/// Codex workspace billing can block a turn even with quota left in every usage window.
pub const CODEX_WORKSPACE_CREDITS: &str = "Your workspace is out of credits";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookMsg {
    pub pane: u64,
    pub token: String,
    /// Agent slug (`claude`, `codex`, …).
    pub agent: String,
    /// Event name as the agent calls it (`Stop`, `notify`, `session.idle`, …).
    pub event: String,
    /// Sub-kind: Claude's `notification_type`, Codex `notify`'s `type`, OpenCode's status.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// The first line of the task the user gave the agent, shortened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// A tool call from `ternarycode-hook mcp` (an agent using the browser of its project), sent
/// like a hook message; the app's answer comes back on the same connection, as one line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallMsg {
    pub pane: u64,
    pub token: String,
    /// The agent making the call (`claude`, …), when known.
    #[serde(default)]
    pub agent: Option<String>,
    /// The tool (`browser_navigate`, …).
    pub call: String,
    /// Absent on pre-discovery MCP servers retained by an in-place upgrade.
    #[serde(default)]
    pub discovery_tools: bool,
    #[serde(default)]
    pub args: Value,
}

/// Claude Code tools that stop and ask the user: the plan's approval ("Ready to code?") and a
/// question with choices.
pub const ASKING_TOOLS: &[&str] = &["ExitPlanMode", "AskUserQuestion"];

/// Maps an agent's hook event to a status signal; `None` for events that say nothing about
/// whether the user is needed.
pub fn classify(agent: AgentKind, event: &str, kind: Option<&str>) -> Option<HookSignal> {
    use HookSignal::*;
    match agent {
        AgentKind::Claude | AgentKind::Devin => match event {
            "PreToolUse" if agent == AgentKind::Devin && kind == Some("ask_user_question") => Some(NeedsInput),
            "SessionStart" => Some(SessionStart),
            // The plan's approval and a question to the user are tools that wait for them
            // (`kind` is the tool's name).
            "PreToolUse" if matches!(kind, Some(t) if ASKING_TOOLS.contains(&t)) => Some(NeedsInput),
            "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PostToolUseFailure"
            | "SubagentStart" | "PreCompact" => Some(Working),
            "PermissionRequest" | "Elicitation" => Some(NeedsInput),
            "Notification" => match kind? {
                "permission_prompt"
                | "elicitation_dialog"
                | "elicitation_url_dialog"
                | "agent_needs_input" => Some(NeedsInput),
                "idle_prompt" | "agent_completed" => Some(TurnDone),
                _ => None,
            },
            "Stop" => Some(TurnDone),
            "StopFailure" => Some(TurnFailed),
            "SessionEnd" => Some(SessionEnd),
            _ => None,
        },
        AgentKind::Codex => match event {
            "SessionStart" => Some(SessionStart),
            "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "SubagentStart" => Some(Working),
            "PermissionRequest" => Some(NeedsInput),
            "Stop" => Some(TurnDone),
            "StopFailure" => Some(TurnFailed),
            "SessionEnd" => Some(SessionEnd),
            "notify" => match kind? {
                "agent-turn-complete" => Some(TurnDone),
                "approval-requested" => Some(NeedsInput),
                _ => None,
            },
            _ => None,
        },
        AgentKind::Gemini => match event {
            "SessionStart" => Some(SessionStart),
            "BeforeAgent" | "BeforeTool" | "AfterTool" | "BeforeModel" => Some(Working),
            "Notification" => Some(NeedsInput),
            "AfterAgent" => Some(TurnDone),
            "SessionEnd" => Some(SessionEnd),
            _ => None,
        },
        AgentKind::OpenCode => match event {
            "session.status" => match kind? {
                "busy" | "retry" => Some(Working),
                "idle" => Some(TurnDone),
                _ => None,
            },
            "session.idle" => Some(TurnDone),
            "session.error" => Some(TurnFailed),
            "permission.asked" | "permission.updated" => Some(NeedsInput),
            "permission.replied" => Some(Working),
            _ => None,
        },
        AgentKind::Antigravity => match event {
            "SessionStart" | "start" => Some(SessionStart),
            "PreToolUse" if kind == Some("ask_question") => Some(NeedsInput),
            "PreInvocation" | "PreToolUse" | "PostToolUse" | "PostInvocation" | "working" => Some(Working),
            "needs-input" => Some(NeedsInput),
            "Stop" | "done" => Some(TurnDone),
            "SessionEnd" | "end" => Some(SessionEnd),
            _ => None,
        },
        // A plain vocabulary for agents without their own (documented for custom presets).
        AgentKind::Copilot | AgentKind::Custom => match event {
            "start" => Some(SessionStart),
            "working" => Some(Working),
            "needs-input" => Some(NeedsInput),
            "done" => Some(TurnDone),
            "end" => Some(SessionEnd),
            _ => None,
        },
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string).filter(|s| !s.trim().is_empty())
}

// Provider response bodies, headers and even error messages can contain credentials.
// Only the category crosses the hook socket; do not try to redact and forward the text.
fn opencode_error(payload: &Value) -> &'static str {
    let err = &payload["error"];
    let data = &err["data"];
    match (err["name"].as_str(), data["statusCode"].as_u64()) {
        (Some("ProviderAuthError"), _) | (_, Some(401)) => "authentication",
        (_, Some(403)) => "forbidden",
        (_, Some(402)) => "billing",
        (_, Some(429)) => "rate_limit",
        (_, Some(404)) => "not_found",
        (_, Some(500..=599)) => "service",
        (Some("MessageAbortedError"), _) => "cancelled",
        (Some("ContextOverflowError" | "MessageOutputLengthError"), _) => "context",
        _ => {
            let message = data["message"].as_str().or_else(|| payload["message"].as_str())
                .unwrap_or_default().chars().take(256).collect::<String>().to_ascii_lowercase();
            if ["authentication fail", "invalid api key", "incorrect api key", "unauthorized"].iter().any(|s| message.contains(s)) {
                "authentication"
            } else {
                "provider"
            }
        }
    }
}

pub fn opencode_failure(kind: Option<&str>) -> &'static str {
    match kind {
        Some("authentication") => "OpenCode authentication failed. Check the selected provider's sign-in or API key before retrying.",
        Some("forbidden") => "OpenCode: access denied. Check the account's model permissions.",
        Some("billing") => "OpenCode: the provider requires payment or credits.",
        Some("rate_limit") => "OpenCode: rate limit exceeded. Wait before retrying.",
        Some("not_found") => "OpenCode: provider endpoint or model not found.",
        Some("service") => "OpenCode: provider service error. Try again later.",
        Some("cancelled") => "OpenCode: the turn was cancelled.",
        Some("context") => "OpenCode: context or output limit reached.",
        _ => "OpenCode reported a session error. Inspect the child terminal before retrying.",
    }
}

/// How long the task's line kept from a prompt may be.
pub const MAX_PROMPT: usize = 160;

/// The first line of the prompt for the current task
/// (`UserPromptSubmit`; Codex's `notify` names the turn's input), shortened. It goes only to
/// the app on this machine and is never saved. A slash command (`/clear`) is not a task.
pub fn prompt(agent: AgentKind, event: &str, payload: &Value) -> Option<String> {
    let raw = match event {
        "UserPromptSubmit" => text(&payload["prompt"]),
        "notify" if agent == AgentKind::Codex => payload["input-messages"].as_array().and_then(|a| a.first()).and_then(text),
        "PreInvocation" if agent == AgentKind::Antigravity => text(&payload["lastUserInput"]),
        _ => None,
    }?;
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.starts_with('/') {
        return None;
    }
    if line.chars().count() <= MAX_PROMPT {
        return Some(line.to_string());
    }
    let mut out: String = line.chars().take(MAX_PROMPT - 1).collect();
    out.push('…');
    Some(out)
}

fn shorten(s: String) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= MAX_MESSAGE {
        return one_line;
    }
    let mut out: String = one_line.chars().take(MAX_MESSAGE - 1).collect();
    out.push('…');
    out
}

/// The parts of a hook payload worth keeping: (kind, message, session, cwd). Only these and
/// [`prompt`]'s one line leave the hook process; transcripts and whole prompts never do.
pub fn extract(
    agent: AgentKind,
    event: &str,
    payload: &Value,
) -> (Option<String>, Option<String>, Option<String>, Option<String>) {
    if agent == AgentKind::OpenCode && event == "session.error" {
        let kind = opencode_error(payload);
        return (Some(kind.into()), Some(opencode_failure(Some(kind)).into()), text(&payload["sessionID"]), None);
    }
    let kind = text(&payload["notification_type"])
        .or_else(|| {
            // Which tool is about to run (only the ones that ask the user matter).
            (matches!(agent, AgentKind::Claude | AgentKind::Devin) && event == "PreToolUse")
                .then(|| text(&payload["tool_name"]))
                .flatten()
        })
        .or_else(|| {
            (agent == AgentKind::Antigravity && event == "PreToolUse")
                .then(|| text(&payload["toolCall"]["name"]))
                .flatten()
        })
        .or_else(|| text(&payload["type"]))
        .or_else(|| text(&payload["status"]["type"]))
        .or_else(|| text(&payload["status"]));
    let message = match (agent, event) {
        // A permission request: which tool, and what it would do.
        (_, "PermissionRequest") | (AgentKind::Gemini, "Notification") => {
            let tool = text(&payload["tool_name"])
                .or_else(|| text(&payload["details"]["tool_name"]))
                .or_else(|| text(&payload["details"]["title"]));
            let input = &payload["tool_input"];
            let what = text(&input["command"])
                .or_else(|| text(&input["file_path"]))
                .or_else(|| text(&input["url"]))
                .or_else(|| text(&input["pattern"]));
            match (tool, what) {
                (Some(t), Some(w)) => Some(format!("{t}: {w}")),
                (Some(t), None) => Some(t),
                (None, _) => text(&payload["message"]),
            }
        }
        // The plan to approve (its title), or the question asked.
        (AgentKind::Claude | AgentKind::Devin, "PreToolUse") => match text(&payload["tool_name"]).as_deref() {
            Some("ExitPlanMode") => text(&payload["tool_input"]["plan"]).and_then(|plan| {
                plan.lines()
                    .map(|l| l.trim().trim_start_matches('#').trim())
                    .find(|l| !l.is_empty())
                    .map(|l| format!("Plan: {l}"))
            }),
            Some("AskUserQuestion" | "ask_user_question") => text(&payload["tool_input"]["questions"][0]["question"])
                .or_else(|| text(&payload["tool_input"]["question"])),
            _ => None,
        },
        // Some failure hooks carry only a provider code. Forward a stable signal
        // the terminal limit detector understands, without copying the raw error body.
        (AgentKind::Claude | AgentKind::Codex, "StopFailure")
            if matches!(payload["error"].as_str().or_else(|| payload["error"]["type"].as_str()),
                Some("rate_limit" | "rate_limit_error" | "usage_limit_reached")) => Some("Rate limit exceeded".into()),
        (AgentKind::Codex, "StopFailure")
            if [payload["error"].as_str(), payload["error"]["message"].as_str(), payload["message"].as_str()]
                .into_iter().flatten().any(|s| s.trim().split('.').next() == Some(CODEX_WORKSPACE_CREDITS)) =>
        {
            Some(CODEX_WORKSPACE_CREDITS.into())
        }
        (AgentKind::Codex, "notify") => text(&payload["last-assistant-message"]),
        // A finished turn: the agent's last words, when the payload has them (a notification
        // that it is idle says nothing worth showing).
        (AgentKind::Claude, "Stop" | "StopFailure") => text(&payload["last_assistant_message"]),
        (AgentKind::Claude, "Notification")
            if matches!(text(&payload["notification_type"]).as_deref(), Some("idle_prompt" | "agent_completed")) =>
        {
            None
        }
        (AgentKind::OpenCode, _) => text(&payload["title"]).or_else(|| text(&payload["message"])),
        (AgentKind::Antigravity, "PreToolUse") if text(&payload["toolCall"]["name"]).as_deref() == Some("ask_question") => {
            text(&payload["toolCall"]["args"]["questions"][0]["question"])
        }
        (AgentKind::Antigravity | AgentKind::Devin, "Stop" | "StopFailure") => text(&payload["error"])
            .or_else(|| text(&payload["message"])).or_else(|| text(&payload["last_assistant_message"])),
        _ => text(&payload["message"]),
    }
    .map(shorten);
    let session = text(&payload["session_id"])
        .or_else(|| text(&payload["thread-id"]))
        .or_else(|| (agent == AgentKind::Codex).then(|| text(&payload["thread_id"])).flatten())
        .or_else(|| text(&payload["sessionID"]))
        .or_else(|| text(&payload["conversationId"]));
    let cwd = text(&payload["cwd"]);
    (kind, message, session, cwd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn structured_limit_failures_do_not_need_terminal_text() {
        for (agent, error) in [
            (AgentKind::Claude, json!("rate_limit")),
            (AgentKind::Codex, json!({"type":"usage_limit_reached","message":"private"})),
        ] {
            let (kind, message, _, _) = extract(agent, "StopFailure", &json!({"error": error}));
            assert_eq!(classify(agent, "StopFailure", kind.as_deref()), Some(HookSignal::TurnFailed));
            assert_eq!(message.as_deref(), Some("Rate limit exceeded"));
        }
        let (_, message, _, _) = extract(AgentKind::Claude, "StopFailure", &json!({"error":"authentication_failed"}));
        assert!(message.is_none());
        let error = json!({"error":{"message":"Your workspace is out of credits. Private details"}});
        let (_, message, _, _) = extract(AgentKind::Codex, "StopFailure", &error);
        assert_eq!(message.as_deref(), Some(CODEX_WORKSPACE_CREDITS));
        let (_, message, _, _) = extract(AgentKind::Codex, "StopFailure", &json!({"message":"Invalid credits"}));
        assert_eq!(message.as_deref(), Some("Invalid credits"));
    }

    #[test]
    fn the_task_is_the_prompts_first_line() {
        let p = |agent, event, payload: Value| prompt(agent, event, &payload);
        assert_eq!(
            p(AgentKind::Claude, "UserPromptSubmit", json!({"prompt": "\n  Add a cart badge to the header\nthen check it"})).as_deref(),
            Some("Add a cart badge to the header")
        );
        assert_eq!(p(AgentKind::Claude, "UserPromptSubmit", json!({"prompt": "/clear"})), None);
        assert_eq!(p(AgentKind::Claude, "Stop", json!({"prompt": "x"})), None);
        assert_eq!(p(AgentKind::Codex, "notify", json!({"input-messages": ["Fix the rounding", "and more"]})).as_deref(), Some("Fix the rounding"));
        let long = p(AgentKind::Codex, "UserPromptSubmit", json!({"prompt": "x".repeat(400)})).unwrap();
        assert_eq!(long.chars().count(), MAX_PROMPT);
    }

    #[test]
    fn claude_events() {
        let c = |e, k| classify(AgentKind::Claude, e, k);
        assert_eq!(c("SessionStart", None), Some(HookSignal::SessionStart));
        assert_eq!(c("PreToolUse", None), Some(HookSignal::Working));
        assert_eq!(c("PreToolUse", Some("Bash")), Some(HookSignal::Working));
        assert_eq!(c("PreToolUse", Some("ExitPlanMode")), Some(HookSignal::NeedsInput));
        assert_eq!(c("PreToolUse", Some("AskUserQuestion")), Some(HookSignal::NeedsInput));
        assert_eq!(classify(AgentKind::Codex, "PreToolUse", Some("ExitPlanMode")), Some(HookSignal::Working));
        assert_eq!(c("PermissionRequest", None), Some(HookSignal::NeedsInput));
        assert_eq!(c("Notification", Some("permission_prompt")), Some(HookSignal::NeedsInput));
        assert_eq!(c("Notification", Some("idle_prompt")), Some(HookSignal::TurnDone));
        assert_eq!(c("Notification", Some("auth_success")), None);
        assert_eq!(c("Notification", None), None);
        assert_eq!(c("Stop", None), Some(HookSignal::TurnDone));
        assert_eq!(c("SessionEnd", None), Some(HookSignal::SessionEnd));
        assert_eq!(c("FileChanged", None), None);
    }

    #[test]
    fn other_agents() {
        assert_eq!(
            classify(AgentKind::Codex, "notify", Some("agent-turn-complete")),
            Some(HookSignal::TurnDone)
        );
        assert_eq!(
            classify(AgentKind::Codex, "PermissionRequest", None),
            Some(HookSignal::NeedsInput)
        );
        assert_eq!(
            classify(AgentKind::Gemini, "AfterAgent", None),
            Some(HookSignal::TurnDone)
        );
        assert_eq!(
            classify(AgentKind::OpenCode, "permission.asked", None),
            Some(HookSignal::NeedsInput)
        );
        assert_eq!(
            classify(AgentKind::OpenCode, "session.status", Some("busy")),
            Some(HookSignal::Working)
        );
        assert_eq!(
            classify(AgentKind::Custom, "needs-input", None),
            Some(HookSignal::NeedsInput)
        );
    }

    #[test]
    fn opencode_errors_are_categories_not_provider_payloads() {
        let agent = AgentKind::OpenCode;
        for (status, category) in [(401, "authentication"), (402, "billing"), (403, "forbidden"),
            (404, "not_found"), (429, "rate_limit"), (503, "service"), (400, "provider")]
        {
            let event = json!({"sessionID":"ses_one", "message":"private top level", "type":"private",
                "error":{"name":"APIError","data":{"statusCode":status,"message":"private key",
                    "responseBody":"private body", "responseHeaders":{"Authorization":"private"}}}});
            let (kind, report, session, cwd) = extract(agent, "session.error", &event);
            assert_eq!(kind.as_deref(), Some(category));
            assert_eq!(classify(agent, "session.error", kind.as_deref()), Some(HookSignal::TurnFailed));
            assert!(!report.unwrap().contains("private"));
            assert_eq!(session.as_deref(), Some("ses_one"));
            assert!(cwd.is_none());
        }
        assert_eq!(opencode_error(&json!({"error":{"name":"ProviderAuthError"}})), "authentication");
        assert_eq!(opencode_error(&json!({"error":{"data":{"message":"Authentication Fails, Your api key: **** is invalid"}}})), "authentication");
    }

    #[test]
    fn extracts_only_what_is_needed() {
        let p = json!({
            "session_id": "abc",
            "transcript_path": "/secret/transcript.jsonl",
            "cwd": "/repo",
            "hook_event_name": "PermissionRequest",
            "tool_name": "Bash",
            "tool_input": {"command": "rm -rf target\n  && cargo build"}
        });
        let (kind, msg, session, cwd) = extract(AgentKind::Claude, "PermissionRequest", &p);
        assert_eq!(kind, None);
        assert_eq!(msg.as_deref(), Some("Bash: rm -rf target && cargo build"));
        assert_eq!(session.as_deref(), Some("abc"));
        assert_eq!(cwd.as_deref(), Some("/repo"));

        let n = json!({"notification_type": "permission_prompt", "message": "Claude needs your permission to use Bash"});
        let (kind, msg, ..) = extract(AgentKind::Claude, "Notification", &n);
        assert_eq!(kind.as_deref(), Some("permission_prompt"));
        assert_eq!(msg.as_deref(), Some("Claude needs your permission to use Bash"));

        let codex = json!({"type": "agent-turn-complete", "thread-id": "t1", "last-assistant-message": "x".repeat(1000)});
        let (kind, msg, session, _) = extract(AgentKind::Codex, "notify", &codex);
        assert_eq!(kind.as_deref(), Some("agent-turn-complete"));
        assert_eq!(msg.unwrap().chars().count(), MAX_MESSAGE);
        assert_eq!(session.as_deref(), Some("t1"));
    }

    #[test]
    fn plans_and_questions_say_what_they_ask() {
        let plan = json!({
            "tool_name": "ExitPlanMode",
            "tool_input": {"plan": "\n# Claude gets its own Zen window\n\n## Context\n..."}
        });
        let (kind, msg, ..) = extract(AgentKind::Claude, "PreToolUse", &plan);
        assert_eq!(kind.as_deref(), Some("ExitPlanMode"));
        assert_eq!(msg.as_deref(), Some("Plan: Claude gets its own Zen window"));
        let ask = json!({
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{"question": "Which database?", "options": []}]}
        });
        let (kind, msg, ..) = extract(AgentKind::Claude, "PreToolUse", &ask);
        assert_eq!(kind.as_deref(), Some("AskUserQuestion"));
        assert_eq!(msg.as_deref(), Some("Which database?"));
        // Other tools: their name, nothing to show.
        let bash = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
        let (kind, msg, ..) = extract(AgentKind::Claude, "PreToolUse", &bash);
        assert_eq!((kind.as_deref(), msg), (Some("Bash"), None));
    }

    #[test]
    fn antigravity_events_and_extract() {
        let c = |e, k| classify(AgentKind::Antigravity, e, k);
        assert_eq!(c("SessionStart", None), Some(HookSignal::SessionStart));
        assert_eq!(c("PreInvocation", None), Some(HookSignal::Working));
        assert_eq!(c("PreToolUse", Some("run_command")), Some(HookSignal::Working));
        assert_eq!(c("PreToolUse", Some("ask_question")), Some(HookSignal::NeedsInput));
        assert_eq!(c("PostToolUse", None), Some(HookSignal::Working));
        assert_eq!(c("Stop", None), Some(HookSignal::TurnDone));

        let ask = json!({
            "conversationId": "conv-123",
            "cwd": "/repo",
            "lastUserInput": "Open localhost:3000",
            "toolCall": {
                "name": "ask_question",
                "args": {"questions": [{"question": "Deploy now?"}]}
            }
        });
        let (kind, msg, session, cwd) = extract(AgentKind::Antigravity, "PreToolUse", &ask);
        assert_eq!(kind.as_deref(), Some("ask_question"));
        assert_eq!(msg.as_deref(), Some("Deploy now?"));
        assert_eq!(session.as_deref(), Some("conv-123"));
        assert_eq!(cwd.as_deref(), Some("/repo"));
        assert_eq!(
            prompt(AgentKind::Antigravity, "PreInvocation", &ask).as_deref(),
            Some("Open localhost:3000")
        );
    }
}
