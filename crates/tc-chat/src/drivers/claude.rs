//! Claude Code bidirectional `stream-json` driver (`claude -p --input-format stream-json
//! --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio`).

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use tc_core::agent::AgentKind;
use tokio::sync::mpsc;

use crate::model::{
    ApprovalDecision, ApprovalOption, ChatAgentConfig, ChatAttachment, ChatCommand, ChatEvent,
    ContextUsage, ModelOption, PendingApproval, PendingQuestion, ProviderCapabilities,
    SlashCommand, ToolStatus, TurnMetrics, bypass_mode_id, classify_tool, fallback_models,
    fallback_modes, is_bypass_mode, parse_plan_steps_json, read_attachment_base64,
    resolve_effort, resolve_mode_id, resolve_model_id,
};
use crate::transcript::{extract_text_content, summarize_tool_target, synthesize_edit_diff};
use crate::transport::NdjsonProcess;

mod tasks;
use tasks::ClaudeTasks;

pub async fn run(
    mut cfg: ChatAgentConfig,
    mut cmd_rx: mpsc::UnboundedReceiver<ChatCommand>,
    emit: impl Fn(ChatEvent) + Send + Sync + 'static,
) {
    let mut args = vec![
        "-p".to_string(),
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--include-partial-messages".to_string(),
        "--permission-prompt-tool".to_string(),
        "stdio".to_string(),
    ];
    if let Some(sid) = cfg
        .resume_session_id
        .as_deref()
        .filter(|s| tc_agent::sessions::valid_session_id(s))
    {
        args.push("--resume".to_string());
        args.push(sid.to_string());
    }
    // Only pass exact CLI tokens at launch; display labels synced from TUI (e.g. `"Opus 5.5"`)
    // are resolved against the live `initialize` model list and applied via `control_request`.
    let mut cli_model: Option<String> = None;
    if let Some(m) = cfg
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default") && !s.chars().any(char::is_whitespace))
    {
        args.push("--model".to_string());
        args.push(m.to_string());
        cli_model = Some(m.to_string());
    }
    let mut cli_effort: Option<String> = None;
    if let Some(e) = cfg
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
    {
        args.push("--effort".to_string());
        args.push(e.to_string());
        cli_effort = Some(e.to_string());
    }
    let mut bypass_active = is_bypass_mode(AgentKind::Claude, cfg.mode.as_deref())
        || (cfg.bypass_permissions
            && !cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan")));
    let effective_init_mode = cfg
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or_else(|| bypass_active.then(|| bypass_mode_id(AgentKind::Claude)).flatten());
    let mut cli_mode: Option<String> = None;
    args.push("--allow-dangerously-skip-permissions".to_string());
    if bypass_active {
        args.push("--dangerously-skip-permissions".to_string());
    }
    if let Some(mode) = effective_init_mode
        .filter(|m| matches!(*m, "default" | "acceptEdits" | "plan" | "auto" | "dontAsk" | "bypassPermissions"))
    {
        args.push("--permission-mode".to_string());
        args.push(mode.to_string());
        cli_mode = Some(mode.to_string());
    }
    args.extend(cfg.extra_args.iter().cloned());

    let mut proc = match NdjsonProcess::spawn(&cfg.program, &args, &cfg.cwd, &cfg.env, &cfg.unset_env).await
    {
        Ok(p) => p,
        Err(err) => {
            emit(ChatEvent::Error(format!(
                "Could not start `{}`: {err}",
                cfg.program
            )));
            emit(ChatEvent::Exited {
                code: None,
                stderr_tail: err.to_string(),
            });
            return;
        }
    };

    let mut req_seq = 1u64;
    let init_req_id = format!("tc_init_{req_seq}");
    req_seq += 1;
    let _ = proc.send_json(&json!({
        "type": "control_request",
        "request_id": init_req_id,
        "request": { "subtype": "initialize" }
    }));

    let mut ready_sent = false;
    let mut session_id = cfg.resume_session_id.clone();
    let mut current_model_id: Option<String> = cli_model.clone();
    let mut live_msg_model: Option<String> = None;
    let mut interrupt_requested = false;
    let mut streamed_text_in_turn = false;
    let mut streamed_thinking_in_turn = false;
    let mut seen_tools: HashSet<String> = HashSet::new();
    let mut suppressed_tools: HashSet<String> = HashSet::new();
    let mut block_tools: HashMap<u64, (String, String, String)> = HashMap::new();
    let mut pending_question_inputs: HashMap<String, Value> = HashMap::new();
    let mut pending_approval_meta: HashMap<String, (String, Option<Value>)> = HashMap::new();
    let mut tasks = ClaudeTasks::default();
    let mut live_msg_input: u64 = 0;
    let mut live_msg_output: u64 = 0;

    loop {
        tokio::select! {
            maybe_line = proc.stdout_rx.recv() => {
                let Some(line) = maybe_line else {
                    break;
                };
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };

                if tasks.observe(&v, &emit) { continue; }

                if let Some(sid) = v.get("session_id").and_then(Value::as_str)
                    && !sid.is_empty()
                    && session_id.as_deref() != Some(sid)
                {
                    if cfg.resume_session_id.is_some() {
                        emit(ChatEvent::Error("Claude returned a different session. Resume cancelled.".into()));
                        break;
                    }
                    session_id = Some(sid.to_string());
                    emit(ChatEvent::SessionId(sid.to_string()));
                }

                match v.get("type").and_then(Value::as_str).unwrap_or("") {
                    "system" => {
                        if v.get("subtype").and_then(Value::as_str) == Some("compact_boundary") {
                            let summary = v
                                .get("compact_metadata")
                                .and_then(|m| m.get("trigger"))
                                .and_then(Value::as_str)
                                .map(|s| format!("Context compacted ({s})"));
                            emit(ChatEvent::Compacted { summary });
                        }
                    }
                    "control_response" => {
                        let resp = v.get("response");
                        let rid = resp.and_then(|r| r.get("request_id")).and_then(Value::as_str).unwrap_or("");
                        let resp_sub = resp.and_then(|r| r.get("subtype")).and_then(Value::as_str).unwrap_or("");
                        if resp_sub == "error" {
                            let err_msg = resp
                                .and_then(|r| r.get("error"))
                                .and_then(Value::as_str)
                                .unwrap_or("Claude control request failed");
                            emit(ChatEvent::Error(err_msg.to_string()));
                            if rid == init_req_id { break; }
                        }
                        if rid == init_req_id && !ready_sent {
                            ready_sent = true;
                            let inner = resp.and_then(|r| r.get("response"));
                            let models = parse_claude_models(inner);
                            let modes = fallback_modes(AgentKind::Claude);
                            let desired_model = cfg
                                .model
                                .as_deref()
                                .and_then(|w| resolve_model_id(&models, w));
                            let current_model = desired_model
                                .clone()
                                .or_else(|| models.first().map(|m| m.id.clone()));
                            current_model_id = current_model.clone();
                            let efforts = models
                                .iter()
                                .find(|m| Some(m.id.as_str()) == current_model.as_deref())
                                .or_else(|| models.first())
                                .map(|m| m.efforts.clone())
                                .unwrap_or_default();
                            let desired_effort = cfg
                                .effort
                                .as_deref()
                                .and_then(|w| resolve_effort(&efforts, w));
                            let current_effort = desired_effort.clone().or_else(|| {
                                efforts.iter().find(|e| e.eq_ignore_ascii_case("high")).cloned()
                                    .or_else(|| efforts.first().cloned())
                            });
                            let desired_mode = cfg
                                .mode
                                .as_deref()
                                .or_else(|| bypass_active.then(|| bypass_mode_id(AgentKind::Claude)).flatten())
                                .and_then(|w| resolve_mode_id(&modes, w));
                            let current_mode = desired_mode.clone().or_else(|| {
                                inner.and_then(|i| i.get("current_permission_mode")).and_then(Value::as_str).map(str::to_string)
                            }).or_else(|| Some("acceptEdits".into()));
                            let mut caps = ProviderCapabilities::default_for(AgentKind::Claude);
                            caps.supports_effort = !efforts.is_empty();
                            let commands = parse_claude_commands(inner);
                            // Apply any resolved TUI display label that wasn't already passed via CLI flags.
                            if let Some(ref dm) = desired_model
                                && cli_model.as_deref() != Some(dm.as_str())
                            {
                                let rid = format!("tc_mdl_{req_seq}");
                                req_seq += 1;
                                let _ = proc.send_json(&json!({
                                    "type": "control_request",
                                    "request_id": rid,
                                    "request": { "subtype": "set_model", "model": dm }
                                }));
                            }
                            if let Some(ref de) = desired_effort
                                && cli_effort.as_deref() != Some(de.as_str())
                            {
                                let rid = format!("tc_eff_{req_seq}");
                                req_seq += 1;
                                let _ = proc.send_json(&json!({
                                    "type": "control_request",
                                    "request_id": rid,
                                    "request": {
                                        "subtype": "apply_flag_settings",
                                        "settings": { "effortLevel": de }
                                    }
                                }));
                            }
                            if let Some(ref dmd) = desired_mode
                                && cli_mode.as_deref() != Some(dmd.as_str())
                            {
                                let rid = format!("tc_mode_{req_seq}");
                                req_seq += 1;
                                let _ = proc.send_json(&json!({
                                    "type": "control_request",
                                    "request_id": rid,
                                    "request": { "subtype": "set_permission_mode", "mode": dmd }
                                }));
                            }
                            emit(ChatEvent::Ready {
                                session_id: session_id.clone(),
                                models,
                                current_model,
                                efforts,
                                current_effort,
                                modes,
                                current_mode,
                                capabilities: caps,
                            });
                            if !commands.is_empty() {
                                emit(ChatEvent::CommandsUpdated(commands));
                            }
                        }
                    }
                    "control_request" => {
                        let rid = v.get("request_id").and_then(Value::as_str).unwrap_or("").to_string();
                        let req = v.get("request").unwrap_or(&v);
                        let sub = req.get("subtype").and_then(Value::as_str).unwrap_or("");
                        if sub == "can_use_tool" {
                            let tool_name = req.get("tool_name").and_then(Value::as_str).unwrap_or("Tool");
                            let input = req.get("input").cloned().unwrap_or_else(|| json!({}));
                            if tool_name == "AskUserQuestion"
                                && let Some(q) = parse_ask_user_question(&rid, &input)
                            {
                                pending_question_inputs.insert(rid.clone(), input);
                                emit(ChatEvent::QuestionRequested(q));
                                continue;
                            }
                            let suggestions = req
                                .get("permission_suggestions")
                                .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                                .cloned();
                            if bypass_active
                                && !cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"))
                            {
                                let resp_body = if let Some(perms) = suggestions {
                                    json!({
                                        "behavior": "allow",
                                        "updatedInput": input,
                                        "updatedPermissions": perms
                                    })
                                } else {
                                    json!({
                                        "behavior": "allow",
                                        "updatedInput": input
                                    })
                                };
                                let _ = proc.send_json(&json!({
                                    "type": "control_response",
                                    "response": {
                                        "subtype": "success",
                                        "request_id": rid,
                                        "response": resp_body
                                    }
                                }));
                                continue;
                            }
                            let detail = summarize_tool_target(tool_name, Some(&input));
                            let title = format!("Allow {tool_name}");
                            let has_suggestions = suggestions.is_some();
                            pending_approval_meta.insert(rid.clone(), (tool_name.to_string(), suggestions));
                            let mut options = vec![ApprovalOption {
                                id: "allow".into(),
                                label: "Allow".into(),
                                decision: ApprovalDecision::AllowOnce,
                            }];
                            if has_suggestions {
                                options.push(ApprovalOption {
                                    id: "allow_session".into(),
                                    label: "Always in session".into(),
                                    decision: ApprovalDecision::AllowSession,
                                });
                            }
                            options.push(ApprovalOption {
                                id: "deny".into(),
                                label: "Deny".into(),
                                decision: ApprovalDecision::Deny,
                            });
                            emit(ChatEvent::ApprovalRequested(PendingApproval {
                                request_id: rid,
                                title,
                                detail,
                                cwd: Some(cfg.cwd.display().to_string()),
                                options,
                                raw_input: input,
                            }));
                        } else if !rid.is_empty() {
                            let _ = proc.send_json(&json!({
                                "type": "control_response",
                                "response": {
                                    "subtype": "error",
                                    "request_id": rid,
                                    "error": format!("Unsupported control request: {sub}")
                                }
                            }));
                        }
                    }
                    "stream_event" => {
                        if let Some(ev) = v.get("event") {
                            match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                                "message_start" => {
                                    // Reset per-message streaming flags so follow-up assistant messages
                                    // after a tool call still fall back cleanly if not streamed via deltas.
                                    streamed_text_in_turn = false;
                                    streamed_thinking_in_turn = false;
                                    if let Some(m) = ev
                                        .get("message")
                                        .and_then(|msg| msg.get("model"))
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.is_empty())
                                    {
                                        live_msg_model = Some(m.to_string());
                                    }
                                    if let Some(u) = ev.get("message").and_then(|m| m.get("usage")) {
                                        let inp = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0)
                                            + u.get("cache_creation_input_tokens").and_then(Value::as_u64).unwrap_or(0)
                                            + u.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0);
                                        let out = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                                        if inp > 0 || out > 0 {
                                            live_msg_input = inp;
                                            live_msg_output = out;
                                            emit(ChatEvent::UsageUpdated(ContextUsage {
                                                used_tokens: inp.saturating_add(out),
                                                ..Default::default()
                                            }));
                                        }
                                    }
                                }
                                "message_delta" => {
                                    if let Some(u) = ev.get("usage") {
                                        let out = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                                        if out > 0 {
                                            live_msg_output = out;
                                            emit(ChatEvent::UsageUpdated(ContextUsage {
                                                used_tokens: live_msg_input.saturating_add(live_msg_output),
                                                ..Default::default()
                                            }));
                                        }
                                    }
                                }
                                "content_block_start" => {
                                    let idx = ev.get("index").and_then(Value::as_u64).unwrap_or(0);
                                    if let Some(cb) = ev.get("content_block")
                                        && cb.get("type").and_then(Value::as_str) == Some("tool_use")
                                    {
                                        let cid = cb.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                        let name = cb.get("name").and_then(Value::as_str).unwrap_or("Tool").to_string();
                                        block_tools.insert(idx, (cid.clone(), name.clone(), String::new()));
                                        if matches!(name.as_str(), "AskUserQuestion" | "TodoWrite") {
                                            if !cid.is_empty() {
                                                suppressed_tools.insert(cid);
                                            }
                                        } else if !cid.is_empty() && seen_tools.insert(cid.clone()) {
                                            emit(ChatEvent::ToolStarted {
                                                call_id: cid,
                                                kind: classify_tool(&name),
                                                title: name.clone(),
                                                target: name,
                                                input_preview: None,
                                                diff: None,
                                            });
                                        }
                                    }
                                }
                                "content_block_delta" => {
                                    if let Some(delta) = ev.get("delta") {
                                        match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                                            "text_delta" => {
                                                if let Some(t) = delta.get("text").and_then(Value::as_str)
                                                    && !t.is_empty()
                                                {
                                                    streamed_text_in_turn = true;
                                                    emit(ChatEvent::TextDelta(t.to_string()));
                                                }
                                            }
                                            "thinking_delta" => {
                                                if let Some(t) = delta.get("thinking").and_then(Value::as_str)
                                                    && !t.is_empty()
                                                {
                                                    streamed_thinking_in_turn = true;
                                                    emit(ChatEvent::ThinkingDelta(t.to_string()));
                                                }
                                            }
                                            "input_json_delta" => {
                                                let idx = ev.get("index").and_then(Value::as_u64).unwrap_or(0);
                                                if let Some(part) = delta.get("partial_json").and_then(Value::as_str)
                                                    && let Some(entry) = block_tools.get_mut(&idx)
                                                {
                                                    entry.2.push_str(part);
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                "content_block_stop" => {
                                    let idx = ev.get("index").and_then(Value::as_u64).unwrap_or(0);
                                    if let Some((cid, name, raw_json)) = block_tools.remove(&idx)
                                        && let Ok(parsed) = serde_json::from_str::<Value>(&raw_json)
                                    {
                                        if name == "TodoWrite"
                                            && let Some(todos) = parsed.get("todos")
                                        {
                                            let steps = parse_plan_steps_json(todos);
                                            if !steps.is_empty() {
                                                emit(ChatEvent::PlanUpdated {
                                                    explanation: None,
                                                    steps,
                                                });
                                            }
                                        }
                                        if matches!(name.as_str(), "AskUserQuestion" | "TodoWrite")
                                            || suppressed_tools.contains(&cid)
                                        {
                                            if !cid.is_empty() {
                                                suppressed_tools.insert(cid);
                                            }
                                        } else {
                                            let target = summarize_tool_target(&name, Some(&parsed));
                                            let diff = synthesize_edit_diff(Some(&parsed));
                                            emit(ChatEvent::ToolStarted {
                                                call_id: cid,
                                                kind: classify_tool(&name),
                                                title: name,
                                                target,
                                                input_preview: serde_json::to_string_pretty(&parsed).ok(),
                                                diff,
                                            });
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "assistant" => {
                        if let Some(arr) = v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) {
                            for b in arr {
                                match b.get("type").and_then(Value::as_str).unwrap_or("") {
                                    "thinking" if !streamed_thinking_in_turn => {
                                        if let Some(t) = b.get("thinking").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            emit(ChatEvent::ThinkingDelta(t.to_string()));
                                        }
                                    }
                                    "text" if !streamed_text_in_turn => {
                                        if let Some(t) = b.get("text").and_then(Value::as_str)
                                            && !t.is_empty()
                                        {
                                            emit(ChatEvent::TextDelta(t.to_string()));
                                        }
                                    }
                                    "tool_use" => {
                                        let cid = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                        let name = b.get("name").and_then(Value::as_str).unwrap_or("Tool").to_string();
                                        let inp = b.get("input");
                                        if name == "TodoWrite"
                                            && let Some(todos) = inp.and_then(|v| v.get("todos"))
                                        {
                                            let steps = parse_plan_steps_json(todos);
                                            if !steps.is_empty() {
                                                emit(ChatEvent::PlanUpdated {
                                                    explanation: None,
                                                    steps,
                                                });
                                            }
                                        }
                                        if matches!(name.as_str(), "AskUserQuestion" | "TodoWrite")
                                            || suppressed_tools.contains(&cid)
                                        {
                                            if !cid.is_empty() {
                                                suppressed_tools.insert(cid);
                                            }
                                        } else if !cid.is_empty() {
                                            let target = summarize_tool_target(&name, inp);
                                            let diff = synthesize_edit_diff(inp);
                                            seen_tools.insert(cid.clone());
                                            emit(ChatEvent::ToolStarted {
                                                call_id: cid,
                                                kind: classify_tool(&name),
                                                title: name,
                                                target,
                                                input_preview: inp.and_then(|x| serde_json::to_string_pretty(x).ok()),
                                                diff,
                                            });
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    "user" => {
                        if let Some(arr) = v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) {
                            for b in arr {
                                if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                                    let cid = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("").to_string();
                                    if !cid.is_empty() && suppressed_tools.contains(&cid) {
                                        continue;
                                    }
                                    let mut output = extract_text_content(b.get("content"));
                                    let error = tasks.launch_error(&cid, &v["tool_use_result"], &output);
                                    let is_err = b["is_error"] == true || error.is_some();
                                    if let Some(reason) = error { output = reason; }
                                    emit(ChatEvent::ToolCompleted {
                                        call_id: cid,
                                        output: (!output.is_empty()).then_some(output),
                                        diff: None,
                                        status: if is_err { ToolStatus::Error } else { ToolStatus::Done },
                                    });
                                }
                            }
                        }
                    }
                    "result" => {
                        let is_err = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                        let was_interrupted = std::mem::take(&mut interrupt_requested);
                        let raw_err = if is_err {
                            v.get("result")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string)
                                .or_else(|| {
                                    v.get("errors")
                                        .and_then(Value::as_array)
                                        .map(|arr| {
                                            arr.iter()
                                                .filter_map(Value::as_str)
                                                .collect::<Vec<_>>()
                                                .join("; ")
                                        })
                                        .filter(|s| !s.trim().is_empty())
                                })
                                .or_else(|| Some("Claude turn failed".into()))
                        } else {
                            None
                        };
                        // Suppress Claude's internal abort diagnostic (`[ede_diagnostic] ...`) when
                        // the user intentionally stopped an active turn.
                        let err = match raw_err {
                            Some(ref msg)
                                if was_interrupted
                                    || msg.trim_start().starts_with("[ede_diagnostic]") =>
                            {
                                None
                            }
                            other => other,
                        };
                        let duration_ms = v.get("duration_ms").and_then(Value::as_u64);
                        let cost_usd = v.get("total_cost_usd").and_then(Value::as_f64);
                        let u = v.get("usage");
                        let in_uncached = u.and_then(|x| x.get("input_tokens")).and_then(Value::as_u64).unwrap_or(0);
                        let cache_create = u.and_then(|x| x.get("cache_creation_input_tokens")).and_then(Value::as_u64).unwrap_or(0);
                        let cache_read = u.and_then(|x| x.get("cache_read_input_tokens")).and_then(Value::as_u64).unwrap_or(0);
                        let out_t = u.and_then(|x| x.get("output_tokens")).and_then(Value::as_u64).unwrap_or(0);
                        let input_tokens = in_uncached.saturating_add(cache_create).saturating_add(cache_read);
                        let total_tokens = input_tokens.saturating_add(out_t);
                        let window_tokens = v
                            .get("modelUsage")
                            .and_then(Value::as_object)
                            .and_then(|obj| {
                                select_claude_context_window(
                                    obj,
                                    live_msg_model.as_deref().or(current_model_id.as_deref()),
                                )
                            })
                            .unwrap_or(0);
                        let used_now = live_msg_input.saturating_add(live_msg_output);
                        let ctx_used = if used_now > 0 { used_now } else { total_tokens };
                        if ctx_used > 0 || window_tokens > 0 || cost_usd.is_some() {
                            emit(ChatEvent::UsageUpdated(ContextUsage {
                                used_tokens: ctx_used,
                                window_tokens,
                                session_cost_usd: cost_usd,
                                ..Default::default()
                            }));
                        }
                        let usage = if total_tokens > 0 || duration_ms.is_some() || cost_usd.is_some() {
                            Some(TurnMetrics {
                                duration_ms,
                                total_tokens,
                                input_tokens,
                                output_tokens: out_t,
                                cached_tokens: cache_read,
                                thought_tokens: 0,
                                cost_usd,
                                model_label: None,
                                effort: None,
                            })
                        } else {
                            None
                        };
                        streamed_text_in_turn = false;
                        streamed_thinking_in_turn = false;
                        live_msg_model = None;
                        live_msg_input = 0;
                        live_msg_output = 0;
                        seen_tools.clear();
                        suppressed_tools.clear();
                        block_tools.clear();
                        emit(ChatEvent::TurnCompleted { error: err, usage });
                    }
                    _ => {}
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                match cmd {
                    ChatCommand::SendPrompt { text, attachments, human_input, .. } => {
                        interrupt_requested = false;
                        streamed_text_in_turn = false;
                        streamed_thinking_in_turn = false;
                        live_msg_model = None;
                        seen_tools.clear();
                        suppressed_tools.clear();
                        block_tools.clear();
                        emit(ChatEvent::TurnStarted { turn_id: None });
                        let content = build_claude_user_content(&text, &attachments);
                        let mut input = json!({
                            "type": "user",
                            "message": { "role": "user", "content": content }
                        });
                        if human_input { input["origin"] = json!({"kind":"human"}); }
                        let _ = proc.send_json(&input);
                    }
                    ChatCommand::Compact => {
                        interrupt_requested = false;
                        streamed_text_in_turn = false;
                        streamed_thinking_in_turn = false;
                        live_msg_model = None;
                        seen_tools.clear();
                        suppressed_tools.clear();
                        block_tools.clear();
                        emit(ChatEvent::TurnStarted { turn_id: None });
                        let _ = proc.send_json(&json!({
                            "type": "user",
                            "message": { "role": "user", "content": "/compact" }
                        }));
                    }
                    ChatCommand::Interrupt => {
                        interrupt_requested = true;
                        let rid = format!("tc_int_{req_seq}");
                        req_seq += 1;
                        let _ = proc.send_json(&json!({
                            "type": "control_request",
                            "request_id": rid,
                            "request": { "subtype": "interrupt" }
                        }));
                    }
                    ChatCommand::RespondApproval { request_id, decision, raw_input, .. } => {
                        let meta = pending_approval_meta.remove(&request_id);
                        let suggestions = meta.as_ref().and_then(|(_, s)| s.clone());
                        let response = match decision {
                            ApprovalDecision::AllowOnce => json!({
                                "behavior": "allow",
                                "updatedInput": raw_input
                            }),
                            ApprovalDecision::AllowSession => {
                                if let Some(perms) = suggestions.clone() {
                                    json!({
                                        "behavior": "allow",
                                        "updatedInput": raw_input,
                                        "updatedPermissions": perms
                                    })
                                } else {
                                    json!({
                                        "behavior": "allow",
                                        "updatedInput": raw_input
                                    })
                                }
                            }
                            ApprovalDecision::Deny => json!({
                                "behavior": "deny",
                                "message": "Denied by user"
                            }),
                        };
                        let _ = proc.send_json(&json!({
                            "type": "control_response",
                            "response": {
                                "subtype": "success",
                                "request_id": request_id,
                                "response": response
                            }
                        }));
                        // Keep the UI mode pill in sync when the user approves plan transitions.
                        if decision != ApprovalDecision::Deny
                            && let Some((tool_name, _)) = meta
                        {
                            let next_mode = if tool_name == "ExitPlanMode" {
                                let from_sug = suggestions
                                    .as_ref()
                                    .and_then(Value::as_array)
                                    .and_then(|arr| {
                                        arr.iter().find_map(|s| {
                                            (s.get("type").and_then(Value::as_str) == Some("setMode"))
                                                .then(|| s.get("mode").and_then(Value::as_str))
                                                .flatten()
                                                .map(str::to_string)
                                        })
                                    });
                                Some(from_sug.unwrap_or_else(|| "default".to_string()))
                            } else if tool_name == "EnterPlanMode" {
                                Some("plan".to_string())
                            } else {
                                None
                            };
                            if let Some(mode) = next_mode {
                                cfg.mode = Some(mode.clone());
                                emit(ChatEvent::ConfigUpdated {
                                    models: None,
                                    current_model: None,
                                    efforts: None,
                                    current_effort: None,
                                    modes: None,
                                    current_mode: Some(mode),
                                });
                            }
                        }
                    }
                    ChatCommand::RespondQuestion { request_id, answers } => {
                        let mut updated = pending_question_inputs
                            .remove(&request_id)
                            .unwrap_or_else(|| json!({}));
                        if let Some(obj) = updated.as_object_mut() {
                            let mut map = serde_json::Map::new();
                            for (k, vals) in answers {
                                map.insert(k, json!(vals.join(", ")));
                            }
                            obj.insert("answers".into(), Value::Object(map));
                        }
                        let _ = proc.send_json(&json!({
                            "type": "control_response",
                            "response": {
                                "subtype": "success",
                                "request_id": request_id,
                                "response": {
                                    "behavior": "allow",
                                    "updatedInput": updated
                                }
                            }
                        }));
                    }
                    ChatCommand::SetModel(model) => {
                        cfg.model = Some(model.clone());
                        current_model_id = Some(model.clone());
                        let rid = format!("tc_mdl_{req_seq}");
                        req_seq += 1;
                        let _ = proc.send_json(&json!({
                            "type": "control_request",
                            "request_id": rid,
                            "request": { "subtype": "set_model", "model": model }
                        }));
                    }
                    ChatCommand::SetMode(mode) => {
                        cfg.mode = Some(mode.clone());
                        bypass_active = is_bypass_mode(AgentKind::Claude, Some(&mode));
                        let rid = format!("tc_mode_{req_seq}");
                        req_seq += 1;
                        let _ = proc.send_json(&json!({
                            "type": "control_request",
                            "request_id": rid,
                            "request": { "subtype": "set_permission_mode", "mode": mode }
                        }));
                    }
                    ChatCommand::SetBypass(on) => {
                        cfg.bypass_permissions = on;
                        let is_plan = cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"));
                        bypass_active = on && !is_plan;
                        if bypass_active {
                            let mode = "bypassPermissions".to_string();
                            cfg.mode = Some(mode.clone());
                            let rid = format!("tc_mode_{req_seq}");
                            req_seq += 1;
                            let _ = proc.send_json(&json!({
                                "type": "control_request",
                                "request_id": rid,
                                "request": { "subtype": "set_permission_mode", "mode": mode }
                            }));
                        }
                    }
                    ChatCommand::SetEffort(effort) => {
                        cfg.effort = Some(effort.clone());
                        let rid = format!("tc_eff_{req_seq}");
                        req_seq += 1;
                        let _ = proc.send_json(&json!({
                            "type": "control_request",
                            "request_id": rid,
                            "request": {
                                "subtype": "apply_flag_settings",
                                "settings": { "effortLevel": effort }
                            }
                        }));
                    }
                    ChatCommand::Steer { .. } => {}
                    ChatCommand::Shutdown => {
                        break;
                    }
                }
            }
        }
    }

    let stderr_tail = proc.stderr_snapshot();
    let _ = proc.child.start_kill();
    let code = proc.child.wait().await.ok().and_then(|s| s.code());
    emit(ChatEvent::Exited { code, stderr_tail });
}

fn select_claude_context_window(
    model_usage: &serde_json::Map<String, Value>,
    preferred_model: Option<&str>,
) -> Option<u64> {
    if let Some(pref) = preferred_model.map(|s| s.to_ascii_lowercase())
        && let Some(win) = model_usage
            .iter()
            .find(|(k, _)| {
                let kl = k.to_ascii_lowercase();
                kl == pref || kl.contains(&pref) || pref.contains(&kl)
            })
            .and_then(|(_, m)| m.get("contextWindow").and_then(Value::as_u64))
            .filter(|&w| w > 0)
    {
        return Some(win);
    }
    // Otherwise pick the entry with the highest token activity (the main conversation model,
    // never a tiny auxiliary Haiku subagent call), falling back to the largest context window.
    model_usage
        .values()
        .filter_map(|m| {
            let win = m.get("contextWindow").and_then(Value::as_u64).filter(|&w| w > 0)?;
            let traffic = m.get("inputTokens").and_then(Value::as_u64).unwrap_or(0)
                .saturating_add(m.get("cacheReadInputTokens").and_then(Value::as_u64).unwrap_or(0))
                .saturating_add(m.get("cacheCreationInputTokens").and_then(Value::as_u64).unwrap_or(0))
                .saturating_add(m.get("outputTokens").and_then(Value::as_u64).unwrap_or(0));
            Some((traffic, win))
        })
        .max()
        .map(|(_, win)| win)
}

// A CLI alias (e.g. "opus") is still the value sent on the wire. Only decorate
// unversioned labels when the CLI gives us an explicit version in the model ID.
fn claude_model_label(raw: &str, resolved: &str) -> String {
    if raw.contains(|c: char| c.is_ascii_digit()) { return raw.to_owned(); }
    let mut parts = resolved.strip_prefix("claude-").unwrap_or(resolved).split('-');
    let family = match parts.next() {
        Some("opus") => "Opus",
        Some("sonnet") => "Sonnet",
        Some("haiku") => "Haiku",
        _ => return raw.to_owned(),
    };
    let Some(major) = parts.next().and_then(|s| s.parse::<u8>().ok()) else { return raw.to_owned() };
    let version = match parts.next().and_then(|s| s.parse::<u8>().ok()) {
        Some(minor) => format!("{major}.{minor}"),
        None => major.to_string(),
    };
    if raw.eq_ignore_ascii_case("default") {
        format!("{raw} ({family} {version})")
    } else if raw.to_ascii_lowercase().contains(&family.to_ascii_lowercase()) {
        format!("{raw} {version}")
    } else {
        raw.to_owned()
    }
}

fn parse_claude_models(inner: Option<&Value>) -> Vec<ModelOption> {
    let Some(arr) = inner.and_then(|i| i.get("models")).and_then(Value::as_array) else {
        return fallback_models(AgentKind::Claude);
    };
    let mut out = Vec::new();
    for m in arr {
        let Some(id) = m.get("value").and_then(Value::as_str) else {
            continue;
        };
        let raw_label = m
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(id);
        let tag = m
            .get("resolvedModel")
            .and_then(Value::as_str)
            .filter(|r| *r != id)
            .map(str::to_string);
        let label = claude_model_label(raw_label, tag.as_deref().unwrap_or(id));
        let efforts = m
            .get("supportedEffortLevels")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        out.push(ModelOption {
            id: id.to_string(),
            label,
            tag,
            efforts,
        });
    }
    if out.is_empty() {
        fallback_models(AgentKind::Claude)
    } else {
        out
    }
}

fn parse_ask_user_question(request_id: &str, input: &Value) -> Option<PendingQuestion> {
    crate::model::parse_questions_json(
        request_id,
        crate::model::QuestionSubmitMode::Rpc,
        input.get("questions")?,
    )
}

fn parse_claude_commands(inner: Option<&Value>) -> Vec<SlashCommand> {
    let Some(arr) = inner.and_then(|i| i.get("commands")).and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for c in arr {
        let Some(name) = c
            .get("name")
            .and_then(Value::as_str)
            .map(|s| s.trim().trim_start_matches('/'))
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let desc = c
            .get("menuDescription")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| c.get("description").and_then(Value::as_str))
            .unwrap_or("")
            .trim()
            .to_string();
        let hint = c
            .get("argumentHint")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let builtin = c.get("builtin").and_then(Value::as_bool).unwrap_or(false);
        out.push(SlashCommand {
            name: name.to_string(),
            description: desc,
            argument_hint: hint,
            is_skill: !builtin || name.contains(':'),
            trigger_prefix: '/',
        });
    }
    out
}

fn build_claude_user_content(text: &str, attachments: &[ChatAttachment]) -> Value {
    if attachments.is_empty() {
        return json!(text);
    }
    let mut blocks = Vec::new();
    let mut extra_paths = Vec::new();
    for att in attachments {
        if att.is_image
            && let Some(b64) = read_attachment_base64(&att.path)
        {
            blocks.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": att.mime_type,
                    "data": b64
                }
            }));
        } else {
            extra_paths.push(att.path.display().to_string());
        }
    }
    let final_text = if extra_paths.is_empty() {
        text.to_string()
    } else if text.trim().is_empty() {
        extra_paths.iter().map(|p| format!("@{p}")).collect::<Vec<_>>().join(" ")
    } else {
        format!(
            "{text}\n\nAttached files:\n{}",
            extra_paths.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")
        )
    };
    if blocks.is_empty() {
        return json!(final_text);
    }
    blocks.push(json!({ "type": "text", "text": final_text }));
    Value::Array(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_stream_is_isolated_and_notification_uses_original_call() {
        let mut tasks = ClaudeTasks::default();
        let events = std::cell::RefCell::new(Vec::new());
        let emit = |e| events.borrow_mut().push(e);
        assert!(!tasks.observe(&json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","name":"Agent","id":"call"}
        ]}}), &emit));
        assert!(!tasks.observe(&json!({"type":"system","subtype":"task_started",
            "task_type":"local_bash","task_id":"shell","tool_use_id":"bash"}), &emit));
        assert!(tasks.observe(&json!({"type":"system","subtype":"task_started",
            "task_id":"bg","tool_use_id":"call","description":"Review"}), &emit));
        assert!(tasks.observe(&json!({"type":"assistant","parent_tool_use_id":"call",
            "message":{"model":"small","content":[{"type":"text","text":"private"},
            {"type":"tool_use","name":"Read","input":{"path":"private"}}]}}), &emit));
        assert!(tasks.observe(&json!({"type":"system","subtype":"task_progress","task_id":"bg",
            "last_tool_name":"Grep"}), &emit));
        assert!(tasks.observe(&json!({"type":"system","subtype":"task_notification","task_id":"bg",
            "status":"completed","summary":"Reviewed"}), &emit));
        let events: Vec<_> = events.into_inner().into_iter().filter(|e| !matches!(e, ChatEvent::SubagentRun { .. })).collect();
        assert!(matches!(events.as_slice(), [
            ChatEvent::Subagent { task: Some(task), .. },
            ChatEvent::SubagentActivity { model: Some(model), step: None, .. },
            ChatEvent::SubagentActivity { step: Some(read), .. },
            ChatEvent::SubagentActivity { step: Some(grep), .. },
            ChatEvent::Subagent { thread, status: Some(status), message: Some(summary), .. },
        ] if task == "Review" && model == "small" && read == "Read" && grep == "Grep"
            && thread == "call" && status == "completed" && summary == "Reviewed"));
    }

    #[test]
    fn model_menu_preserves_cli_labels_and_resolves_versioned_aliases() {
        let models = parse_claude_models(Some(&json!({"models":[
            {"value":"default","displayName":"Default (Opus 4.6)"},
            {"value":"opus","displayName":"Claude Opus","resolvedModel":"claude-opus-4-6-20260101"},
            {"value":"sonnet","displayName":"Sonnet"},
            {"value":"haiku","displayName":"Haiku 4.5","resolvedModel":"claude-haiku-4-5"}
        ]})));
        assert_eq!(models[0].label, "Default (Opus 4.6)");
        assert_eq!(models[1].label, "Claude Opus 4.6");
        assert_eq!(models[1].id, "opus");
        assert_eq!(models[2].label, "Sonnet");
        assert_eq!(models[3].label, "Haiku 4.5");
    }

    #[test]
    fn select_context_window_prefers_active_model_over_haiku_subagent() {
        let map = json!({
            "claude-haiku-4-5-20251001": {
                "inputTokens": 400,
                "outputTokens": 50,
                "contextWindow": 200_000
            },
            "claude-opus-4-6[1m]": {
                "inputTokens": 12000,
                "cacheReadInputTokens": 45000,
                "outputTokens": 1200,
                "contextWindow": 1_000_000
            }
        });
        let obj = map.as_object().unwrap();
        assert_eq!(select_claude_context_window(obj, Some("claude-opus-4-6")), Some(1_000_000));
        // Even with generic "default" alias, highest-traffic model wins over auxiliary Haiku!
        assert_eq!(select_claude_context_window(obj, Some("default")), Some(1_000_000));
    }

    #[test]
    fn parse_ask_user_question_sets_rpc_mode() {
        let inp = json!({
            "questions": [{
                "question": "Which stack?",
                "header": "Stack",
                "options": [
                    { "label": "Rust", "description": "Fast & safe" },
                    { "label": "Python", "description": "Rapid prototyping" }
                ],
                "multiSelect": false
            }]
        });
        let pq = parse_ask_user_question("req_42", &inp).expect("parsed");
        assert_eq!(pq.request_id, "req_42");
        assert_eq!(pq.submit_mode, crate::model::QuestionSubmitMode::Rpc);
        assert_eq!(pq.questions.len(), 1);
        assert_eq!(pq.questions[0].options.len(), 2);
        assert_eq!(pq.questions[0].options[0].description.as_deref(), Some("Fast & safe"));
    }
}
