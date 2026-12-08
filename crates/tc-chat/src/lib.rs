//! Structured native chat drivers and Chat <-> Terminal handoff guard for TernaryCode.
//!
//! Supported protocols:
//! - **Claude Code**: bidirectional NDJSON (`stream-json`) with `control_request` approvals & models.
//! - **Codex**: native JSON-RPC 2.0 (`codex app-server`) with live `model/list`, steer & approvals.
//! - **Antigravity CLI (`agy acp`)**, **OpenCode (`opencode acp`)**, **Gemini CLI (`gemini --acp`)**,
//!   and **Custom ACP**: standard ACP v1 JSON-RPC 2.0 over stdio.

pub mod drivers;
pub mod handoff;
pub mod model;
pub mod transcript;
pub mod transport;

pub use drivers::{DriverHandle, spawn_driver};
pub use handoff::{
    HandoffGuard, SwitchDecision, terminal_handoff_command, terminal_handoff_command_with_config,
};
pub use model::{
    AcpMcpServer, ApprovalDecision, ApprovalOption, ChatAgentConfig, ChatAttachment, ChatCommand,
    ChatEvent, ChatItem, ContextUsage, ModeOption, ModelOption, PendingApproval, PendingQuestion,
    PlanStep, PlanStepStatus, ProviderCapabilities, QuestionItem, QuestionOption,
    QuestionSubmitMode, SessionSettings, SlashCommand, ToolKind, ToolStatus, TurnMetrics,
    TurnState, classify_tool, default_program, detect_mime_type, diff_line_counts,
    effort_full_label, effort_meter_level, effort_short_label, encode_base64, fallback_models,
    fallback_modes, format_cost_usd, format_duration_ms, format_tokens, parse_markdown_questions,
    parse_plan_steps_json, parse_questions_json, read_attachment_base64, resolve_effort,
    resolve_mode_id, resolve_model_id,
};
pub use transcript::{
    extract_session_settings, hydrate_session, list_opencode_sessions, parse_tui_screen_settings,
};
pub use transport::{merge_user_path, seed_user_path, split_command_line};

#[cfg(all(test, unix))]
mod integration_tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{Value, json};
    use tc_core::agent::AgentKind;

    use super::*;

    fn write_mock_script(dir: &std::path::Path, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path.to_string_lossy().to_string()
    }

    async fn wait_for<F: Fn(&[ChatEvent]) -> bool>(events: &Arc<Mutex<Vec<ChatEvent>>>, pred: F) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if pred(&events.lock().unwrap()) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for event; seen: {:?}",
                events.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn claude_driver_streams_approvals_and_results() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-claude",
            r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    msg = json.loads(line)
    t = msg.get("type")
    if t == "control_request" and msg["request"]["subtype"] == "initialize":
        print(json.dumps({"type":"system","subtype":"init","session_id":"ses_mock_claude"}), flush=True)
        print(json.dumps({
            "type":"control_response",
            "response":{
                "subtype":"success",
                "request_id":msg["request_id"],
                "response":{
                    "models":[{"value":"opus","displayName":"Opus 5.5","supportedEffortLevels":["low","high","max"]}],
                    "current_permission_mode":"acceptEdits"
                }
            }
        }), flush=True)
    elif t == "user":
        print(json.dumps({"type":"control_request","request_id":"perm_1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo test"}}}), flush=True)
    elif t == "control_response":
        print(json.dumps({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"checking..."}}}), flush=True)
        print(json.dumps({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"All green!"}}}), flush=True)
        print(json.dumps({"type":"result","is_error":False,"session_id":"ses_mock_claude","duration_ms":1420,"total_cost_usd":0.012,"usage":{"input_tokens":500,"cache_read_input_tokens":1200,"output_tokens":80},"modelUsage":{"opus":{"contextWindow":200000}}}), flush=True)
