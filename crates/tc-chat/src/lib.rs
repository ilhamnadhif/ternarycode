//! Structured native chat drivers and Chat <-> Terminal handoff guard for TernaryCode.
//!
//! Supported protocols:
//! - **Claude Code**: bidirectional NDJSON (`stream-json`) with `control_request` approvals & models.
//! - **Codex**: native JSON-RPC 2.0 (`codex app-server`) with live `model/list`, steer & approvals.
//! - **Antigravity CLI**: ACP over stdio (`agy acp`).

pub mod drivers;
pub mod handoff;
pub mod model;
pub mod transcript;
pub mod transport;

pub use drivers::{DriverHandle, interactive, spawn_driver, supported};
pub use handoff::{
    HandoffGuard, SwitchDecision, terminal_handoff_command, terminal_handoff_command_with_config,
};
pub use model::{
    AcpMcpServer, ApprovalDecision, ApprovalOption, ChatAgentConfig, ChatAttachment, ChatCommand,
    ChatEvent, ChatItem, ContextUsage, ModeOption, ModelOption, PendingApproval, PendingQuestion,
    PlanStep, PlanStepStatus, ProviderCapabilities, QuestionItem, QuestionOption,
    QuestionSubmitMode, SessionSettings, SlashCommand, ToolKind, ToolStatus, TurnMetrics,
    TurnState, bypass_mode_id, classify_tool, default_program, detect_mime_type,
    diff_line_counts, effort_full_label, effort_meter_level, effort_meter_size, effort_short_label, encode_base64,
    ensure_bypass_mode_option, fallback_models, fallback_modes, format_cost_usd,
    format_duration_ms, format_tokens, is_bypass_mode, parse_markdown_questions,
    parse_plan_steps_json, parse_questions_json, read_attachment_base64, resolve_effort,
    hydrogen_alias_unambiguous, resolve_mode_id, resolve_model_id,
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
    async fn failed_resume_never_starts_a_fresh_thread_or_replays_the_pending_turn() {
        for agent in [AgentKind::Codex, AgentKind::Antigravity] {
            let dir = tempfile::tempdir().unwrap();
            let script = write_mock_script(dir.path(), "provider", r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get("method")
    with open("requests", "a") as log:
        print(method, file=log)
    if method in ("session/load", "thread/resume"):
        print(json.dumps({"id":req["id"],"error":{"message":"session missing"}}),flush=True)
    elif "id" in req:
        print(json.dumps({"id":req["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True}}}),flush=True)
"#);
            let events = Arc::new(Mutex::new(Vec::new()));
            let out = Arc::clone(&events);
            let handle = spawn_driver(&tokio::runtime::Handle::current(), ChatAgentConfig {
                agent, program: script, extra_args: Vec::new(), cwd: dir.path().to_owned(),
                env: BTreeMap::new(), unset_env: Vec::new(), mcp_servers: Vec::new(),
                resume_session_id: Some("saved-thread".into()), model: None, effort: None,
                mode: None, bypass_permissions: false,
            }, move |e| out.lock().unwrap().push(e));
            assert!(handle.send(ChatCommand::SendPrompt {
                human_input: false,
                no_approval: false,
                text: "queued".into(), attachments: Vec::new(), model: None, effort: None, mode: None,
            }));
            wait_for(&events, |v| v.iter().any(|e| matches!(e, ChatEvent::Exited { .. }))).await;
            assert!(events.lock().unwrap().iter().any(|e| matches!(e, ChatEvent::Error(msg) if msg.contains("session missing"))));
            let requests = std::fs::read_to_string(dir.path().join("requests")).unwrap();
            assert!(!requests.lines().any(|line| matches!(line, "session/new" | "thread/start" | "session/prompt" | "turn/start")));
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
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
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
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { models, .. } if models[0].id == "gpt-6-luna"))).await;
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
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
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { session_id: Some(s), efforts, .. } if s == "acp_ses_42" && efforts.len() == 2))).await;
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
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
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        // Send a prompt immediately BEFORE `initialize` replies (simulates typing right after switching accounts).
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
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
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        // Send prompt immediately before `session/load` completes.
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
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

    #[tokio::test]
    async fn codex_driver_restricts_sandbox_until_explicit_bypass() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("codex_rpc_log.jsonl");
        let log_str = log_path.to_string_lossy().to_string();
        let script = write_mock_script(
            dir.path(),
            "fake-codex-sandbox",
            &format!(
                r#"#!/usr/bin/env python3
import json, sys
log_path = {log_str:?}
turn_n = 0
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m in ("thread/start", "turn/start"):
        with open(log_path, "a") as f:
            f.write(json.dumps({{"method": m, "params": msg.get("params")}}) + "\n")
    if m == "initialize":
        print(json.dumps({{"id": rid, "result": {{"userAgent": "codex-mock"}}}}), flush=True)
    elif m == "model/list":
        print(json.dumps({{"id": rid, "result": {{"data": [{{"id": "gpt-6-luna", "displayName": "GPT-6-Luna", "supportedReasoningEfforts": [{{"reasoningEffort": "low"}}]}}]}}}}), flush=True)
    elif m == "skills/list":
        print(json.dumps({{"id": rid, "result": {{"data": []}}}}), flush=True)
    elif m == "thread/start":
        print(json.dumps({{"id": rid, "result": {{"thread": {{"id": "thr_sb_1"}}}}}}), flush=True)
    elif m == "turn/start":
        turn_n += 1
        tid = f"turn_{{turn_n}}"
        print(json.dumps({{"method": "turn/started", "params": {{"turn": {{"id": tid}}}}}}), flush=True)
        print(json.dumps({{"method": "item/agentMessage/delta", "params": {{"itemId": f"msg_{{turn_n}}", "delta": f"ok-{{turn_n}}"}}}}), flush=True)
        print(json.dumps({{"method": "turn/completed", "params": {{"turn": {{"id": tid, "status": "completed"}}}}}}), flush=True)
"#
            ),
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
                resume_session_id: None,
                model: None,
                effort: None,
                mode: Some("on-request".into()),
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;

        for (idx, mode) in [(1usize, "on-request"), (2, "plan"), (3, "never"), (4, "untrusted"), (5, "plan"), (6, "on-request"), (7, "on-request")] {
            handle.send(ChatCommand::SendPrompt {
                human_input: false,
                no_approval: matches!(idx, 5 | 6),
                text: format!("turn {idx}"),
                attachments: vec![],
                model: None,
                effort: None,
                mode: Some(mode.into()),
            });
            wait_for(&events, |evs| {
                evs.iter()
                    .filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))
                    .count()
                    >= idx
            })
            .await;
        }
        handle.shutdown();

        let records: Vec<Value> = std::fs::read_to_string(&log_path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let thread_start = records.iter().find(|r| r["method"] == "thread/start").unwrap();
        assert_eq!(thread_start["params"]["sandbox"], "workspace-write");
        assert_eq!(thread_start["params"]["approvalPolicy"], "on-request");

        let turns: Vec<&Value> = records.iter().filter(|r| r["method"] == "turn/start").collect();
        assert_eq!(turns.len(), 7);
        assert_eq!(turns[0]["params"]["sandboxPolicy"]["type"], "workspaceWrite");
        assert_eq!(turns[0]["params"]["approvalPolicy"], "on-request");
        assert_eq!(turns[1]["params"]["sandboxPolicy"]["type"], "readOnly");
        assert_eq!(turns[1]["params"]["collaborationMode"]["mode"], "plan");
        assert_eq!(turns[2]["params"]["sandboxPolicy"]["type"], "dangerFullAccess");
        assert_eq!(turns[2]["params"]["approvalPolicy"], "never");
        assert_eq!(turns[2]["params"]["collaborationMode"]["mode"], "default");
        assert_eq!(turns[3]["params"]["sandboxPolicy"]["type"], "workspaceWrite");
        assert_eq!(turns[3]["params"]["approvalPolicy"], "untrusted");
        assert_eq!(turns[4]["params"]["approvalPolicy"], "never");
        assert_eq!(turns[4]["params"]["sandboxPolicy"]["type"], "readOnly");
        assert_eq!(turns[5]["params"]["approvalPolicy"], "never");
        assert_eq!(turns[5]["params"]["sandboxPolicy"], json!({"type":"workspaceWrite","networkAccess":false}));
        assert_eq!(turns[6]["params"]["approvalPolicy"], "on-request");
    }

    #[tokio::test]
    async fn codex_driver_separates_consecutive_agent_messages_and_synthesizes_tool_completed_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-codex-items",
            r#"#!/usr/bin/env python3
import json, sys
turn_n = 0
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"id": rid, "result": {"userAgent": "codex-mock"}}), flush=True)
    elif m == "model/list":
        print(json.dumps({"id": rid, "result": {"data": [{"id": "gpt-6-luna", "displayName": "GPT-6-Luna", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]}}), flush=True)
    elif m == "skills/list":
        print(json.dumps({"id": rid, "result": {"data": []}}), flush=True)
    elif m == "thread/start":
        print(json.dumps({"id": rid, "result": {"thread": {"id": "thr_items_1"}}}), flush=True)
    elif m == "turn/start":
        turn_n += 1
        if turn_n == 1:
            # Two agentMessage items with different itemIds and NO item/started for the second one
            print(json.dumps({"method": "turn/started", "params": {"turn": {"id": "t1"}}}), flush=True)
            print(json.dumps({"method": "item/started", "params": {"item": {"type": "agentMessage", "id": "m1"}}}), flush=True)
            print(json.dumps({"method": "item/agentMessage/delta", "params": {"itemId": "m1", "delta": "I'll run git pull on the current branch."}}), flush=True)
            print(json.dumps({"method": "item/completed", "params": {"item": {"type": "agentMessage", "id": "m1", "text": "I'll run git pull on the current branch."}}}), flush=True)
            print(json.dumps({"method": "item/agentMessage/delta", "params": {"itemId": "m2", "delta": "git pull succeeded."}}), flush=True)
            print(json.dumps({"method": "item/completed", "params": {"item": {"type": "agentMessage", "id": "m2", "text": "git pull succeeded."}}}), flush=True)
            print(json.dumps({"method": "turn/completed", "params": {"turn": {"id": "t1", "status": "completed"}}}), flush=True)
        else:
            # commandExecution arriving ONLY via item/completed (no item/started) + functionCallOutput
            print(json.dumps({"method": "turn/started", "params": {"turn": {"id": "t2"}}}), flush=True)
            print(json.dumps({"method": "item/agentMessage/delta", "params": {"itemId": "m3", "delta": "Running pull."}}), flush=True)
            print(json.dumps({"method": "item/completed", "params": {"item": {"type": "commandExecution", "id": "cmd_1", "command": "git pull", "exitCode": 1, "status": "failed", "aggregatedOutput": "fatal: read-only"}}}), flush=True)
            print(json.dumps({"method": "item/completed", "params": {"item": {"type": "functionCallOutput", "id": "fco_1", "name": "exec", "output": [{"type": "input_text", "text": "done"}]}}}), flush=True)
            print(json.dumps({"method": "item/completed", "params": {"item": {"type": "functionCallOutput", "id": "fco_skip", "name": "request_user_input", "output": "ok"}}}), flush=True)
            print(json.dumps({"method": "item/agentMessage/delta", "params": {"itemId": "m4", "delta": "Done checking."}}), flush=True)
            print(json.dumps({"method": "turn/completed", "params": {"turn": {"id": "t2", "status": "completed"}}}), flush=True)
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
                resume_session_id: None,
                model: None,
                effort: None,
                mode: Some("never".into()),
                bypass_permissions: false,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;

        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "git pull".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("never".into()),
        });
        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        let t1_text: String = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                ChatEvent::TextDelta(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            t1_text,
            "I'll run git pull on the current branch.\n\ngit pull succeeded."
        );

        let before_t2 = events.lock().unwrap().len();
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "git pull again".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("never".into()),
        });
        wait_for(&events, |evs| {
            evs.iter()
                .filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))
                .count()
                >= 2
        })
        .await;
        let t2_events = events.lock().unwrap()[before_t2..].to_vec();
        assert!(t2_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStarted { call_id, title, target, .. }
                if call_id == "cmd_1" && title == "Ran" && target == "git pull"
        )));
        assert!(t2_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolCompleted { call_id, status: ToolStatus::Error, output: Some(o), .. }
                if call_id == "cmd_1" && o == "fatal: read-only"
        )));
        assert!(t2_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStarted { call_id, title, .. }
                if call_id == "fco_1" && title == "Ran"
        )));
        assert!(t2_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolCompleted { call_id, status: ToolStatus::Done, output: Some(o), .. }
                if call_id == "fco_1" && o == "done"
        )));
        assert!(!t2_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStarted { call_id, .. } if call_id == "fco_skip"
        )));
        // After a tool call broke the assistant block, the next text delta must NOT start with `\n\n`.
        let last_text = t2_events
            .iter()
            .rev()
            .find_map(|e| match e {
                ChatEvent::TextDelta(s) => Some(s.as_str()),
                _ => None,
            })
            .unwrap();
        assert_eq!(last_text, "Done checking.");
        assert!(!t2_events.iter().any(|e| matches!(e, ChatEvent::TextDelta(s) if s == "\n\n")));
        handle.shutdown();
    }

    #[tokio::test]
    async fn opencode_requires_a_terminal_instead_of_a_native_handshake() {
        assert!(!supported(AgentKind::OpenCode));
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = spawn_driver(&tokio::runtime::Handle::current(), ChatAgentConfig {
            agent: AgentKind::OpenCode, program: "opencode".into(),
            extra_args: vec![], cwd: dir.path().to_owned(), env: BTreeMap::new(),
            unset_env: vec![], mcp_servers: vec![], resume_session_id: None,
            model: None, effort: None, mode: None, bypass_permissions: false,
        }, move |event| { let _ = tx.send(event); });
        let event = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap();
        assert!(matches!(event, Some(ChatEvent::Error(msg)) if msg.contains("requires a terminal")));
        handle.shutdown();
    }

    /// Real-CLI live handshake smoke test (run manually via `cargo test -p tc-chat -- --ignored --nocapture`).
    /// Verifies `Ready` + live model/effort/mode discovery against actual installed `claude`, `codex`,
    /// and `agy` binaries without invoking any billable LLM prompt.
    #[tokio::test]
    #[ignore]
    async fn live_installed_clis_complete_handshake_cleanly() {
        let cwd = std::env::current_dir().unwrap();
        let path_env = std::env::var("PATH").unwrap_or_default();
        for (agent, prog) in [
            (AgentKind::Claude, "claude"),
            (AgentKind::Codex, "codex"),
            (AgentKind::Antigravity, "agy"),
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
                    bypass_permissions: false,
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
                    bypass_permissions: false,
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

    #[tokio::test]
    async fn claude_driver_bypass_mode_auto_approves_tools_except_questions() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-claude-bypass",
            r#"#!/usr/bin/env python3
import json, sys

argv = sys.argv[1:]
assert "--allow-dangerously-skip-permissions" in argv, f"missing allow flag: {argv}"
assert "--dangerously-skip-permissions" in argv, f"missing bypass flag: {argv}"
assert "--permission-mode" in argv and "bypassPermissions" in argv, f"missing mode flag: {argv}"

saw_plan_switch = False

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mtype = msg.get("type")
    if mtype == "control_request":
        req = msg.get("request", {})
        subtype = req.get("subtype")
        rid = msg.get("request_id")
        if subtype == "initialize":
            print(json.dumps({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": rid,
                    "response": {
                        "commands": [],
                        "models": [{"value": "sonnet", "displayName": "Sonnet", "description": "Default"}],
                        "account": {},
                    },
                },
            }), flush=True)
        elif subtype == "set_permission_mode":
            if req.get("mode") == "plan":
                saw_plan_switch = True
            print(json.dumps({
                "type": "control_response",
                "response": {"subtype": "success", "request_id": rid, "response": {"mode": req.get("mode")}},
            }), flush=True)
    elif mtype == "user":
        print(json.dumps({"type": "system", "subtype": "init", "session_id": "cl_bypass_1"}), flush=True)
        if not saw_plan_switch:
            # 1) Tool permission -> must be auto-approved in bypass mode with updatedPermissions preserved
            print(json.dumps({
                "type": "control_request",
                "request_id": "perm_bash_1",
                "request": {
                    "subtype": "can_use_tool",
                    "tool_name": "Bash",
                    "input": {"command": "cargo test"},
                    "permission_suggestions": [{"type": "addRules", "behavior": "allow"}],
                },
            }), flush=True)
        else:
            # 3) Plan mode -> bypass MUST be off, so Write triggers ApprovalRequested
            print(json.dumps({
                "type": "control_request",
                "request_id": "perm_write_plan",
                "request": {
                    "subtype": "can_use_tool",
                    "tool_name": "Write",
                    "input": {"file_path": "/tmp/plan.md"},
                },
            }), flush=True)
    elif mtype == "control_response":
        resp = msg.get("response", {})
        rid = resp.get("request_id")
        payload = resp.get("response", {})
        if rid == "perm_bash_1":
            assert payload.get("behavior") == "allow", f"expected auto-allow: {msg}"
            assert payload.get("updatedPermissions"), f"expected updatedPermissions preserved: {msg}"
            # 2) AskUserQuestion MUST remain interactive even during bypass!
            print(json.dumps({
                "type": "control_request",
                "request_id": "ask_q_1",
                "request": {
                    "subtype": "can_use_tool",
                    "tool_name": "AskUserQuestion",
                    "input": {
                        "questions": [{
                            "question": "Deploy now?",
                            "header": "Confirm",
                            "options": [{"label": "Yes", "description": "Ship"}, {"label": "No", "description": "Wait"}],
                        }]
                    },
                },
            }), flush=True)
        elif rid == "ask_q_1":
            assert payload.get("behavior") == "allow", f"expected question allow: {msg}"
            assert payload.get("updatedInput", {}).get("answers", {}).get("Deploy now?") == "Yes", f"missing answer: {msg}"
            print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "duration_ms": 20}), flush=True)
        elif rid == "perm_write_plan":
            assert payload.get("behavior") == "allow", f"expected user plan approval: {msg}"
            print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "duration_ms": 15}), flush=True)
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
                mcp_servers: vec![],
                resume_session_id: None,
                model: None,
                effort: None,
                mode: Some("bypassPermissions".into()),
                bypass_permissions: true,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "run tests".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("bypassPermissions".into()),
        });

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::QuestionRequested(_)))).await;
        assert!(
            !events.lock().unwrap().iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(_))),
            "Bash tool must be auto-approved without ApprovalRequested in Claude bypass mode"
        );

        let mut answers = BTreeMap::new();
        answers.insert("Deploy now?".into(), vec!["Yes".into()]);
        handle.send(ChatCommand::RespondQuestion {
            request_id: "ask_q_1".into(),
            answers,
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 1
        })
        .await;

        // Switching to Plan must disable bypass immediately so tools prompt again.
        handle.send(ChatCommand::SetMode("plan".into()));
        handle.send(ChatCommand::SetBypass(false));
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "draft plan".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("plan".into()),
        });
        wait_for(&events, |evs| {
            evs.iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(a) if a.request_id == "perm_write_plan"))
        })
        .await;
        handle.send(ChatCommand::RespondApproval {
            request_id: "perm_write_plan".into(),
            decision: ApprovalDecision::AllowOnce,
            option_id: None,
            raw_input: Value::Null,
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 2
        })
        .await;
        handle.shutdown();
    }

    #[tokio::test]
    async fn acp_driver_bypass_mode_passes_flag_preserves_ui_mode_and_auto_approves() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-agy-acp-bypass",
            r#"#!/usr/bin/env python3
