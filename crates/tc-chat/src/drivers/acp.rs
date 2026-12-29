//! Universal Agent Client Protocol (ACP v1) JSON-RPC 2.0 driver over stdio.
//! Serves Antigravity CLI (`agy acp`), OpenCode (`opencode acp`), Gemini CLI (`gemini --acp`),
//! and any user-configured Custom ACP agent with honest live capability discovery.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use tc_core::agent::AgentKind;
use tokio::sync::mpsc;

use crate::model::{
    ApprovalDecision, ApprovalOption, ChatAgentConfig, ChatAttachment, ChatCommand, ChatEvent,
    ChatItem, ContextUsage, ModeOption, ModelOption, PendingApproval, ProviderCapabilities,
    SlashCommand, ToolStatus, TurnMetrics, acp_wire_mode, bypass_mode_id, classify_tool,
    diff_line_counts, ensure_bypass_mode_option, fallback_models, fallback_modes, is_bypass_mode,
    parse_plan_steps_json, read_attachment_base64, resolve_effort, resolve_mode_id,
    resolve_model_id,
};
use crate::transcript::{summarize_tool_target, synthesize_edit_diff};
use crate::transport::NdjsonProcess;

pub async fn run(
    mut cfg: ChatAgentConfig,
    mut cmd_rx: mpsc::UnboundedReceiver<ChatCommand>,
    emit: impl Fn(ChatEvent) + Send + Sync + 'static,
) {
    let cwd_str = cfg.cwd.to_string_lossy().to_string();
    let mcp_servers_json: Vec<Value> = cfg
        .mcp_servers
        .iter()
        .map(|s| {
            let env: Vec<Value> = s
                .env
                .iter()
                .map(|(k, v)| json!({ "name": k, "value": v }))
                .collect();
            json!({
                "name": s.name,
                "command": s.command,
                "args": s.args,
                "env": env,
            })
        })
        .collect();
    let mut bypass_active = is_bypass_mode(cfg.agent, cfg.mode.as_deref())
        || (cfg.bypass_permissions
            && !cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan")));
    let mut args = acp_args_for(cfg.agent, &cwd_str, bypass_active, &cfg.extra_args);
    if cfg.agent == AgentKind::Custom && !args.iter().any(|a| a == "acp" || a == "--acp") {
        args.insert(0, "acp".to_string());
    }

    let mut proc = match NdjsonProcess::spawn(&cfg.program, &args, &cfg.cwd, &cfg.env, &cfg.unset_env).await
    {
        Ok(p) => p,
        Err(err) => {
            emit(ChatEvent::Error(format!(
                "Could not start `{}` over ACP: {err}",
                cfg.program
            )));
            emit(ChatEvent::Exited {
                code: None,
                stderr_tail: err.to_string(),
            });
            return;
        }
    };

    let mut rpc_seq = 1i64;
    let mut next_id = || {
        let id = rpc_seq;
        rpc_seq += 1;
        id
    };

    let init_id = next_id();
    let _ = proc.send_json(&json!({
        "jsonrpc": "2.0",
        "id": init_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {
                "name": "ternarycode",
                "version": "0.3.46"
            }
        }
    }));

    let mut init_state = AcpInitState::Pending;
    let mut session_id: Option<String> = None;
    let mut session_req_id: Option<i64> = None;
    let mut session_req_was_load = false;
    let mut prompt_req_id: Option<i64> = None;
    let mut can_load_session = false;
    let mut supports_images = ProviderCapabilities::default_for(cfg.agent).supports_images;
    let mut model_config_id: Option<String> = None;
    let mut effort_config_id: Option<String> = None;
    let mut mode_config_id: Option<String> = None;
    let mut active_config_req: Option<i64> = None;
    let mut pending_ready = None;
    let mut pending_config_queue: VecDeque<QueuedAcpConfig> = VecDeque::new();
    let mut pending_perm_reqs: HashMap<String, Value> = HashMap::new();
    let mut suppressed_call_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut queued_prompt: Option<(String, Vec<ChatAttachment>)> = None;
    let mut replay_items: Vec<ChatItem> = Vec::new();
    let mut replay_next_id: u64 = 1;

    loop {
        tokio::select! {
            maybe_line = proc.stdout_rx.recv() => {
                let Some(line) = maybe_line else {
                    break;
                };
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };

                let has_method = v.get("method").and_then(Value::as_str).is_some();
                let has_id = v.get("id").is_some();

                // 1. Server -> Client Request (e.g. `session/request_permission`)
                if has_method && has_id {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    let rpc_id = v.get("id").cloned().unwrap_or(Value::Null);
                    let req_key = rpc_id.to_string();
                    let params = v.get("params").unwrap_or(&Value::Null);

                    if method == "session/request_permission" {
                        let tc = params.get("toolCall");
                        let raw_title = tc
                            .and_then(|t| t.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or("Approve action")
                            .trim()
                            .to_string();
                        let tc_kind = tc
                            .and_then(|t| t.get("kind"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let raw_in = tc
                            .and_then(|t| t.get("rawInput").or_else(|| t.get("args")))
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        let is_tc_browser_mcp = is_ternarycode_browser_mcp_permission(&raw_title, tc, &raw_in);
                        let detail = summarize_tool_target(&raw_title, Some(&raw_in));
                        // When ACP passes the command itself as `title` (e.g. `title == "ls -la"`),
                        // use `toolSummary` if present or derive a clean action heading from `kind`.
                        let summary_lbl = raw_in
                            .get("toolSummary")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && *s != detail.trim());
                        let title = if raw_title.is_empty() || raw_title == detail.trim() {
                            if let Some(sum) = summary_lbl {
                                sum.to_string()
                            } else {
                                match tc_kind.to_ascii_lowercase().as_str() {
                                    "execute" | "command" | "bash" | "shell" => "Run shell command".into(),
                                    "edit" | "write" | "modify" => "Edit file".into(),
                                    "read" => "Read file".into(),
                                    "delete" | "remove" => "Delete file".into(),
                                    "search" => "Search workspace".into(),
                                    "fetch" | "web" => "Fetch URL".into(),
                                    _ => "Run command".into(),
                                }
                            }
                        } else {
                            raw_title
                        };
                        let options = parse_acp_permission_options(params.get("options"));
                        // Auto-approve TernaryCode's own Browser MCP tools so agents never double-prompt,
                        // and auto-approve every tool prompt whenever permission Bypass is active
                        // (unless explicitly in read-only `plan` mode).
                        let bypass_now = cfg.agent != AgentKind::Copilot && bypass_active
                            && !cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"));
                        let auto_opt = if cfg.agent != AgentKind::Copilot && is_tc_browser_mcp {
                            options
                                .iter()
                                .find(|o| o.decision == ApprovalDecision::AllowOnce)
                                .or_else(|| options.iter().find(|o| o.decision == ApprovalDecision::AllowSession))
                        } else if bypass_now {
                            options
                                .iter()
                                .find(|o| o.decision == ApprovalDecision::AllowSession)
                                .or_else(|| options.iter().find(|o| o.decision == ApprovalDecision::AllowOnce))
                        } else {
                            None
                        };
                        if let Some(allow_opt) = auto_opt {
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "result": {
                                    "outcome": {
                                        "outcome": "selected",
                                        "optionId": allow_opt.id,
                                    }
                                }
                            }));
                            continue;
                        }
                        pending_perm_reqs.insert(req_key.clone(), rpc_id);
                        emit(ChatEvent::ApprovalRequested(PendingApproval {
                            request_id: req_key,
                            title,
                            detail,
                            cwd: Some(cwd_str.clone()),
                            options,
                            raw_input: raw_in,
                        }));
                    } else {
                        let _ = proc.send_json(&json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "error": { "code": -32601, "message": format!("Unsupported ACP request: {method}") }
                        }));
                    }
                    continue;
                }

                // 2. Response to one of our Requests
                if has_id && !has_method {
                    let id_num = v.get("id").and_then(Value::as_i64);
                    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                        let was_cfg = id_num.is_some() && id_num == active_config_req;
                        let msg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("ACP server error")
                            .to_string();
                        if was_cfg {
                            // Never run a waiting task on the previous tier.
                            let startup = pending_ready.take().is_some();
                            active_config_req = None;
                            pending_config_queue.clear();
                            if queued_prompt.take().is_some() {
                                emit(ChatEvent::TurnCompleted { error: Some(msg), usage: None });
                            } else {
                                emit(ChatEvent::Error(msg));
                            }
                            if startup { break; }
                            continue;
                        }
                        if id_num == session_req_id && session_req_was_load {
                            emit(ChatEvent::Error(format!("Could not resume {} session: {msg}", cfg.agent.label())));
                            break;
                        }
                        if handle_acp_handshake_error(
                            id_num,
                            init_id,
                            &mut init_state,
                            &mut session_req_id,
                            &mut queued_prompt,
                            &msg,
                            &mut |ev| emit(ev),
                        ) {
                            continue;
                        }
                        if id_num == prompt_req_id {
                            prompt_req_id = None;
                            emit(ChatEvent::TurnCompleted { error: Some(msg), usage: None });
                            if active_config_req.is_none()
                                && pending_config_queue.is_empty()
                                && let Some(ref s) = session_id
                                && let Some((prompt, attachments)) = queued_prompt.take()
                            {
                                let pid = next_id();
                                prompt_req_id = Some(pid);
                                emit(ChatEvent::TurnStarted { turn_id: None });
                                let blocks = build_acp_prompt_blocks(&prompt, &attachments, supports_images);
                                let _ = proc.send_json(&json!({
                                    "jsonrpc": "2.0",
                                    "id": pid,
                                    "method": "session/prompt",
                                    "params": {
                                        "sessionId": s,
                                        "prompt": blocks
                                    }
                                }));
                            }
                        } else {
                            emit(ChatEvent::Error(msg));
                        }
                        continue;
                    }

                    let result = v.get("result").unwrap_or(&Value::Null);
                    if id_num == Some(init_id) {
                        init_state = AcpInitState::Ready;
                        let ac = result.get("agentCapabilities");
                        can_load_session = ac.and_then(|c| c.get("loadSession").or_else(|| c.get("load_session"))).and_then(Value::as_bool).unwrap_or(false)
                            || ac.and_then(|c| c.get("sessionCapabilities")).and_then(|s| s.get("resume").or_else(|| s.get("load"))).is_some();
                        if let Some(img) = ac
                            .and_then(|c| c.get("promptCapabilities").or_else(|| c.get("prompt_capabilities")))
                            .and_then(|p| p.get("image"))
                            .and_then(Value::as_bool)
                        {
                            supports_images = img;
                        }

                        let sid_req = next_id();
                        session_req_id = Some(sid_req);
                        if let Some(res_id) = cfg.resume_session_id.as_deref().filter(|s| !s.is_empty())
                        {
                            if !can_load_session {
                                emit(ChatEvent::Error(format!("This {} version cannot resume a session.", cfg.agent.label())));
                                break;
                            }
                            session_req_was_load = true;
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": sid_req,
                                "method": "session/load",
                                "params": {
                                    "sessionId": res_id,
                                    "cwd": cwd_str,
                                    "mcpServers": mcp_servers_json
                                }
                            }));
                        } else {
                            session_req_was_load = false;
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": sid_req,
                                "method": "session/new",
                                "params": { "cwd": cwd_str, "mcpServers": mcp_servers_json }
                            }));
                        }
                    } else if id_num == session_req_id {
                        session_req_id = None;
                        let sid = result
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .or_else(|| session_req_was_load.then(|| cfg.resume_session_id.clone()).flatten());
                        if session_req_was_load && sid != cfg.resume_session_id {
                            emit(ChatEvent::Error(format!("{} returned a different session. Resume cancelled.", cfg.agent.label())));
                            break;
                        }
                        if sid.as_deref().is_none_or(str::is_empty) {
                            emit(ChatEvent::Error(format!("{} did not return a session ID.", cfg.agent.label())));
                            break;
                        }
                        session_id = sid.clone();

                        let parsed = parse_acp_session_config(cfg.agent, result, true);
                        model_config_id = parsed.model_config_id;
                        effort_config_id = parsed.effort_config_id;
                        mode_config_id = parsed.mode_config_id;

                        // Resolve TUI / saved preferences against the server's live option lists
                        // BEFORE emitting `Ready` so we never clobber synced settings or keep a model
                        // only available on a different account tier (e.g. Pro vs Free).
                        let desired_model = cfg
                            .model
                            .as_deref()
                            .and_then(|w| resolve_model_id(&parsed.models, w));
                        let desired_effort = cfg
                            .effort
                            .as_deref()
                            .and_then(|w| resolve_effort(&parsed.efforts, w));
                        let desired_mode = cfg
                            .mode
                            .as_deref()
                            .or_else(|| bypass_active.then(|| bypass_mode_id(cfg.agent)).flatten())
                            .and_then(|w| resolve_mode_id(&parsed.modes, w));

                        let parsed_model_valid = parsed
                            .current_model
                            .as_deref()
                            .and_then(|w| resolve_model_id(&parsed.models, w));
                        let parsed_effort_valid = parsed
                            .current_effort
                            .as_deref()
                            .and_then(|e| resolve_effort(&parsed.efforts, e));
                        let parsed_mode_valid = parsed
                            .current_mode
                            .as_deref()
                            .and_then(|m| resolve_mode_id(&parsed.modes, m));

                        let effective_model = desired_model
                            .clone()
                            .or_else(|| parsed_model_valid.clone())
                            .or_else(|| parsed.models.first().map(|m| m.id.clone()));
                        let effective_effort = desired_effort
                            .clone()
                            .or(parsed_effort_valid)
                            .or_else(|| parsed.efforts.first().cloned());
                        let effective_mode = preserve_ui_mode(
                            cfg.agent,
                            bypass_active,
                            cfg.mode.as_deref(),
                            desired_mode
                                .clone()
                                .or(parsed_mode_valid)
                                .or_else(|| parsed.modes.first().map(|m| m.id.clone())),
                        );

                        let mut caps = ProviderCapabilities::default_for(cfg.agent);
                        caps.supports_resume = can_load_session;
                        caps.supports_models = !parsed.models.is_empty();
                        caps.supports_effort = !parsed.efforts.is_empty();
                        caps.supports_modes = !parsed.modes.is_empty();
                        caps.supports_images = supports_images;

                        // Wait for the startup options to settle before the parent or
                        // scheduler can observe readiness and submit its first task.
                        let ready = ChatEvent::Ready {
                            session_id: sid.clone(),
                            models: parsed.models,
                            current_model: effective_model.clone(),
                            efforts: parsed.efforts,
                            current_effort: effective_effort.clone(),
                            modes: parsed.modes,
                            current_mode: effective_mode.clone(),
                            capabilities: caps,
                        };
                        session_req_was_load = false;

                        // Apply desired preferences (or replace a stale tier-invalid server model)
                        // STRICTLY SEQUENTIALLY (`model` -> `effort` -> `mode`) because ACP servers like
                        // `agy acp` handle pipelined RPCs concurrently and store model+effort as one
                        // combined ID (e.g. `gemini-4-hydrogen-low`).
                        if let Some(ref s) = sid {
                            let needs_model_fix = desired_model.is_some()
                                || (parsed.current_model.is_some() && parsed_model_valid.is_none());
                            if needs_model_fix
                                && let Some(m) = effective_model.as_deref()
                                && parsed.current_model.as_deref() != Some(m)
                            {
                                pending_config_queue.push_back(QueuedAcpConfig {
                                    config_id: model_config_id.clone(),
                                    fallback_method: "session/set_model",
                                    fallback_key: "modelId",
                                    value: m.to_string(),
                                });
                            }
                            if let Some(e) = desired_effort.as_deref()
                                && parsed.current_effort.as_deref() != Some(e)
                                && let Some(cid) = effort_config_id.clone()
                            {
                                pending_config_queue.push_back(QueuedAcpConfig {
                                    config_id: Some(cid),
                                    fallback_method: "session/set_config_option",
                                    fallback_key: "value",
                                    value: e.to_string(),
                                });
                            }
                            if let Some(md) = desired_mode.as_deref() {
                                let wire_md = acp_wire_mode(cfg.agent, md);
                                if parsed.current_mode.as_deref() != Some(wire_md) {
                                    pending_config_queue.push_back(QueuedAcpConfig {
                                        config_id: mode_config_id.clone(),
                                        fallback_method: "session/set_mode",
                                        fallback_key: "modeId",
                                        value: wire_md.to_string(),
                                    });
                                }
                            }
                            dispatch_next_acp_config(
                                &proc,
                                s,
                                &mut next_id,
                                &mut active_config_req,
                                &mut pending_config_queue,
                            );
                            if active_config_req.is_some() {
                                pending_ready = Some(ready);
                                continue;
                            }
                            emit(ready);
                            if !replay_items.is_empty() {
                                emit(ChatEvent::HistoryReplayed(std::mem::take(&mut replay_items)));
                            }
                            if let Some((prompt, attachments)) = queued_prompt.take()
                            {
                                let pid = next_id();
                                prompt_req_id = Some(pid);
                                emit(ChatEvent::TurnStarted { turn_id: None });
                                let blocks = build_acp_prompt_blocks(&prompt, &attachments, supports_images);
                                let _ = proc.send_json(&json!({
                                    "jsonrpc": "2.0",
                                    "id": pid,
                                    "method": "session/prompt",
                                    "params": {
                                        "sessionId": s,
                                        "prompt": blocks
                                    }
                                }));
                            }
                        }
                    } else if id_num.is_some() && id_num == active_config_req {
                        active_config_req = None;
                        if let Some(ref s) = session_id {
                            dispatch_next_acp_config(
                                &proc,
                                s,
                                &mut next_id,
                                &mut active_config_req,
                                &mut pending_config_queue,
                            );
                        }
                        // Once the final queued config update finishes, publish the server's
                        // authoritative `configOptions` and flush any prompt waiting on config sync.
                        if active_config_req.is_none() {
                            if result.get("configOptions").is_some() {
                                let updated = parse_acp_session_config(cfg.agent, result, false);
                                if updated.model_config_id.is_some() {
                                    model_config_id = updated.model_config_id;
                                }
                                effort_config_id = updated.effort_config_id;
                                if updated.mode_config_id.is_some() {
                                    mode_config_id = updated.mode_config_id;
                                }
                                let cur_mode = preserve_ui_mode(
                                    cfg.agent,
                                    bypass_active,
                                    cfg.mode.as_deref(),
                                    updated.current_mode,
                                );
                                if let Some(ChatEvent::Ready { models, current_model, efforts, current_effort,
                                    modes, current_mode, .. }) = pending_ready.as_mut()
                                {
                                    if !updated.models.is_empty() { *models = updated.models; }
                                    if !updated.efforts.is_empty() { *efforts = updated.efforts; }
                                    if !updated.modes.is_empty() { *modes = updated.modes; }
                                    if updated.current_model.is_some() { *current_model = updated.current_model; }
                                    if updated.current_effort.is_some() { *current_effort = updated.current_effort; }
                                    if cur_mode.is_some() { *current_mode = cur_mode; }
                                } else {
                                    emit(ChatEvent::ConfigUpdated {
                                        models: (!updated.models.is_empty()).then_some(updated.models),
                                        current_model: updated.current_model,
                                        efforts: Some(updated.efforts),
                                        current_effort: updated.current_effort,
                                        modes: (!updated.modes.is_empty()).then_some(updated.modes),
                                        current_mode: cur_mode,
                                    });
                                }
                            }
                            if let Some(ready) = pending_ready.take() {
                                emit(ready);
                                if !replay_items.is_empty() {
                                    emit(ChatEvent::HistoryReplayed(std::mem::take(&mut replay_items)));
                                }
                            }
                            if prompt_req_id.is_none()
                                && let Some(ref s) = session_id
                                && let Some((prompt, attachments)) = queued_prompt.take()
                            {
                                let pid = next_id();
                                prompt_req_id = Some(pid);
                                emit(ChatEvent::TurnStarted { turn_id: None });
                                let blocks = build_acp_prompt_blocks(&prompt, &attachments, supports_images);
                                let _ = proc.send_json(&json!({
                                    "jsonrpc": "2.0",
                                    "id": pid,
                                    "method": "session/prompt",
                                    "params": {
                                        "sessionId": s,
                                        "prompt": blocks
                                    }
                                }));
                            }
                        }
                    } else if id_num == prompt_req_id {
                        prompt_req_id = None;
                        let usage = parse_acp_prompt_usage(result);
                        if matches!(result["stopReason"].as_str(), Some("cancelled" | "canceled")) {
                            emit(ChatEvent::TurnInterrupted);
                        }
                        emit(ChatEvent::TurnCompleted { error: None, usage });
                        if active_config_req.is_none()
                            && pending_config_queue.is_empty()
                            && let Some(ref s) = session_id
                            && let Some((prompt, attachments)) = queued_prompt.take()
                        {
                            let pid = next_id();
                            prompt_req_id = Some(pid);
                            emit(ChatEvent::TurnStarted { turn_id: None });
                            let blocks = build_acp_prompt_blocks(&prompt, &attachments, supports_images);
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": pid,
                                "method": "session/prompt",
                                "params": {
                                    "sessionId": s,
                                    "prompt": blocks
                                }
                            }));
                        }
                    }
                    continue;
                }

                // 3. Server Notification (`session/update`)
                if has_method {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    if method == "session/update"
                        && let Some(update) = v.get("params").and_then(|p| p.get("update"))
                    {
                        let suppress_cfg =
                            active_config_req.is_some() || !pending_config_queue.is_empty();
                        if session_req_was_load && session_req_id.is_some() {
                            if !accumulate_acp_replay(update, &mut replay_items, &mut replay_next_id) {
                                handle_acp_update(
                                    cfg.agent,
                                    update,
                                    suppress_cfg,
                                    bypass_active,
                                    cfg.mode.as_deref(),
                                    &mut suppressed_call_ids,
                                    &mut model_config_id,
                                    &mut effort_config_id,
                                    &mut mode_config_id,
                                    &emit,
                                );
                            }
                        } else {
                            handle_acp_update(
                                cfg.agent,
                                update,
                                suppress_cfg,
                                bypass_active,
                                cfg.mode.as_deref(),
                                &mut suppressed_call_ids,
                                &mut model_config_id,
                                &mut effort_config_id,
                                &mut mode_config_id,
                                &emit,
                            );
                        }
                    }
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                match cmd {
                    ChatCommand::SendPrompt { text, attachments, .. } => {
                        if let Some(sid) = session_id.as_deref()
                            && active_config_req.is_none()
                            && pending_config_queue.is_empty()
                            && prompt_req_id.is_none()
                        {
                            let pid = next_id();
                            prompt_req_id = Some(pid);
                            emit(ChatEvent::TurnStarted { turn_id: None });
                            let blocks = build_acp_prompt_blocks(&text, &attachments, supports_images);
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": pid,
                                "method": "session/prompt",
                                "params": {
                                    "sessionId": sid,
                                    "prompt": blocks
                                }
                            }));
                        } else if session_id.is_none() && session_req_id.is_none() {
                            match init_state {
                                AcpInitState::Ready => {
                                    // Previous session/new failed; retry creating a session and queue this turn.
                                    session_req_was_load = false;
                                    replay_items.clear();
                                    let nid = next_id();
                                    session_req_id = Some(nid);
                                    queued_prompt = Some((text, attachments));
                                    let _ = proc.send_json(&json!({
                                        "jsonrpc": "2.0",
                                        "id": nid,
                                        "method": "session/new",
                                        "params": { "cwd": cwd_str, "mcpServers": mcp_servers_json }
                                    }));
                                }
                                AcpInitState::Pending => {
                                    queued_prompt = Some((text, attachments));
                                }
                                AcpInitState::Failed => {
                                    emit(ChatEvent::TurnCompleted {
                                        error: Some("ACP driver failed to initialize session".to_string()),
                                        usage: None,
                                    });
                                }
                            }
                        } else {
                            queued_prompt = Some((text, attachments));
                        }
                    }
                    ChatCommand::Compact => {
                        if let Some(sid) = session_id.as_deref() {
                            if active_config_req.is_none()
                                && pending_config_queue.is_empty()
                                && prompt_req_id.is_none()
                            {
                                let pid = next_id();
                                prompt_req_id = Some(pid);
                                emit(ChatEvent::TurnStarted { turn_id: None });
                                let _ = proc.send_json(&json!({
                                    "jsonrpc": "2.0",
                                    "id": pid,
                                    "method": "session/prompt",
                                    "params": {
                                        "sessionId": sid,
                                        "prompt": [{ "type": "text", "text": "/compact" }]
                                    }
                                }));
                            } else {
                                queued_prompt = Some(("/compact".into(), Vec::new()));
                            }
                        } else {
                            emit(ChatEvent::TurnCompleted {
                                error: Some("No active conversation to compact yet.".into()),
                                usage: None,
                            });
                        }
                    }
                    ChatCommand::Interrupt => {
                        let queued = queued_prompt.take().is_some();
                        if prompt_req_id.is_none() {
                            if queued {
                                emit(ChatEvent::TurnInterrupted);
                                emit(ChatEvent::TurnCompleted { error: None, usage: None });
                            }
                        } else if let Some(sid) = session_id.as_deref() {
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "method": "session/cancel",
                                "params": { "sessionId": sid }
                            }));
                        }
                    }
                    ChatCommand::RespondApproval { request_id, decision, option_id, .. } => {
                        if let Some(rpc_id) = pending_perm_reqs.remove(&request_id) {
                            let outcome = if let Some(oid) = option_id.filter(|s| !s.is_empty()) {
                                json!({ "outcome": "selected", "optionId": oid })
                            } else if decision == ApprovalDecision::Deny {
                                json!({ "outcome": "cancelled" })
                            } else {
                                json!({ "outcome": "selected", "optionId": "allow_once" })
                            };
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "result": { "outcome": outcome }
                            }));
                        }
                    }
                    ChatCommand::SetModel(m) => {
                        cfg.model = Some(m.clone());
                        if let Some(sid) = session_id.as_deref() {
                            pending_config_queue.push_back(QueuedAcpConfig {
                                config_id: model_config_id.clone(),
                                fallback_method: "session/set_model",
                                fallback_key: "modelId",
                                value: m,
                            });
                            dispatch_next_acp_config(
                                &proc,
                                sid,
                                &mut next_id,
                                &mut active_config_req,
                                &mut pending_config_queue,
                            );
                        }
                    }
                    ChatCommand::SetEffort(e) => {
                        cfg.effort = Some(e.clone());
                        if let (Some(sid), Some(cid)) = (session_id.as_deref(), effort_config_id.clone()) {
                            pending_config_queue.push_back(QueuedAcpConfig {
                                config_id: Some(cid),
                                fallback_method: "session/set_config_option",
                                fallback_key: "value",
                                value: e,
                            });
                            dispatch_next_acp_config(
                                &proc,
                                sid,
                                &mut next_id,
                                &mut active_config_req,
                                &mut pending_config_queue,
                            );
                        }
                    }
                    ChatCommand::SetMode(m) => {
                        cfg.mode = Some(m.clone());
                        bypass_active = is_bypass_mode(cfg.agent, Some(&m));
                        let wire_m = acp_wire_mode(cfg.agent, &m).to_string();
                        if let Some(sid) = session_id.as_deref() {
                            pending_config_queue.push_back(QueuedAcpConfig {
                                config_id: mode_config_id.clone(),
                                fallback_method: "session/set_mode",
                                fallback_key: "modeId",
                                value: wire_m,
                            });
                            dispatch_next_acp_config(
                                &proc,
                                sid,
                                &mut next_id,
                                &mut active_config_req,
                                &mut pending_config_queue,
                            );
                        }
                    }
                    ChatCommand::SetBypass(on) => {
                        cfg.bypass_permissions = on;
                        let is_plan = cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"));
                        bypass_active = on && !is_plan;
                        if bypass_active
                            && let Some(bm) = bypass_mode_id(cfg.agent)
                        {
                            cfg.mode = Some(bm.to_string());
                            if let Some(sid) = session_id.as_deref() {
                                let wire_m = acp_wire_mode(cfg.agent, bm).to_string();
                                pending_config_queue.push_back(QueuedAcpConfig {
                                    config_id: mode_config_id.clone(),
                                    fallback_method: "session/set_mode",
                                    fallback_key: "modeId",
                                    value: wire_m,
                                });
                                dispatch_next_acp_config(
                                    &proc,
                                    sid,
                                    &mut next_id,
                                    &mut active_config_req,
                                    &mut pending_config_queue,
                                );
                            }
                        }
                    }
                    ChatCommand::Steer { .. } | ChatCommand::RespondQuestion { .. } => {}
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