"#,
        );

        let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_c = Arc::clone(&events);
        let handle = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Claude,
                program: script,
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![AcpMcpServer {
                    name: "ternarycode".into(),
                    command: "/usr/local/bin/ternarycode-hook".into(),
                    args: vec!["mcp".into(), "antigravity".into()],
                    env: vec![
                        ("TERNARYCODE_SOCK".into(), "/tmp/tc.sock".into()),
                        ("TERNARYCODE_PANE".into(), "7".into()),
                        ("TERNARYCODE_TOKEN".into(), "tok".into()),
                    ],
                }],
                resume_session_id: None,
                model: None,
                effort: None,
                mode: None,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        handle.send(ChatCommand::SendPrompt {
            text: "run tests".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: None,
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(_)))).await;
        handle.send(ChatCommand::RespondApproval {
            request_id: "perm_1".into(),
            decision: ApprovalDecision::AllowOnce,
            option_id: Some("allow".into()),
            raw_input: json!({"command": "cargo test"}),
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        let snapshot = events.lock().unwrap().clone();
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TextDelta(t) if t == "All green!")));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::ThinkingDelta(t) if t == "checking...")));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::UsageUpdated(u) if u.window_tokens == 200_000)));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { usage: Some(m), .. } if m.duration_ms == Some(1420) && m.total_tokens == 1780)));
        handle.shutdown();
    }

    #[tokio::test]
    async fn codex_driver_lists_models_starts_thread_and_approves() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-codex",
            r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"id":rid,"result":{"userAgent":"codex-mock"}}), flush=True)
    elif m == "model/list":
        print(json.dumps({"id":rid,"result":{"data":[{"id":"gpt-6-luna","displayName":"GPT-6-Luna","supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}]}]}}), flush=True)
    elif m == "thread/start":
        print(json.dumps({"id":rid,"result":{"thread":{"id":"thr_mock_1"}}}), flush=True)
    elif m == "turn/start":
        print(json.dumps({"method":"turn/started","params":{"turn":{"id":"turn_1"}}}), flush=True)
        print(json.dumps({"id":99,"method":"item/commandExecution/requestApproval","params":{"command":"cargo clippy","cwd":"/tmp"}}), flush=True)
    elif rid == 99 and "result" in msg:
        print(json.dumps({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"totalTokens":15851,"inputTokens":15844,"cachedInputTokens":7296,"outputTokens":7,"reasoningOutputTokens":0},"last":{"totalTokens":15851,"inputTokens":15844,"cachedInputTokens":7296,"outputTokens":7,"reasoningOutputTokens":0},"modelContextWindow":258400}}}), flush=True)
        print(json.dumps({"method":"item/agentMessage/delta","params":{"delta":"Clippy passed."}}), flush=True)
        print(json.dumps({"method":"turn/completed","params":{"turn":{"id":"turn_1","status":"completed","durationMs":3879}}}), flush=True)
"#,
        );

        let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_c = Arc::clone(&events);
        let handle = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Codex,
                program: script,
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![AcpMcpServer {
                    name: "ternarycode".into(),
                    command: "/usr/local/bin/ternarycode-hook".into(),
                    args: vec!["mcp".into(), "antigravity".into()],
                    env: vec![
                        ("TERNARYCODE_SOCK".into(), "/tmp/tc.sock".into()),
                        ("TERNARYCODE_PANE".into(), "7".into()),
                        ("TERNARYCODE_TOKEN".into(), "tok".into()),
                    ],
                }],
                resume_session_id: None,
                model: None,
                effort: None,
                mode: None,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { models, .. } if models[0].id == "gpt-6-luna"))).await;
        handle.send(ChatCommand::SendPrompt {
            text: "check clippy".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: None,
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(_)))).await;
        handle.send(ChatCommand::RespondApproval {
            request_id: "99".into(),
            decision: ApprovalDecision::AllowOnce,
            option_id: None,
            raw_input: Value::Null,
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        let snapshot = events.lock().unwrap().clone();
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::SessionId(s) if s == "thr_mock_1")));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TextDelta(t) if t == "Clippy passed.")));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::UsageUpdated(u) if u.used_tokens == 15_851 && u.window_tokens == 258_400)));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { usage: Some(m), .. } if m.duration_ms == Some(3879) && m.total_tokens == 15_851)));
        handle.shutdown();
    }

    #[tokio::test]
    async fn acp_driver_handles_agy_and_opencode_config_options_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-acp",
            r#"#!/usr/bin/env python3