import json, sys

argv = sys.argv[1:]
assert "acp" in argv, f"missing acp subcommand: {argv}"
assert "--dangerously-skip-permissions" in argv, f"missing bypass CLI flag: {argv}"

saw_modes = []
turn = 0

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {})

    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": rid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": True},
                "agentInfo": {"name": "FakeAgy", "version": "1.0"},
            },
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": rid,
            "result": {
                "sessionId": "conv-bypass-1",
                "models": {
                    "availableModels": [{"modelId": "gemini-4-neon", "name": "Gemini 4 Neon"}],
                    "currentModelId": "gemini-4-neon",
                },
                "modes": {
                    "availableModes": [
                        {"id": "default", "name": "Ask"},
                        {"id": "auto", "name": "Auto"},
                        {"id": "plan", "name": "Plan"},
                    ],
                    "currentModeId": "auto",
                },
            },
        }), flush=True)
    elif method == "session/set_mode":
        mode_id = params.get("modeId")
        assert mode_id != "bypass", f"UI sentinel 'bypass' must never be sent on wire to agy acp: {params}"
        saw_modes.append(mode_id)
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}), flush=True)
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "conv-bypass-1",
                "update": {"sessionUpdate": "current_mode_update", "currentModeId": mode_id},
            },
        }), flush=True)
    elif method == "session/prompt":
        turn += 1
        req_id = f"acp_perm_{turn}"
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "conv-bypass-1",
                "toolCall": {"toolCallId": f"tc_{turn}", "kind": "execute", "title": "Run shell"},
                "options": [
                    {"optionId": "reject_once", "kind": "reject_once", "name": "Reject"},
                    {"optionId": "allow_once", "kind": "allow_once", "name": "Allow once"},
                ],
            },
        }), flush=True)
        globals()[f"pending_prompt_{turn}"] = rid
    elif "result" in msg and str(msg.get("id", "")).startswith("acp_perm_"):
        t = int(str(msg["id"]).split("_")[-1])
        outcome = msg["result"].get("outcome", {})
        assert outcome.get("optionId") == "allow_once", f"expected allow_once: {msg}"
        prompt_rid = globals()[f"pending_prompt_{t}"]
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": prompt_rid,
            "result": {"stopReason": "end_turn"},
        }), flush=True)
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
                resume_session_id: None,
                model: None,
                effort: None,
                mode: Some("bypass".into()),
                bypass_permissions: true,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        {
            let snapshot = events.lock().unwrap();
            let ready = snapshot.iter().find_map(|e| match e {
                ChatEvent::Ready { modes, current_mode, .. } => Some((modes, current_mode)),
                _ => None,
            }).unwrap();
            assert_eq!(ready.1.as_deref(), Some("bypass"), "UI mode should stay 'bypass' despite server wire 'auto'");
            assert!(ready.0.iter().any(|m| m.id == "bypass"), "modes must include synthetic Bypass entry");
        }

        // Turn 1 in Bypass -> auto-approved with zero ApprovalRequested events.
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "run cargo test".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("bypass".into()),
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 1
        })
        .await;
        assert!(
            !events.lock().unwrap().iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(_))),
            "ACP permission request must be auto-approved in bypass mode"
        );

        // Switching to Plan must stop auto-approval immediately.
        handle.send(ChatCommand::SetMode("plan".into()));
        handle.send(ChatCommand::SetBypass(false));
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "inspect safely".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("plan".into()),
        });
        wait_for(&events, |evs| {
            evs.iter().any(|e| {
                matches!(e, ChatEvent::ApprovalRequested(a) if a.request_id.trim_matches('"') == "acp_perm_2")
            })
        })
        .await;
        let plan_req_id = events
            .lock()
            .unwrap()
            .iter()
            .find_map(|e| match e {
                ChatEvent::ApprovalRequested(a) if a.request_id.trim_matches('"') == "acp_perm_2" => {
                    Some(a.request_id.clone())
                }
                _ => None,
            })
            .unwrap();
        handle.send(ChatCommand::RespondApproval {
            request_id: plan_req_id,
            decision: ApprovalDecision::AllowOnce,
            option_id: Some("allow_once".into()),
            raw_input: Value::Null,
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 2
        })
        .await;

        // Switching Plan -> Bypass re-enables auto-approval cleanly and still translates to wire "auto".
        handle.send(ChatCommand::SetMode("bypass".into()));
        handle.send(ChatCommand::SetBypass(true));
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "resume bypass".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("bypass".into()),
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 3
        })
        .await;
        let approval_count = events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ChatEvent::ApprovalRequested(_)))
            .count();
        assert_eq!(
            approval_count, 1,
            "only Plan mode turn should emit ApprovalRequested across Bypass -> Plan -> Bypass"
        );
        handle.shutdown();
    }

    #[tokio::test]
    async fn codex_driver_bypass_mode_auto_approves_approvals_except_user_input() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_mock_script(
            dir.path(),
            "fake-codex-bypass",
            r#"#!/usr/bin/env python3
import json, sys

turn = 0

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {})

    if method == "initialize":
        print(json.dumps({"id": rid, "result": {"userAgent": "FakeCodex"}}), flush=True)
    elif method == "model/list":
        print(json.dumps({
            "id": rid,
            "result": {"data": [{"id": "gpt-6-luna", "displayName": "GPT-6 Luna", "isDefault": True, "supportedReasoningEfforts": ["medium"]}]},
        }), flush=True)
    elif method == "thread/start":
        print(json.dumps({"id": rid, "result": {"thread": {"id": "thr_bypass_1"}}}), flush=True)
    elif method == "turn/start":
        turn += 1
        print(json.dumps({"id": rid, "result": {"turn": {"id": f"t_{turn}"}}}), flush=True)
        print(json.dumps({"method": "turn/started", "params": {"turn": {"id": f"t_{turn}"}}}), flush=True)
        if turn == 1:
            assert params.get("approvalPolicy") == "never", f"expected approvalPolicy=never: {params}"
            assert params.get("sandboxPolicy", {}).get("type") == "dangerFullAccess", f"expected dangerFullAccess: {params}"
            print(json.dumps({"id": 10, "method": "item/commandExecution/requestApproval", "params": {"command": "cargo clippy"}}), flush=True)
        else:
            assert params.get("approvalPolicy") == "on-request", f"expected approvalPolicy=on-request: {params}"
            print(json.dumps({"id": 14, "method": "item/commandExecution/requestApproval", "params": {"command": "rm -rf /tmp/x"}}), flush=True)
    elif "result" in msg:
        res = msg["result"]
        if rid == 10:
            assert res.get("decision") in ("accept", "acceptForSession"), f"expected auto accept cmd: {msg}"
            print(json.dumps({"id": 11, "method": "item/fileChange/requestApproval", "params": {"reason": "Edit file"}}), flush=True)
        elif rid == 11:
            assert res.get("decision") in ("accept", "acceptForSession"), f"expected auto accept fileChange: {msg}"
            print(json.dumps({"id": 12, "method": "item/permissions/requestApproval", "params": {"reason": "Network", "permissions": {"network": True}}}), flush=True)
        elif rid == 12:
            assert res.get("permissions", {}).get("network") is True, f"expected granted permissions: {msg}"
            print(json.dumps({
                "id": 13,
                "method": "item/tool/requestUserInput",
                "params": {
                    "questions": [{"id": "q1", "question": "Proceed?", "header": "Check", "options": [{"label": "Yes"}, {"label": "No"}]}]
                },
            }), flush=True)
        elif rid == 13:
            assert res.get("answers", {}).get("q1", {}).get("answers") == ["Yes"], f"missing user input answer: {msg}"
            print(json.dumps({"method": "turn/completed", "params": {"turn": {"id": "t_1", "status": "completed"}}}), flush=True)
        elif rid == 14:
            assert res.get("decision") == "accept", f"expected user allow once switch off bypass: {msg}"
            print(json.dumps({"method": "turn/completed", "params": {"turn": {"id": "t_2", "status": "completed"}}}), flush=True)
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
                resume_session_id: None,
                model: None,
                effort: None,
                mode: Some("never".into()),
                bypass_permissions: true,
            },
            move |e| ev_c.lock().unwrap().push(e),
        );

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "bypass check".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("never".into()),
        });

        wait_for(&events, |evs| evs.iter().any(|e| matches!(e, ChatEvent::QuestionRequested(_)))).await;
        assert!(
            !events.lock().unwrap().iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(_))),
            "Codex approvals must be auto-approved in Bypass while keeping requestUserInput interactive"
        );

        let mut answers = BTreeMap::new();
        answers.insert("q1".into(), vec!["Yes".into()]);
        handle.send(ChatCommand::RespondQuestion {
            request_id: "13".into(),
            answers,
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 1
        })
        .await;

        // Switching away from Bypass re-enables interactive approvals on next turn.
        handle.send(ChatCommand::SetMode("on-request".into()));
        handle.send(ChatCommand::SetBypass(false));
        handle.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "safe check".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: Some("on-request".into()),
        });
        wait_for(&events, |evs| {
            evs.iter().any(|e| matches!(e, ChatEvent::ApprovalRequested(a) if a.request_id == "14"))
        })
        .await;
        handle.send(ChatCommand::RespondApproval {
            request_id: "14".into(),
            decision: ApprovalDecision::AllowOnce,
            option_id: None,
            raw_input: Value::Null,
        });
        wait_for(&events, |evs| {
            evs.iter().filter(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. })).count() >= 2
        })
        .await;
        handle.shutdown();
    }

    #[tokio::test]
    async fn acp_driver_account_switch_drops_pro_models_and_resumes_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let slot_file = dir.path().join("active_account.txt");
        std::fs::write(&slot_file, "agy1").unwrap();

        let slot_json = serde_json::to_string(&slot_file.to_string_lossy().as_ref()).unwrap();

        let script = write_mock_script(
            dir.path(),
            "fake-agy-switch",
            &format!(
                r#"#!/usr/bin/env python3
import json, pathlib, sys

slot = pathlib.Path({slot_json}).read_text().strip()

def models_for_slot():
    if slot == "agy1":
        return [
            {{"modelId": "gemini-4-neon", "name": "Gemini 4 Neon"}},
            {{"modelId": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen"}},
            {{"modelId": "claude-opus-5-5", "name": "Claude Opus 5.5"}},
        ], [
            {{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}},
            {{"value": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen"}},
            {{"value": "claude-opus-5-5", "name": "Claude Opus 5.5"}},
        ], ["low", "medium", "high", "xhigh"], "gemini-4-neon"
    return [
        {{"modelId": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen"}},
    ], [
        {{"value": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen"}},
    ], ["low", "high"], "gemini-4-hydrogen"

avail, cfg_models, efforts, cur_model = models_for_slot()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params", {{}})
    if method == "initialize":
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": rid,
            "result": {{"protocolVersion": 1, "agentCapabilities": {{"loadSession": True}}}},
        }}), flush=True)
    elif method in ("session/new", "session/load"):
        sid = params.get("sessionId") or "conv-agy-1"
        print(json.dumps({{
            "jsonrpc": "2.0",
            "id": rid,
            "result": {{
                "sessionId": sid,
                "models": {{"availableModels": avail, "currentModelId": cur_model}},
                "configOptions": [
                    {{"id": "model", "category": "model", "type": "select", "currentValue": cur_model, "options": cfg_models}},
                    {{"id": "thought_level", "category": "thought_level", "type": "select", "currentValue": "high", "options": [{{"value": e, "name": e}} for e in efforts]}},
                ],
            }},
        }}), flush=True)
    elif method == "session/set_config_option":
        if params.get("configId") == "model" and slot == "agy5":
            assert params.get("value") == "gemini-4-hydrogen", f"pro model leaked into agy5: {{params}}"
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{}}}}), flush=True)
    elif method == "session/prompt":
        print(json.dumps({{
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {{"sessionId": "conv-agy-1", "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": f"ok:{{slot}}:{{cur_model}}"}}}}}},
        }}), flush=True)
        print(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": {{"stopReason": "end_turn"}}}}), flush=True)
"#,
            ),
        );

        // Phase 1: Account `agy1` (Pro: Neon, Hydrogen, Claude Opus)
        let ev1: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev1_c = Arc::clone(&ev1);
        let h1 = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Antigravity,
                program: script.clone(),
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![],
                resume_session_id: None,
                model: None,
                effort: None,
                mode: None,
                bypass_permissions: false,
            },
            move |e| ev1_c.lock().unwrap().push(e),
        );
        wait_for(&ev1, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        {
            let snap = ev1.lock().unwrap();
            let ready = snap.iter().find_map(|e| match e {
                ChatEvent::Ready { models, current_model, efforts, .. } => Some((models, current_model, efforts)),
                _ => None,
            }).unwrap();
            assert_eq!(ready.0.len(), 3);
            assert_eq!(ready.1.as_deref(), Some("gemini-4-neon"));
            assert_eq!(ready.2.len(), 4);
        }
        h1.shutdown();

        // Phase 2: Switch active account to `agy5` (Hydrogen only) while resuming same session,
        // even if caller still passed previous `gemini-4-neon` / `xhigh` config!
        std::fs::write(&slot_file, "agy5").unwrap();
        let ev2: Arc<Mutex<Vec<ChatEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev2_c = Arc::clone(&ev2);
        let h2 = spawn_driver(
            &tokio::runtime::Handle::current(),
            ChatAgentConfig {
                agent: AgentKind::Antigravity,
                program: script,
                extra_args: vec![],
                cwd: dir.path().to_path_buf(),
                env: BTreeMap::new(),
                unset_env: vec![],
                mcp_servers: vec![],
                resume_session_id: Some("conv-agy-1".into()),
                model: Some("gemini-4-neon".into()),
                effort: Some("xhigh".into()),
                mode: None,
                bypass_permissions: false,
            },
            move |e| ev2_c.lock().unwrap().push(e),
        );
        wait_for(&ev2, |evs| evs.iter().any(|e| matches!(e, ChatEvent::Ready { .. }))).await;
        {
            let snap = ev2.lock().unwrap();
            let ready = snap.iter().find_map(|e| match e {
                ChatEvent::Ready { models, current_model, efforts, .. } => Some((models, current_model, efforts)),
                _ => None,
            }).unwrap();
            assert_eq!(ready.0.len(), 1, "agy5 must drop Neon & Claude models immediately");
            assert_eq!(ready.0[0].id, "gemini-4-hydrogen");
            assert_eq!(ready.1.as_deref(), Some("gemini-4-hydrogen"));
            assert_eq!(ready.2, &vec!["low".to_string(), "high".to_string()]);
        }
        h2.send(ChatCommand::SendPrompt {
            human_input: false,
            no_approval: false,
            text: "hi on agy5".into(),
            attachments: vec![],
            model: None,
            effort: None,
            mode: None,
        });
        wait_for(&ev2, |evs| evs.iter().any(|e| matches!(e, ChatEvent::TurnCompleted { error: None, .. }))).await;
        assert!(
            ev2.lock().unwrap().iter().any(|e| matches!(e, ChatEvent::TextDelta(t) if t == "ok:agy5:gemini-4-hydrogen"))
        );
        h2.shutdown();
    }
}