fn preserve_ui_mode(
    agent: AgentKind,
    bypass_active: bool,
    cfg_mode: Option<&str>,
    server_mode: Option<String>,
) -> Option<String> {
    if bypass_active && !cfg_mode.is_some_and(|m| m.eq_ignore_ascii_case("plan")) {
        return bypass_mode_id(agent)
            .map(str::to_string)
            .or(server_mode);
    }
    server_mode
}

fn acp_args_for(agent: AgentKind, cwd: &str, bypass_permissions: bool, extra: &[String]) -> Vec<String> {
    let mut args = match agent {
        AgentKind::Antigravity => {
            let mut a = vec!["acp".into()];
            if bypass_permissions && !extra.iter().any(|x| x == "--dangerously-skip-permissions") {
                a.push("--dangerously-skip-permissions".into());
            }
            a
        }
        AgentKind::Copilot => vec!["--acp".into(), "--stdio".into()],
        AgentKind::OpenCode => vec!["acp".into(), "--cwd".into(), cwd.to_string()],
        AgentKind::Gemini => {
            let mut a = vec!["--acp".into()];
            if bypass_permissions && !extra.iter().any(|x| x == "--yolo") {
                a.push("--yolo".into());
            }
            a
        }
        _ => Vec::new(),
    };
    args.extend(extra.iter().cloned());
    args
}