import json, sys
pending_prompt_id = None
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True}}}), flush=True)
    elif m == "session/new":
        mcps = msg.get("params", {}).get("mcpServers", [])
        assert len(mcps) == 1 and mcps[0]["name"] == "ternarycode" and mcps[0]["args"] == ["mcp", "antigravity"], f"bad mcpServers: {mcps}"
        assert any(e["name"] == "TERNARYCODE_SOCK" and e["value"] == "/tmp/tc.sock" for e in mcps[0]["env"]), f"bad mcp env: {mcps}"
        print(json.dumps({
            "jsonrpc":"2.0","id":rid,
            "result":{
                "sessionId":"acp_ses_42",
                "configOptions":[
                    {"id":"model","category":"model","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon","name":"Gemini 4 Neon"}]},
                    {"id":"thought_level","category":"thought_level","currentValue":"high","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]},
                    {"id":"mode","category":"mode","currentValue":"accept-edits","options":[{"value":"accept-edits","name":"Accept edits"}]}
                ]
            }
        }), flush=True)
    elif m == "session/prompt":
        pending_prompt_id = rid
        print(json.dumps({"jsonrpc":"2.0","id":77,"method":"session/request_permission","params":{"toolCall":{"title":"Run test","rawInput":{"command":"cargo test"}},"options":[{"optionId":"allow_once","name":"Allow","kind":"allow_once"},{"optionId":"reject_once","name":"Deny","kind":"reject_once"}]}}), flush=True)
    elif rid == 77 and "result" in msg:
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp_ses_42","update":{"sessionUpdate":"usage_update","used":11927,"size":1048576}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp_ses_42","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP works!"}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":pending_prompt_id,"result":{"stopReason":"end_turn","usage":{"inputTokens":2000,"outputTokens":250,"cachedReadTokens":9000,"thoughtTokens":120,"totalTokens":11250}}}), flush=True)
"#,
        );

        let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_c = Arc::clone(&events);
        let handle = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Antigravity,
                program: script,
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![AcpMcpServer {
                    name: "ternarycode".into(),
                    command: "/usr/local/bin/ternarycode-hook".into(),
                    args: vec!["mcp".into(), "antigravity".into()],
                    env: vec![
                        ("TERNARYCODE_SOCK".into(), "/tmp/tc.sock".into()),
                        ("TERNARYCODE_PANE".into(), "7".into()),
                        ("TERNARYCODE_TOKEN".into(), "tok".into()),
                    ],
                }],
                resume_session_id: None,
                model: None,
                effort: None,
                mode: None,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { session_id: Some(s), efforts, .. } if s == "acp_ses_42" && efforts.len() == 2))).await;
        handle.send(ChatCommand::SendPrompt {
            text: "hello acp".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: None,
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(_)))).await;
        handle.send(ChatCommand::RespondApproval {
            request_id: "77".into(),
            decision: ApprovalDecision::AllowOnce,
            option_id: Some("allow_once".into()),
            raw_input: Value::Null,
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        let snapshot = events.lock().unwrap().clone();
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TextDelta(t) if t == "ACP works!")));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::UsageUpdated(u) if u.used_tokens == 11_927 && u.window_tokens == 1_048_576)));
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { usage: Some(m), .. } if m.total_tokens == 11_250 && m.thought_tokens == 120)));
        handle.shutdown();
    }

    #[tokio::test]
    async fn codex_driver_queues_early_prompt_until_thread_resume_completes() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-codex-resume",
            r#"#!/usr/bin/env python3
import json, sys, time
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        time.sleep(0.12)
        print(json.dumps({"id":rid,"result":{"server":"mock-codex"}}), flush=True)
    elif m == "model/list":
        print(json.dumps({"id":rid,"result":{"models":[{"id":"gpt-6-luna","label":"GPT-6 Luna","efforts":["high"]}]}}), flush=True)
    elif m == "skills/list":
        print(json.dumps({"id":rid,"result":{"data":[]}}), flush=True)
    elif m == "thread/start":
        raise SystemExit("BUG: thread/start called instead of thread/resume!")
    elif m == "thread/resume":
        tid = msg["params"]["threadId"]
        print(json.dumps({"id":rid,"result":{"thread":{"id":tid}}}), flush=True)
    elif m == "turn/start":
        tid = msg["params"]["threadId"]
        print(json.dumps({"method":"turn/started","params":{"turn":{"id":"turn_2"}}}), flush=True)
        print(json.dumps({"method":"item/agentMessage/delta","params":{"delta":f"Resumed {tid} cleanly!"}}), flush=True)
        print(json.dumps({"method":"turn/completed","params":{"turn":{"id":"turn_2","status":"completed"}}}), flush=True)
"#,
        );

        let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_c = Arc::clone(&events);
        let handle = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Codex,
                program: script,
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![],
                resume_session_id: Some("thr_existing_99".into()),
                model: None,
                effort: None,
                mode: None,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        // Send a prompt immediately BEFORE `initialize` replies (simulates typing right after switching accounts).
        handle.send(ChatCommand::SendPrompt {
            text: "continue on account 2".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: None,
        });

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        let snapshot = events.lock().unwrap().clone();
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TextDelta(t) if t == "Resumed thr_existing_99 cleanly!")));
        handle.shutdown();
    }

    #[tokio::test]
    async fn acp_driver_reloads_same_session_and_queues_early_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-acp-reload",
            r#"#!/usr/bin/env python3