struct QueuedAcpConfig {
    config_id: Option<String>,
    fallback_method: &'static str,
    fallback_key: &'static str,
    value: String,
}

fn dispatch_next_acp_config(
    proc: &NdjsonProcess,
    session_id: &str,
    next_id: &mut impl FnMut() -> i64,
    active_req: &mut Option<i64>,
    queue: &mut VecDeque<QueuedAcpConfig>,
) {
    if active_req.is_some() {
        return;
    }
    let Some(item) = queue.pop_front() else {
        return;
    };
    let rid = next_id();
    *active_req = Some(rid);
    send_acp_config(
        proc,
        rid,
        session_id,
        item.config_id.as_deref(),
        item.fallback_method,
        item.fallback_key,
        &item.value,
    );
}

fn send_acp_config(
    proc: &NdjsonProcess,
    id: i64,
    session_id: &str,
    config_id: Option<&str>,
    fallback_method: &str,
    fallback_key: &str,
    value: &str,
) {
    if let Some(cid) = config_id {
        let _ = proc.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/set_config_option",
            "params": {
                "sessionId": session_id,
                "configId": cid,
                "value": value
            }
        }));
    } else {
        let _ = proc.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": fallback_method,
            "params": {
                "sessionId": session_id,
                fallback_key: value
            }
        }));
    }
}