import json, sys, time
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        time.sleep(0.08)
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True}}}), flush=True)
    elif m == "session/new":
        raise SystemExit("BUG: session/new called instead of session/load!")
    elif m == "session/load":
        sid = msg["params"]["sessionId"]
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":sid}}), flush=True)
    elif m == "session/prompt":
        sid = msg["params"]["sessionId"]
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":f"Loaded {sid} seamlessly!"}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
"#,
        );

        let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_c = Arc::clone(&events);
        let handle = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Antigravity,
                program: script,
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![],
                resume_session_id: Some("agy_same_ses_7".into()),
                model: None,
                effort: None,
                mode: None,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        // Send prompt immediately before `session/load` completes.
        handle.send(ChatCommand::SendPrompt {
            text: "continue under agy2".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: None,
        });

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        let snapshot = events.lock().unwrap().clone();
        assert!(snapshot.iter().any(|e| matches!(e, ChatEvent::TextDelta(t) if t == "Loaded agy_same_ses_7 seamlessly!")));
        handle.shutdown();
    }

    /// Real-CLI live handshake smoke test (run manually via `cargo test -p tc-chat -- --ignored --nocapture`).
    /// Verifies `Ready` + live model/effort/mode discovery against actual installed `claude`, `codex`,
    /// `agy`, and `opencode` binaries without invoking any billable LLM prompt.
    #[tokio::test]
    #[ignore]
    async fn live_installed_clis_complete_handshake_cleanly() {
        let cwd = std::env::current_dir().unwrap();
        let path_env = std::env::var("PATH").unwrap_or_default();
        for (agent, prog) in [
            (AgentKind::Claude, "claude"),
            (AgentKind::Codex, "codex"),
            (AgentKind::Antigravity, "agy"),
            (AgentKind::OpenCode, "opencode"),
        ] {
            let mut env = BTreeMap::new();
            env.insert("PATH".into(), path_env.clone());
            let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
            let ev_c = Arc::clone(&events);
            let handle = spawn_driver(
                &tokio::runtime::Handle::current(),
                ChatAgentConfig {
                    agent,
                    program: prog.into(),
                    extra_args: vec![],
                    cwd: cwd.clone(),
                    env,
                    unset_env: vec![],
                    mcp_servers: vec![],
                    resume_session_id: None,
                    model: None,
                    effort: None,
                    mode: None,
                },
                move |e| ev_c.lock().unwrap().push(e),
            );
            let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
            let ready = loop {
                if let Some(ev) = events
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|e| matches!(e, ChatEvent::Ready { .. }))
                    .cloned()
                {
                    break Some(ev);
                }
                if tokio::time::Instant::now() >= deadline {
                    break None;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            handle.shutdown();
            let Some(ChatEvent::Ready {
                session_id,
                models,
                current_model,
                efforts,
                current_effort,
                modes,
                current_mode,
                capabilities,
            }) = ready
            else {
                panic!(
                    "Live handshake failed for {:?} ({prog}); events: {:?}",
                    agent,
                    events.lock().unwrap()
                );
            };
            eprintln!(
                "[LIVE OK] {:?} ({}) -> sid={:?} models={} cur_model={:?} efforts={:?} cur_eff={:?} modes={} cur_mode={:?}",
                agent,
                capabilities.protocol_label,
                session_id,
                models.len(),
                current_model,
                efforts,
                current_effort,
                modes.len(),
                current_mode,
            );
            assert!(!models.is_empty(), "{agent:?} returned empty models");
        }
    }

    /// Real-CLI live handshake smoke test simulating a macOS Finder / Dock `.app` launch whose
    /// `env["PATH"]` is strictly `/usr/bin:/bin:/usr/sbin:/sbin` (missing `~/.local/bin` and
    /// `/opt/homebrew/bin`). Run via `cargo test -p tc-chat live_installed_clis_with_stripped_finder_path -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_installed_clis_with_stripped_finder_path_complete_handshake() {
        let cwd = std::env::current_dir().unwrap();
        for (agent, prog) in [
            (AgentKind::Antigravity, "agy"),
            (AgentKind::Claude, "claude"),
            (AgentKind::Codex, "codex"),
            (AgentKind::OpenCode, "opencode"),
        ] {
            let mut env = BTreeMap::new();
            // Simulate macOS Finder / launchd minimal PATH!
            env.insert("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into());
            let events: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
            let ev_c = Arc::clone(&events);
            let handle = spawn_driver(
                &tokio::runtime::Handle::current(),
                ChatAgentConfig {
                    agent,
                    program: prog.into(),
                    extra_args: vec![],
                    cwd: cwd.clone(),
                    env,
                    unset_env: vec![],
                    mcp_servers: vec![],
                    resume_session_id: None,
                    model: None,
                    effort: None,
                    mode: None,
                },
                move |e| ev_c.lock().unwrap().push(e),
            );
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            let ready = loop {
                if let Some(ev) = events
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|e| matches!(e, ChatEvent::Ready { .. }))
                    .cloned()
                {
                    break Some(ev);
                }
                if tokio::time::Instant::now() >= deadline {
                    break None;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            handle.shutdown();
            let Some(ChatEvent::Ready {
                models,
                current_model,
                efforts,
                modes,
                capabilities,
                ..
            }) = ready
            else {
                panic!(
                    "Stripped Finder PATH handshake failed for {:?} ({prog}); events: {:?}",
                    agent,
                    events.lock().unwrap()
                );
            };
            eprintln!(
                "[STRIPPED PATH OK] {:?} ({}) -> models={} cur_model={:?} efforts={} modes={}",
                agent,
                capabilities.protocol_label,
                models.len(),
                current_model,
                efforts.len(),
                modes.len(),
            );
            assert!(!models.is_empty(), "{agent:?} returned empty models");
        }
    }
}