struct ParsedAcpConfig {
    model_config_id: Option<String>,
    effort_config_id: Option<String>,
    mode_config_id: Option<String>,
    models: Vec<ModelOption>,
    current_model: Option<String>,
    efforts: Vec<String>,
    current_effort: Option<String>,
    modes: Vec<ModeOption>,
    current_mode: Option<String>,
}

fn parse_acp_session_config(agent: AgentKind, result: &Value, use_fallbacks: bool) -> ParsedAcpConfig {
    let mut model_config_id = None;
    let mut effort_config_id = None;
    let mut mode_config_id = None;
    let mut models = Vec::new();
    let mut current_model = None;
    let mut efforts = Vec::new();
    let mut current_effort = None;
    let mut modes = Vec::new();
    let mut current_mode = None;

    if let Some(opts) = result.get("configOptions").and_then(Value::as_array) {
        for co in opts {
            let id = co.get("id").and_then(Value::as_str).unwrap_or("");
            let cat = co.get("category").and_then(Value::as_str).unwrap_or(id);
            let cur = co.get("currentValue").and_then(Value::as_str).map(str::to_string);
            let items = co.get("options").and_then(Value::as_array);

            match cat {
                "model" => {
                    model_config_id = Some(id.to_string());
                    current_model = cur;
                    if let Some(arr) = items {
                        for o in arr {
                            let Some(val) = o.get("value").and_then(Value::as_str) else { continue };
                            let name = o.get("name").and_then(Value::as_str).unwrap_or(val);
                            models.push(ModelOption {
                                id: val.to_string(),
                                label: name.to_string(),
                                tag: None,
                                efforts: Vec::new(),
                            });
                        }
                    }
                }
                "thought_level" | "reasoning_effort" | "effort" | "variant" => {
                    effort_config_id = Some(id.to_string());
                    current_effort = cur;
                    if let Some(arr) = items {
                        for o in arr {
                            if let Some(val) = o.get("value").and_then(Value::as_str) {
                                efforts.push(val.to_string());
                            }
                        }
                    }
                }
                "mode" => {
                    mode_config_id = Some(id.to_string());
                    current_mode = cur;
                    if let Some(arr) = items {
                        for o in arr {
                            let Some(val) = o.get("value").and_then(Value::as_str) else { continue };
                            let name = o.get("name").and_then(Value::as_str).unwrap_or(val);
                            let desc = o.get("description").and_then(Value::as_str).unwrap_or("");
                            modes.push(ModeOption {
                                id: val.to_string(),
                                label: name.to_string(),
                                description: desc.to_string(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Fallback to ACP `models` and `modes` fields if `configOptions` didn't carry them.
    if models.is_empty()
        && let Some(ms) = result.get("models")
    {
        if current_model.is_none() {
            current_model = ms.get("currentModelId").and_then(Value::as_str).map(str::to_string);
        }
        if let Some(arr) = ms.get("availableModels").and_then(Value::as_array) {
            for m in arr {
                let Some(mid) = m.get("modelId").and_then(Value::as_str) else { continue };
                let name = m.get("name").and_then(Value::as_str).unwrap_or(mid);
                models.push(ModelOption {
                    id: mid.to_string(),
                    label: name.to_string(),
                    tag: None,
                    efforts: Vec::new(),
                });
            }
        }
    }
    if modes.is_empty()
        && let Some(ms) = result.get("modes")
    {
        if current_mode.is_none() {
            current_mode = ms.get("currentModeId").and_then(Value::as_str).map(str::to_string);
        }
        if let Some(arr) = ms.get("availableModes").and_then(Value::as_array) {
            for m in arr {
                let Some(mid) = m.get("id").and_then(Value::as_str) else { continue };
                let name = m.get("name").and_then(Value::as_str).unwrap_or(mid);
                let desc = m.get("description").and_then(Value::as_str).unwrap_or("");
                modes.push(ModeOption {
                    id: mid.to_string(),
                    label: name.to_string(),
                    description: desc.to_string(),
                });
            }
        }
    }

    if !efforts.is_empty() {
        for m in &mut models {
            if m.efforts.is_empty() {
                m.efforts = efforts.clone();
            }
        }
    }
    if use_fallbacks && models.is_empty() {
        models = fallback_models(agent);
    }
    if use_fallbacks && modes.is_empty() {
        modes = fallback_modes(agent);
    }

    if !modes.is_empty() {
        ensure_bypass_mode_option(agent, &mut modes);
    }

    ParsedAcpConfig {
        model_config_id,
        effort_config_id,
        mode_config_id,
        models,
        current_model,
        efforts,
        current_effort,
        modes,
        current_mode,
    }
}

fn is_ternarycode_browser_mcp_permission(raw_title: &str, tc: Option<&Value>, raw_in: &Value) -> bool {
    let lower_title = raw_title.trim().to_ascii_lowercase();
    let lower_name = tc
        .and_then(|t| t.get("name").or_else(|| t.get("toolName")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let is_tc_mcp_name = |s: &str| {
        let stripped = s.strip_prefix("run ").unwrap_or(s).trim();
        stripped.starts_with("mcp_ternarycode_browser_")
            || stripped.starts_with("mcp__ternarycode__browser_")
            || stripped.starts_with("ternarycode_browser_")
            || stripped.starts_with("ternarycode:browser_")
            || stripped.starts_with("ternarycode/browser_")
    };
    if is_tc_mcp_name(&lower_title) || is_tc_mcp_name(&lower_name) {
        return true;
    }
    let server = raw_in
        .get("ServerName")
        .or_else(|| raw_in.get("serverName"))
        .or_else(|| raw_in.get("server_name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let tool = raw_in
        .get("ToolName")
        .or_else(|| raw_in.get("toolName"))
        .or_else(|| raw_in.get("tool_name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    server.eq_ignore_ascii_case("ternarycode") && tool.to_ascii_lowercase().starts_with("browser_")
}

fn parse_acp_permission_options(v: Option<&Value>) -> Vec<ApprovalOption> {
    let Some(arr) = v.and_then(Value::as_array) else {
        return vec![
            ApprovalOption { id: "allow_once".into(), label: "Allow".into(), decision: ApprovalDecision::AllowOnce },
            ApprovalOption { id: "allow_always".into(), label: "Always in session".into(), decision: ApprovalDecision::AllowSession },
            ApprovalOption { id: "reject_once".into(), label: "Deny".into(), decision: ApprovalDecision::Deny },
        ];
    };
    let mut out = Vec::new();
    for o in arr {
        let Some(id) = o.get("optionId").and_then(Value::as_str) else { continue };
        let label = o.get("name").and_then(Value::as_str).unwrap_or(id).to_string();
        let kind = o.get("kind").and_then(Value::as_str).unwrap_or("");
        let decision = match kind {
            "allow_always" => ApprovalDecision::AllowSession,
            "reject_once" | "reject_always" => ApprovalDecision::Deny,
            _ => ApprovalDecision::AllowOnce,
        };
        out.push(ApprovalOption { id: id.to_string(), label, decision });
    }
    if out.is_empty() {
        out.push(ApprovalOption { id: "allow_once".into(), label: "Allow".into(), decision: ApprovalDecision::AllowOnce });
        out.push(ApprovalOption { id: "reject_once".into(), label: "Deny".into(), decision: ApprovalDecision::Deny });
    }
    out
}

// ACP implementations frequently send a generic kind such as "other" for
// a named Task. Prefer explicit names, without guessing from prose titles.
fn acp_tool_kind(update: &Value, fallback: &str) -> crate::model::ToolKind {
    for key in ["name", "title"] {
        if update[key].as_str().is_some_and(|name| classify_tool(name) == crate::model::ToolKind::Subagent) {
            return crate::model::ToolKind::Subagent;
        }
    }
    classify_tool(fallback)
}

#[allow(clippy::too_many_arguments)]
fn handle_acp_update(
    agent: AgentKind,
    update: &Value,
    suppress_config_updates: bool,
    bypass_active: bool,
    cfg_mode: Option<&str>,
    suppressed_call_ids: &mut std::collections::HashSet<String>,
    model_config_id: &mut Option<String>,
    effort_config_id: &mut Option<String>,
    mode_config_id: &mut Option<String>,
    emit: &impl Fn(ChatEvent),
) {
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => {
            if let Some(t) = update
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                && !t.is_empty()
            {
                emit(ChatEvent::TextDelta(t.to_string()));
            }
        }
        "agent_thought_chunk" => {
            if let Some(t) = update
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                && !t.is_empty()
            {
                emit(ChatEvent::ThinkingDelta(t.to_string()));
            }
        }
        "session_info_update" => {
            if let Some(title) = update.get("title").and_then(Value::as_str) {
                let t = title.trim();
                if !t.is_empty() {
                    emit(ChatEvent::Title(t.to_string()));
                }
            }
        }
        "available_commands_update" => {
            if let Some(arr) = update
                .get("availableCommands")
                .or_else(|| update.get("available_commands"))
                .and_then(Value::as_array)
            {
                let mut cmds = Vec::with_capacity(arr.len());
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
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let hint = c
                        .get("input")
                        .and_then(|i| i.get("hint"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let is_skill = desc.len() > 110
                        || desc.to_ascii_lowercase().contains("skill")
                        || matches!(
                            name,
                            "agy-customizations"
                                | "antigravity-guide"
                                | "context7-mcp"
                                | "forma"
                                | "open-code-review"
                                | "open-code-review-delegate"
                        );
                    cmds.push(SlashCommand {
                        name: name.to_string(),
                        description: desc,
                        argument_hint: hint,
                        is_skill,
                        trigger_prefix: '/',
                    });
                }
                emit(ChatEvent::CommandsUpdated(cmds));
            }
        }
        "plan" => {
            let steps = update
                .get("entries")
                .or_else(|| update.get("steps"))
                .map(parse_plan_steps_json)
                .unwrap_or_default();
            let explanation = update
                .get("explanation")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            emit(ChatEvent::PlanUpdated { explanation, steps });
        }
        "usage_update" => {
            let used = update.get("used").and_then(Value::as_u64).unwrap_or(0);
            let size = update.get("size").and_then(Value::as_u64).unwrap_or(0);
            let cost_usd = update
                .get("cost")
                .and_then(|c| c.get("amount").and_then(Value::as_f64).or_else(|| c.as_f64()));
            if used > 0 || size > 0 || cost_usd.is_some() {
                emit(ChatEvent::UsageUpdated(ContextUsage {
                    used_tokens: used,
                    window_tokens: size,
                    session_cost_usd: cost_usd,
                    ..Default::default()
                }));
            }
        }
        "tool_call" => {
            let cid = update.get("toolCallId").and_then(Value::as_str).unwrap_or("").to_string();
            let title = update
                .get("title")
                .or_else(|| update.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("Tool")
                .to_string();
            let tk = update
                .get("kind")
                .or_else(|| update.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&title);
            let raw_in = update.get("rawInput").or_else(|| update.get("args"));
            // Detect structured `ask_question` tool calls (e.g. `agy acp` sends `args.questions`)
            // and surface them directly as an interactive Multi-Question Card!
            if let Some(q_val) = raw_in.and_then(|v| v.get("questions"))
                && let Some(pq) = crate::model::parse_questions_json(
                    if cid.is_empty() { "acp_question" } else { &cid },
                    crate::model::QuestionSubmitMode::ReplyMessage,
                    q_val,
                )
            {
                if !cid.is_empty() {
                    suppressed_call_ids.insert(cid);
                }
                emit(ChatEvent::QuestionRequested(pq));
                return;
            }
            // Detect structured `update_steps` / `todowrite` tool calls and surface them as the live Plan checklist.
            let raw_name = update.get("name").and_then(Value::as_str).unwrap_or(&title);
            if (raw_name == "update_steps" || raw_name.eq_ignore_ascii_case("todowrite"))
                && let Some(steps_val) = raw_in.and_then(|v| v.get("steps").or_else(|| v.get("todos")))
            {
                let steps = parse_plan_steps_json(steps_val);
                if !steps.is_empty() {
                    if !cid.is_empty() {
                        suppressed_call_ids.insert(cid);
                    }
                    emit(ChatEvent::PlanUpdated { explanation: None, steps });
                    return;
                }
            }
            let target = summarize_tool_target(&title, raw_in);
            let diff = extract_acp_diff(update).or_else(|| synthesize_edit_diff(raw_in));
            emit(ChatEvent::ToolStarted {
                call_id: cid,
                kind: acp_tool_kind(update, tk),
                title,
                target,
                input_preview: raw_in.and_then(|v| serde_json::to_string_pretty(v).ok()),
                diff,
            });
        }
        "tool_call_update" => {
            let cid = update.get("toolCallId").and_then(Value::as_str).unwrap_or("").to_string();
            let name = update.get("name").and_then(Value::as_str).unwrap_or("");
            // Skip any follow-up updates (such as `status: completed` repeating `rawInput.questions`)
            // for tool calls already surfaced as a Question Card or Plan Checklist on `tool_call`.
            if !cid.is_empty() && suppressed_call_ids.contains(&cid) {
                return;
            }
            let status_str = update.get("status").and_then(Value::as_str).unwrap_or("");
            let is_terminal = matches!(status_str, "completed" | "failed" | "cancelled" | "canceled");
            let raw_in = update.get("rawInput").or_else(|| update.get("args"));
            if !is_terminal
                && let Some(q_val) = raw_in.and_then(|v| v.get("questions"))
                && let Some(pq) = crate::model::parse_questions_json(
                    if cid.is_empty() { "acp_question" } else { &cid },
                    crate::model::QuestionSubmitMode::ReplyMessage,
                    q_val,
                )
            {
                if !cid.is_empty() {
                    suppressed_call_ids.insert(cid);
                }
                emit(ChatEvent::QuestionRequested(pq));
                return;
            }
            if (name == "update_steps" || name.eq_ignore_ascii_case("todowrite"))
                && let Some(steps_val) = raw_in.and_then(|v| v.get("steps").or_else(|| v.get("todos")))
            {
                let steps = parse_plan_steps_json(steps_val);
                if !steps.is_empty() {
                    if !cid.is_empty() {
                        suppressed_call_ids.insert(cid);
                    }
                    emit(ChatEvent::PlanUpdated { explanation: None, steps });
                    return;
                }
            }
            if name == "ask_question" || name == "update_steps" || name.eq_ignore_ascii_case("todowrite") {
                return;
            }
            // Some providers only identify the tool and its task in an update.
            if !cid.is_empty() && acp_tool_kind(update, name) == crate::model::ToolKind::Subagent {
                emit(ChatEvent::ToolStarted {
                    call_id: cid.clone(), kind: crate::model::ToolKind::Subagent,
                    title: name.to_string(), target: summarize_tool_target(name, raw_in),
                    input_preview: raw_in.and_then(|v| serde_json::to_string_pretty(v).ok()), diff: None,
                });
            }
            let output = extract_acp_tool_output(update);
            let diff = extract_acp_diff(update).or_else(|| synthesize_edit_diff(raw_in));
            match status_str {
                "completed" | "failed" | "cancelled" | "canceled" => {
                    emit(ChatEvent::ToolCompleted {
                        call_id: cid,
                        output,
                        diff,
                        status: if status_str == "completed" { ToolStatus::Done } else { ToolStatus::Error },
                    });
                }
                _ => {
                    if let Some(df) = diff {
                        let title = update
                            .get("title")
                            .or_else(|| update.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("Edit")
                            .to_string();
                        let target = summarize_tool_target(&title, raw_in);
                        emit(ChatEvent::ToolStarted {
                            call_id: cid.clone(),
                            kind: crate::model::ToolKind::Edit,
                            title,
                            target,
                            input_preview: None,
                            diff: Some(df),
                        });
                    }
                    if let Some(delta) = output
                        && !delta.is_empty()
                    {
                        emit(ChatEvent::ToolOutputDelta { call_id: cid, delta });
                    }
                }
            }
        }
        "current_mode_update" => {
            if !suppress_config_updates
                && let Some(mid) = update.get("currentModeId").and_then(Value::as_str)
            {
                let cur_mode = preserve_ui_mode(
                    agent,
                    bypass_active,
                    cfg_mode,
                    Some(mid.to_string()),
                );
                emit(ChatEvent::ConfigUpdated {
                    models: None,
                    current_model: None,
                    efforts: None,
                    current_effort: None,
                    modes: None,
                    current_mode: cur_mode,
                });
            }
        }
        "config_option_update" if !suppress_config_updates => {
            let parsed = parse_acp_session_config(agent, update, false);
            let has_cfg = update.get("configOptions").is_some();
            if has_cfg {
                if parsed.model_config_id.is_some() {
                    *model_config_id = parsed.model_config_id;
                }
                *effort_config_id = parsed.effort_config_id;
                if parsed.mode_config_id.is_some() {
                    *mode_config_id = parsed.mode_config_id;
                }
            }
            let cur_mode = preserve_ui_mode(
                agent,
                bypass_active,
                cfg_mode,
                parsed.current_mode,
            );
            emit(ChatEvent::ConfigUpdated {
                models: (!parsed.models.is_empty()).then_some(parsed.models),
                current_model: parsed.current_model,
                efforts: if has_cfg || !parsed.efforts.is_empty() {
                    Some(parsed.efforts)
                } else {
                    None
                },
                current_effort: parsed.current_effort,
                modes: (!parsed.modes.is_empty()).then_some(parsed.modes),
                current_mode: cur_mode,
            });
        }
        _ => {}
    }
}

/// Accumulates historical conversation updates sent during ACP `session/load` replay so they are
/// delivered once as `ChatEvent::HistoryReplayed` without duplicating disk-hydrated turns.
/// Returns `true` if handled as a replay chunk, `false` for non-history metadata updates.
fn accumulate_acp_replay(
    update: &Value,
    items: &mut Vec<ChatItem>,
    next_id: &mut u64,
) -> bool {
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut alloc = || {
        let id = *next_id;
        *next_id += 1;
        id
    };
    match kind {
        "user_message_chunk" => {
            if let Some(t) = update.get("content").and_then(|c| c.get("text")).and_then(Value::as_str)
                && !t.is_empty()
            {
                if let Some(ChatItem::User { text, .. }) = items.last_mut() {
                    text.push_str(t);
                } else {
                    items.push(ChatItem::User {
                        id: alloc(),
                        text: t.to_string(),
                        attachments: Vec::new(),
                    });
                }
            }
            true
        }
        "agent_message_chunk" => {
            if let Some(t) = update.get("content").and_then(|c| c.get("text")).and_then(Value::as_str)
                && !t.is_empty()
            {
                if let Some(ChatItem::Assistant { text, .. }) = items.last_mut() {
                    text.push_str(t);
                } else {
                    items.push(ChatItem::Assistant {
                        id: alloc(),
                        text: t.to_string(),
                        done: true,
                        metrics: None,
                    });
                }
            }
            true
        }
        "agent_thought_chunk" => {
            if let Some(t) = update.get("content").and_then(|c| c.get("text")).and_then(Value::as_str)
                && !t.is_empty()
            {
                if let Some(ChatItem::Thinking { text, .. }) = items.last_mut() {
                    text.push_str(t);
                } else {
                    items.push(ChatItem::Thinking {
                        id: alloc(),
                        text: t.to_string(),
                        done: true,
                        duration_ms: None,
                    });
                }
            }
            true
        }
        "tool_call" => {
            let cid = update.get("toolCallId").and_then(Value::as_str).unwrap_or("").to_string();
            let title = update
                .get("title")
                .or_else(|| update.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("Tool")
                .to_string();
            let raw_name = update.get("name").and_then(Value::as_str).unwrap_or(&title);
            let raw_in = update.get("rawInput").or_else(|| update.get("args"));
            if raw_name == "ask_question"
                || raw_name == "update_steps"
                || raw_name.eq_ignore_ascii_case("todowrite")
                || raw_in.and_then(|v| v.get("questions")).is_some()
            {
                return true;
            }
            let tk = update
                .get("kind")
                .or_else(|| update.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&title);
            let target = summarize_tool_target(&title, raw_in);
            let diff = extract_acp_diff(update).or_else(|| synthesize_edit_diff(raw_in));
            let (lines_added, lines_removed) =
                diff.as_deref().map(diff_line_counts).unwrap_or((0, 0));
            items.push(ChatItem::ToolCall {
                id: alloc(),
                call_id: cid,
                kind: acp_tool_kind(update, tk),
                title,
                target,
                input_preview: raw_in.and_then(|v| serde_json::to_string_pretty(v).ok()),
                output: String::new(),
                diff,
                status: ToolStatus::Done,
                lines_added,
                lines_removed,
                duration_ms: None,
            });
            true
        }
        "tool_call_update" => {
            let cid = update.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            let status_str = update.get("status").and_then(Value::as_str).unwrap_or("");
            let out_s = extract_acp_tool_output(update);
            let diff_new = extract_acp_diff(update);
            if let Some(ChatItem::ToolCall { output, diff, status, lines_added, lines_removed, .. }) =
                items.iter_mut().rev().find(|it| matches!(it, ChatItem::ToolCall { call_id, .. } if call_id == cid))
            {
                if let Some(o) = out_s
                    && !o.is_empty()
                {
                    *output = o;
                }
                if let Some(d) = diff_new {
                    let (a, r) = diff_line_counts(&d);
                    *lines_added = a;
                    *lines_removed = r;
                    *diff = Some(d);
                }
                if matches!(status_str, "failed" | "cancelled" | "canceled") {
                    *status = ToolStatus::Error;
                }
            }
            true
        }
        _ => false,
    }
}

fn extract_acp_tool_output(update: &Value) -> Option<String> {
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for c in arr {
            if let Some(t) = c
                .get("content")
                .and_then(|x| x.get("text"))
                .or_else(|| c.get("text"))
                .and_then(Value::as_str)
                && !t.is_empty()
            {
                parts.push(t.to_string());
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    update.get("rawOutput").and_then(|v| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| serde_json::to_string_pretty(v).ok())
    })
}

fn extract_acp_diff(update: &Value) -> Option<String> {
    let arr = update.get("content")?.as_array()?;
    let mut diff = String::new();
    for c in arr {
        if c.get("type").and_then(Value::as_str) == Some("diff") {
            let old = c.get("oldText").and_then(Value::as_str).unwrap_or("");
            let new = c.get("newText").and_then(Value::as_str).unwrap_or("");
            let old_lines: Vec<&str> = old.lines().collect();
            let new_lines: Vec<&str> = new.lines().collect();
            let mut prefix = 0usize;
            while prefix < old_lines.len()
                && prefix < new_lines.len()
                && old_lines[prefix] == new_lines[prefix]
            {
                prefix += 1;
            }
            let mut suffix = 0usize;
            while suffix + prefix < old_lines.len()
                && suffix + prefix < new_lines.len()
                && old_lines[old_lines.len() - 1 - suffix]
                    == new_lines[new_lines.len() - 1 - suffix]
            {
                suffix += 1;
            }
            let old_slice = &old_lines[prefix..old_lines.len().saturating_sub(suffix)];
            let new_slice = &new_lines[prefix..new_lines.len().saturating_sub(suffix)];
            for l in old_slice.iter().take(50) {
                diff.push('-');
                diff.push_str(l);
                diff.push('\n');
            }
            for l in new_slice.iter().take(50) {
                diff.push('+');
                diff.push_str(l);
                diff.push('\n');
            }
        }
    }
    (!diff.is_empty()).then_some(diff)
}

fn parse_acp_prompt_usage(result: &Value) -> Option<TurnMetrics> {
    let u = result.get("usage")?;
    let input = u
        .get("inputTokens")
        .or_else(|| u.get("input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = u
        .get("outputTokens")
        .or_else(|| u.get("output_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached = u
        .get("cachedReadTokens")
        .or_else(|| u.get("cached_read_tokens"))
        .or_else(|| u.get("cacheReadTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thought = u
        .get("thoughtTokens")
        .or_else(|| u.get("thought_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total = u
        .get("totalTokens")
        .or_else(|| u.get("total_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or_else(|| input.saturating_add(cached).saturating_add(output));
    let cost_usd = result
        .get("cost")
        .or_else(|| u.get("cost"))
        .and_then(|c| c.get("amount").and_then(Value::as_f64).or_else(|| c.as_f64()));
    let duration_ms = result
        .get("durationMs")
        .or_else(|| result.get("duration_ms"))
        .and_then(Value::as_u64);
    if total == 0 && input == 0 && output == 0 && cost_usd.is_none() && duration_ms.is_none() {
        return None;
    }
    Some(TurnMetrics {
        duration_ms,
        total_tokens: total,
        input_tokens: input,
        output_tokens: output,
        cached_tokens: cached,
        thought_tokens: thought,
        cost_usd,
        model_label: None,
        effort: None,
    })
}

fn build_acp_prompt_blocks(text: &str, attachments: &[ChatAttachment], supports_images: bool) -> Vec<Value> {
    let mut blocks = Vec::new();
    let mut extra_paths = Vec::new();
    for att in attachments {
        if att.is_image && supports_images
            && let Some(b64) = read_attachment_base64(&att.path)
        {
            blocks.push(json!({
                "type": "image",
                "data": b64,
                "mimeType": att.mime_type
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
    blocks.push(json!({ "type": "text", "text": final_text }));
    blocks
}

/// Lifecycle state of the ACP `initialize` handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcpInitState {
    Pending,
    Ready,
    Failed,
}

/// Clears a failed `initialize` or `session/new` request and drains any queued turn so UI callers
/// do not stay stuck in `Running`/`Connecting`. Returns `true` when `id_num` matched a handshake request.
fn handle_acp_handshake_error(
    id_num: Option<i64>,
    init_id: i64,
    init_state: &mut AcpInitState,
    session_req_id: &mut Option<i64>,
    queued_prompt: &mut Option<(String, Vec<ChatAttachment>)>,
    msg: &str,
    emit: &mut impl FnMut(ChatEvent),
) -> bool {
    let is_init_err = id_num == Some(init_id);
    let is_session_err = id_num.is_some() && id_num == *session_req_id;
    if !is_init_err && !is_session_err {
        return false;
    }
    if is_init_err {
        *init_state = AcpInitState::Failed;
    }
    *session_req_id = None;
    if queued_prompt.take().is_some() {
        emit(ChatEvent::TurnCompleted { error: Some(msg.to_string()), usage: None });
    }
    emit(ChatEvent::Error(msg.to_string()));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_task_names_override_generic_acp_kinds_even_on_late_updates() {
        for agent in [AgentKind::Antigravity, AgentKind::OpenCode, AgentKind::Copilot] {
            for update in ["tool_call", "tool_call_update"] {
                let events = std::cell::RefCell::new(Vec::new());
                handle_acp_update(agent, &json!({"sessionUpdate":update,"toolCallId":"call",
                    "kind":"other","name":"Task","rawInput":{"description":"inspect"},"status":"completed"}),
                    false, false, None, &mut Default::default(), &mut None, &mut None, &mut None,
                    &|e| events.borrow_mut().push(e));
                let events = events.into_inner();
                assert!(matches!(events.first(), Some(ChatEvent::ToolStarted {
                    call_id, kind: crate::model::ToolKind::Subagent, ..
                }) if call_id == "call"));
                if update == "tool_call_update" {
                    assert!(matches!(events.last(), Some(ChatEvent::ToolCompleted { status: ToolStatus::Done, .. })));
                }
            }
        }
    }

    #[test]
    fn copilot_uses_stdio_and_never_injects_approval_flags() {
        for bypass in [false, true] {
            assert_eq!(acp_args_for(AgentKind::Copilot, "/repo", bypass, &[]), ["--acp", "--stdio"]);
        }
        assert!(bypass_mode_id(AgentKind::Copilot).is_none());
    }

    #[test]
    fn extract_acp_diff_trims_unchanged_prefix_and_suffix() {
        let update = json!({
            "content": [{
                "type": "diff",
                "oldText": "line 1\nline 2\nold line 3\nline 4\nline 5",
                "newText": "line 1\nline 2\nnew line 3\nline 4\nline 5"
            }]
        });
        let diff = extract_acp_diff(&update).expect("diff");
        assert_eq!(diff, "-old line 3\n+new line 3\n");
    }

    #[test]
    fn recognizes_opencode_ternarycode_browser_mcp_permission() {
        let tc = json!({
            "title": "ternarycode_browser_navigate",
            "rawInput": { "url": "http://127.0.0.1:8080" }
        });
        assert!(is_ternarycode_browser_mcp_permission(
            "ternarycode_browser_navigate",
            Some(&tc),
            tc.get("rawInput").unwrap(),
        ));
    }

    #[test]
    fn handshake_error_clears_session_req_and_drains_queued_prompt() {
        let mut init_state = AcpInitState::Ready;
        let mut session_req_id = Some(7);
        let mut queued = Some(("hello".to_string(), Vec::new()));
        let mut events = Vec::new();

        let handled = handle_acp_handshake_error(
            Some(7),
            1,
            &mut init_state,
            &mut session_req_id,
            &mut queued,
            "Authentication required",
            &mut |ev| events.push(ev),
        );

        assert!(handled);
        assert_eq!(init_state, AcpInitState::Ready);
        assert_eq!(session_req_id, None);
        assert!(queued.is_none());
        assert!(matches!(
            events.as_slice(),
            [
                ChatEvent::TurnCompleted { error: Some(e1), usage: None },
                ChatEvent::Error(e2),
            ] if e1 == "Authentication required" && e2 == "Authentication required"
        ));

        let mut init_pending = AcpInitState::Pending;
        let mut no_session = None;
        let mut no_prompt = None;
        events.clear();
        assert!(handle_acp_handshake_error(
            Some(1),
            1,
            &mut init_pending,
            &mut no_session,
            &mut no_prompt,
            "init failed",
            &mut |ev| events.push(ev),
        ));
        assert_eq!(init_pending, AcpInitState::Failed);
        assert!(matches!(events.as_slice(), [ChatEvent::Error(e)] if e == "init failed"));
    }
}
