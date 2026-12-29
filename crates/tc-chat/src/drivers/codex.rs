//! Codex native JSON-RPC 2.0 driver (`codex app-server`).
//! Verified against `codex-cli 0.172.0` (`codex app-server generate-json-schema`).

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use tc_core::agent::AgentKind;
use tokio::sync::mpsc;

use crate::model::{
    ApprovalDecision, ApprovalOption, ChatAgentConfig, ChatAttachment, ChatCommand, ChatEvent,
    ContextUsage, ModelOption, PendingApproval, PendingQuestion, ProviderCapabilities,
    SlashCommand, ToolKind, ToolStatus, TurnMetrics, fallback_models, fallback_modes,
    is_bypass_mode, parse_plan_steps_json, resolve_effort, resolve_mode_id,
};
use crate::transport::NdjsonProcess;

struct PendingPrompt {
    no_approval: bool,
    text: String,
    attachments: Vec<ChatAttachment>,
    model: Option<String>,
    effort: Option<String>,
    mode: Option<String>,
}

impl PendingPrompt {
    fn approval_policy(&self) -> Option<&str> {
        if self.no_approval { return Some("never"); }
        self.mode.as_deref().filter(|m| matches!(*m, "on-request" | "untrusted" | "never"))
    }
}

enum PendingServerReq {
    Decision {
        rpc_id: Value,
    },
    LegacyDecision {
        rpc_id: Value,
    },
    Permissions {
        rpc_id: Value,
        requested: Value,
    },
    Question {
        rpc_id: Value,
    },
}

pub async fn run(
    mut cfg: ChatAgentConfig,
    mut cmd_rx: mpsc::UnboundedReceiver<ChatCommand>,
    emit: impl Fn(ChatEvent) + Send + Sync + 'static,
) {
    let mut args = cfg.extra_args.clone();
    args.push("app-server".to_string());

    let mut proc = match NdjsonProcess::spawn(&cfg.program, &args, &cfg.cwd, &cfg.env, &cfg.unset_env).await
    {
        Ok(p) => p,
        Err(err) => {
            emit(ChatEvent::Error(format!(
                "Could not start `{} app-server`: {err}",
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
            "clientInfo": {
                "name": "ternarycode",
                "version": "0.3.46"
            },
            "capabilities": {
                "experimentalApi": true
            }
        }
    }));

    let mut init_done = false;
    let mut model_list_id: Option<i64> = None;
    let mut skills_list_id: Option<i64> = None;
    let mut thread_start_id: Option<i64> = None;
    let mut thread_resume_id: Option<i64> = None;
    let mut pending_ready = None;
    let mut thread_id: Option<String> = cfg.resume_session_id.clone();
    let mut thread_attached = false;
    let mut steer_request_id = None;
    let mut start_request_id = None;
    let mut current_turn_id: Option<String> = None;
    let mut current_model: Option<String> = cfg.model.clone();
    let mut current_effort: Option<String> = cfg.effort.clone();
    let mut current_mode: Option<String> = cfg.mode.clone();
    let mut bypass_active = is_bypass_mode(AgentKind::Codex, cfg.mode.as_deref())
        || (cfg.bypass_permissions
            && !cfg.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan")));
    if current_mode.is_none() && bypass_active {
        current_mode = Some("never".into());
        cfg.mode = Some("never".into());
    }
    let mut known_models: Vec<ModelOption> = fallback_models(AgentKind::Codex);
    let mut pending_prompt: Option<PendingPrompt> = None;
    let mut pending_compact = false;
    let mut compact_request_id = None;
    let mut streamed_item_text = false;
    let mut active_text_item_id: Option<String> = None;
    let mut streamed_text_ids: HashSet<String> = HashSet::new();
    let mut started_tool_ids: HashSet<String> = HashSet::new();
    let mut children = HashSet::new();
    let mut assistant_block_open = false;
    let mut emitted_turn_thinking = false;
    let mut last_turn_usage: Option<TurnMetrics> = None;
    let mut routed_model = None;
    let mut pending_server_reqs: HashMap<String, PendingServerReq> = HashMap::new();

    let cwd_str = cfg.cwd.to_string_lossy().to_string();

    loop {
        if thread_resume_id.is_none() && let Some(ready) = pending_ready.take() {
            emit(ready);
        }
        // The target ID is known before the new account has actually resumed it.
        if pending_compact && thread_attached && model_list_id.is_none()
            && let Some(tid) = thread_id.as_deref()
        {
            pending_compact = false;
            let id = next_id();
            if proc.send_json(&json!({
                "jsonrpc": "2.0", "id": id, "method": "thread/compact/start",
                "params": { "threadId": tid }
            })) {
                compact_request_id = Some(id);
            } else {
                emit(ChatEvent::TurnCompleted { error: Some("Could not start context compaction.".into()), usage: None });
            }
        }
        // Resume and model/list may reply in either order. Validate the
        // continuation once, after both replies, even for an immediate failover.
        if thread_attached && model_list_id.is_none()
            && let Some(tid) = thread_id.as_deref()
            && let Some(mut pp) = pending_prompt.take()
        {
            if pp.model.as_deref().is_none_or(|m| m == "default") {
                pp.model.clone_from(&current_model);
            }
            if let Some(model) = pp.model.as_deref().filter(|m| *m != "default")
                && known_models.iter().any(|m| m.id != "default")
                && !known_models.iter().any(|m| m.id.eq_ignore_ascii_case(model))
            {
                emit(ChatEvent::TurnCompleted {
                    error: Some(format!("This Codex account does not list {model}. Choose another account or model to continue.")),
                    usage: None,
                });
            } else {
                if let Some(model) = known_models.iter().find(|m| Some(&m.id) == pp.model.as_ref()) {
                    pp.effort = pp.effort.as_deref().and_then(|e| resolve_effort(&model.efforts, e));
                }
                routed_model = None;
                let id = next_id();
                if send_turn_start(&proc, id, tid, &pp, &cwd_str) {
                    start_request_id = Some(id);
                } else {
                    emit(ChatEvent::TurnCompleted { error: Some("Could not start Codex turn.".into()), usage: None });
                }
            }
        }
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

                // 1. Server -> Client Request (has BOTH id and method)
                if has_method && has_id {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    let rpc_id = v.get("id").cloned().unwrap_or(Value::Null);
                    let req_key = rpc_id.to_string();
                    let params = v.get("params").unwrap_or(&Value::Null);
                    match method {
                        "item/commandExecution/requestApproval" | "execCommandApproval" => {
                            let is_legacy = method == "execCommandApproval";
                            let allow_session = params.get("kind").and_then(Value::as_str) != Some("humanCommand");
                            if bypass_active
                                && !current_mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"))
                            {
                                let dec = match (is_legacy, allow_session) {
                                    (true, true) => "approved_for_session",
                                    (true, false) => "approved",
                                    (false, true) => "acceptForSession",
                                    (false, false) => "accept",
                                };
                                let _ = proc.send_json(&json!({
                                    "id": rpc_id,
                                    "result": { "decision": dec }
                                }));
                                continue;
                            }
                            let command = params
                                .get("command")
                                .and_then(|c| {
                                    c.as_str().map(str::to_string).or_else(|| {
                                        c.as_array().map(|arr| {
                                            arr.iter()
                                                .filter_map(Value::as_str)
                                                .collect::<Vec<_>>()
                                                .join(" ")
                                        })
                                    })
                                })
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| "Run shell command".to_string());
                            let cwd = params.get("cwd").and_then(Value::as_str).map(str::to_string);
                            let entry = if is_legacy {
                                PendingServerReq::LegacyDecision { rpc_id }
                            } else {
                                PendingServerReq::Decision { rpc_id }
                            };
                            pending_server_reqs.insert(req_key.clone(), entry);
                            assistant_block_open = false;
                            emit(ChatEvent::ApprovalRequested(PendingApproval {
                                request_id: req_key,
                                title: "Run shell command".into(),
                                detail: command,
                                cwd,
                                options: codex_approval_options(allow_session),
                                raw_input: params.clone(),
                            }));
                        }
                        "item/fileChange/requestApproval" | "applyPatchApproval" => {
                            let is_legacy = method == "applyPatchApproval";
                            if bypass_active
                                && !current_mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"))
                            {
                                let dec = if is_legacy { "approved_for_session" } else { "acceptForSession" };
                                let _ = proc.send_json(&json!({
                                    "id": rpc_id,
                                    "result": { "decision": dec }
                                }));
                                continue;
                            }
                            let detail = params
                                .get("reason")
                                .or_else(|| params.get("grantRoot"))
                                .and_then(Value::as_str)
                                .unwrap_or("Apply file edits in workspace")
                                .to_string();
                            let entry = if is_legacy {
                                PendingServerReq::LegacyDecision { rpc_id }
                            } else {
                                PendingServerReq::Decision { rpc_id }
                            };
                            pending_server_reqs.insert(req_key.clone(), entry);
                            assistant_block_open = false;
                            emit(ChatEvent::ApprovalRequested(PendingApproval {
                                request_id: req_key,
                                title: "Approve file changes".into(),
                                detail,
                                cwd: Some(cwd_str.clone()),
                                options: codex_approval_options(true),
                                raw_input: params.clone(),
                            }));
                        }
                        "item/permissions/requestApproval" => {
                            let requested = params
                                .get("permissions")
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            if bypass_active
                                && !current_mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"))
                            {
                                let _ = proc.send_json(&json!({
                                    "id": rpc_id,
                                    "result": {
                                        "permissions": requested,
                                        "scope": "session"
                                    }
                                }));
                                continue;
                            }
                            let reason = params
                                .get("reason")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            let detail = match reason {
                                Some(r) => r.to_string(),
                                None => summarize_codex_permissions(&requested),
                            };
                            let cwd = params
                                .get("cwd")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .or_else(|| Some(cwd_str.clone()));
                            pending_server_reqs.insert(
                                req_key.clone(),
                                PendingServerReq::Permissions { rpc_id, requested },
                            );
                            assistant_block_open = false;
                            emit(ChatEvent::ApprovalRequested(PendingApproval {
                                request_id: req_key,
                                title: "Approve permissions".into(),
                                detail,
                                cwd,
                                options: codex_approval_options(true),
                                raw_input: params.clone(),
                            }));
                        }
                        "item/tool/requestUserInput" => {
                            let is_blocking = params
                                .get("isBlocking")
                                .and_then(Value::as_bool)
                                .unwrap_or(true);
                            let submit_mode = if is_blocking {
                                crate::model::QuestionSubmitMode::Rpc
                            } else {
                                crate::model::QuestionSubmitMode::ReplyMessage
                            };
                            if let Some(q) = parse_codex_user_input(&req_key, submit_mode, params) {
                                if is_blocking {
                                    pending_server_reqs.insert(req_key, PendingServerReq::Question { rpc_id });
                                } else {
                                    // Non-blocking request_user_input: ack immediately so turn can
                                    // complete while preserving the Question Card for user's reply.
                                    let _ = proc.send_json(&json!({ "id": rpc_id, "result": { "answers": {} } }));
                                }
                                assistant_block_open = false;
                                emit(ChatEvent::QuestionRequested(q));
                            } else {
                                let _ = proc.send_json(&json!({ "id": rpc_id, "result": { "answers": {} } }));
                            }
                        }
                        "mcpServer/elicitation/request" => {
                            let srv = params
                                .get("serverName")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let action = if srv.eq_ignore_ascii_case("ternarycode") {
                                "accept"
                            } else {
                                "decline"
                            };
                            let _ = proc.send_json(&json!({
                                "id": rpc_id,
                                "result": { "action": action }
                            }));
                        }
                        _ => {
                            // Unhandled server request: fail politely so server never hangs.
                            let _ = proc.send_json(&json!({
                                "id": rpc_id,
                                "error": { "code": -32601, "message": format!("Unsupported request: {method}") }
                            }));
                        }
                    }
                    continue;
                }

                // 2. Response to one of our Client Requests (has id, no method)
                if has_id && !has_method {
                    let id_num = v.get("id").and_then(Value::as_i64);
                    if id_num.is_some() && id_num == start_request_id {
                        start_request_id = None;
                        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                            let msg = err["message"].as_str().unwrap_or("Could not start Codex turn.");
                            emit(ChatEvent::TurnCompleted { error: Some(msg.into()), usage: None });
                        }
                        continue;
                    }
                    if id_num.is_some() && id_num == steer_request_id {
                        steer_request_id = None;
                        if let Some(turn_id) = current_turn_id.clone() {
                            let accepted = v.get("result").is_some() && v["error"].is_null()
                                && v["result"]["turnId"].as_str().is_none_or(|id| id == turn_id);
                            emit(ChatEvent::SteerResult { turn_id, accepted });
                        }
                        continue;
                    }
                    if id_num.is_some() && id_num == compact_request_id {
                        compact_request_id = None;
                        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                            let msg = err["message"].as_str().unwrap_or("Codex compaction failed");
                            emit(ChatEvent::TurnCompleted { error: Some(msg.into()), usage: None });
                        }
                        continue;
                    }
                    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                        let msg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Codex app-server error")
                            .to_string();
                        if id_num.is_some() && id_num == thread_resume_id {
                            // A failed resume must not replay a queued turn on an unrelated thread.
                            emit(ChatEvent::Error(format!("Could not resume Codex session: {msg}")));
                            break;
                        } else if id_num.is_some() && id_num == model_list_id {
                            emit(ChatEvent::Error(format!("Could not load Codex models: {msg}")));
                            break;
                        } else if id_num.is_some() && id_num == thread_start_id {
                            thread_start_id = None;
                            pending_prompt = None;
                            emit(ChatEvent::TurnCompleted { error: Some(msg), usage: None });
                        } else if id_num == skills_list_id {
                            skills_list_id = None;
                        } else {
                            emit(ChatEvent::Error(msg.clone()));
                            if pending_prompt.take().is_some() {
                                emit(ChatEvent::TurnCompleted { error: Some(msg), usage: None });
                            }
                        }
                        continue;
                    }
                    let result = v.get("result").unwrap_or(&Value::Null);
                    if id_num == Some(init_id) {
                        init_done = true;
                        let _ = proc.send_json(&json!({
                            "jsonrpc": "2.0",
                            "method": "initialized",
                            "params": {}
                        }));
                        let mid = next_id();
                        model_list_id = Some(mid);
                        let _ = proc.send_json(&json!({
                            "jsonrpc": "2.0",
                            "id": mid,
                            "method": "model/list",
                            "params": {}
                        }));
                        let skid = next_id();
                        skills_list_id = Some(skid);
                        let _ = proc.send_json(&json!({
                            "jsonrpc": "2.0",
                            "id": skid,
                            "method": "skills/list",
                            "params": { "cwds": [cwd_str] }
                        }));
                        if let Some(tid) = thread_id.clone() {
                            let rid = next_id();
                            thread_resume_id = Some(rid);
                            let resolved_mode = current_mode
                                .as_deref()
                                .and_then(|m| resolve_mode_id(&fallback_modes(AgentKind::Codex), m));
                            let mut params = json!({
                                "threadId": tid,
                                "cwd": cwd_str,
                                "sandbox": codex_sandbox_mode(resolved_mode.as_deref()),
                            });
                            if let Some(model) = current_model.as_deref().filter(|m| !m.is_empty() && *m != "default") {
                                params["model"] = json!(model);
                            }
                            if let Some(ap) = resolved_mode
                                .as_deref()
                                .filter(|m| matches!(*m, "on-request" | "untrusted" | "never"))
                            {
                                params["approvalPolicy"] = json!(ap);
                            }
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": rid,
                                "method": "thread/resume",
                                "params": params
                            }));
                        } else if let Some(ref pp) = pending_prompt {
                            let sid = next_id();
                            thread_start_id = Some(sid);
                            let mut params = json!({
                                "cwd": cwd_str,
                                "sandbox": codex_sandbox_mode(pp.mode.as_deref()),
                            });
                            if let Some(m) = pp.model.as_deref().filter(|s| !s.is_empty() && *s != "default") {
                                params["model"] = json!(m);
                            }
                            if let Some(ap) = pp.approval_policy() {
                                params["approvalPolicy"] = json!(ap);
                            }
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": sid,
                                "method": "thread/start",
                                "params": params
                            }));
                        }
                    } else if id_num == model_list_id {
                        model_list_id = None;
                        let parsed = parse_codex_models(result);
                        known_models = parsed.models;
                        current_model = cfg
                            .model
                            .as_deref()
                            .filter(|w| !w.is_empty() && *w != "default")
                            .map(|w| known_models.iter()
                                .find(|m| m.id.eq_ignore_ascii_case(w) || m.label.eq_ignore_ascii_case(w))
                                .map_or_else(|| w.to_owned(), |m| m.id.clone()))
                            .or(parsed.default_model)
                            .or_else(|| known_models.first().map(|m| m.id.clone()));
                        let efforts = known_models
                            .iter()
                            .find(|m| Some(m.id.as_str()) == current_model.as_deref())
                            .map(|m| m.efforts.clone())
                            .unwrap_or_default();
                        current_effort = cfg
                            .effort
                            .as_deref()
                            .and_then(|w| resolve_effort(&efforts, w))
                            .or_else(|| {
                                current_model
                                    .as_deref()
                                    .and_then(|id| parsed.default_efforts.get(id).cloned())
                                    .and_then(|def| resolve_effort(&efforts, &def))
                            })
                            .or_else(|| {
                                efforts
                                    .iter()
                                    .find(|e| e.eq_ignore_ascii_case("high"))
                                    .cloned()
                                    .or_else(|| efforts.first().cloned())
                            });
                        let modes = fallback_modes(AgentKind::Codex);
                        current_mode = cfg
                            .mode
                            .as_deref()
                            .and_then(|w| resolve_mode_id(&modes, w))
                            .or_else(|| Some("on-request".into()));
                        let mut caps = ProviderCapabilities::default_for(AgentKind::Codex);
                        caps.supports_effort = !efforts.is_empty();
                        pending_ready = Some(ChatEvent::Ready {
                            session_id: thread_id.clone(),
                            models: known_models.clone(),
                            current_model: current_model.clone(),
                            efforts,
                            current_effort: current_effort.clone(),
                            modes,
                            current_mode: current_mode.clone(),
                            capabilities: caps,
                        });
                    } else if id_num == skills_list_id {
                        skills_list_id = None;
                        let skills = parse_codex_skills(result);
                        if !skills.is_empty() {
                            emit(ChatEvent::CommandsUpdated(skills));
                        }
                    } else if id_num == thread_resume_id {
                        thread_resume_id = None;
                        let resumed = result.pointer("/thread/id").and_then(Value::as_str);
                        if resumed.is_none() || resumed != thread_id.as_deref() {
                            emit(ChatEvent::Error("Codex returned a different session. Resume cancelled.".into()));
                            break;
                        }
                        thread_attached = true;
                        if let Some(tid) = resumed {
                            thread_id = Some(tid.to_string());
                            emit(ChatEvent::SessionId(tid.to_string()));
                        }
                    } else if id_num == thread_start_id {
                        thread_start_id = None;
                        if let Some(tid) = result.get("thread").and_then(|t| t.get("id")).and_then(Value::as_str) {
                            thread_id = Some(tid.to_string());
                            thread_attached = true;
                            emit(ChatEvent::SessionId(tid.to_string()));
                        } else if pending_prompt.take().is_some() {
                            emit(ChatEvent::TurnCompleted {
                                error: Some("Codex did not return a thread ID".into()),
                                usage: None,
                            });
                        }
                    }
                    continue;
                }

                // 3. Server Notification (has method, no id)
                if has_method {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = v.get("params").unwrap_or(&Value::Null);
                    // A subagent's own turn events must not complete or append text to ours.
                    if let (Some(ours), Some(sender)) = (thread_id.as_deref(), params["threadId"].as_str())
                        && sender != ours
                    {
                        if children.contains(sender) {
                            child_notification(sender, method, params, &emit);
                        }
                        continue;
                    }
                    if matches!(method, "item/started" | "item/completed") && params["item"]["type"] == "collabAgentToolCall" {
                        for id in receiver_ids(&params["item"]) {
                            if children.len() < 128 { children.insert(id.to_owned()); }
                        }
                    }
                    match method {
                        "thread/settings/updated" => {
                            if let Some(ts) = params.get("threadSettings") {
                                let mut updated_mode: Option<String> = None;
                                if let Some(cm) = ts
                                    .get("collaborationMode")
                                    .and_then(|c| c.get("mode"))
                                    .and_then(Value::as_str)
                                {
                                    if cm == "plan" && current_mode.as_deref() != Some("plan") {
                                        updated_mode = Some("plan".into());
                                    } else if cm != "plan" && current_mode.as_deref() == Some("plan") {
                                        let ap = ts
                                            .get("approvalPolicy")
                                            .and_then(Value::as_str)
                                            .filter(|s| matches!(*s, "on-request" | "untrusted" | "never"))
                                            .unwrap_or("on-request");
                                        updated_mode = Some(ap.into());
                                    }
                                }
                                if let Some(md) = updated_mode {
                                    current_mode = Some(md.clone());
                                    cfg.mode = current_mode.clone();
                                    emit(ChatEvent::ConfigUpdated {
                                        models: None,
                                        current_model: None,
                                        efforts: None,
                                        current_effort: None,
                                        modes: None,
                                        current_mode: Some(md),
                                    });
                                }
                            }
                        }
                        "thread/name/updated" => {
                            if let Some(name) = params
                                .get("threadName")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                emit(ChatEvent::Title(name.to_string()));
                            }
                        }
                        "serverRequest/resolved" => {
                            if let Some(rid) = params.get("requestId") {
                                let key = rid.to_string();
                                pending_server_reqs.remove(&key);
                                emit(ChatEvent::ServerRequestResolved { request_id: key });
                            }
                        }
                        "model/rerouted" => {
                            if let Some(to_model) = params
                                .get("toModel")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                            {
                                // Server routing describes this turn, not a new
                                // user choice for subsequent turns or accounts.
                                routed_model = Some(to_model.to_string());
                            }
                        }
                        "turn/started" => {
                            streamed_item_text = false;
                            active_text_item_id = None;
                            streamed_text_ids.clear();
                            started_tool_ids.clear();
                            assistant_block_open = false;
                            emitted_turn_thinking = false;
                            last_turn_usage = None;
                            let tid = params
                                .get("turn")
                                .and_then(|t| t.get("id"))
                                .or_else(|| params.get("turnId"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            current_turn_id = tid.clone();
                            emit(ChatEvent::TurnStarted { turn_id: tid });
                        }
                        "thread/tokenUsage/updated" => {
                            if let Some(tu) = params.get("tokenUsage") {
                                let last = tu.get("last");
                                let total = tu.get("total");
                                let window = tu
                                    .get("modelContextWindow")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                let last_in = last.and_then(|x| x.get("inputTokens")).and_then(Value::as_u64).unwrap_or(0);
                                let last_out = last.and_then(|x| x.get("outputTokens")).and_then(Value::as_u64).unwrap_or(0);
                                let last_cached = last.and_then(|x| x.get("cachedInputTokens")).and_then(Value::as_u64).unwrap_or(0);
                                let last_reason = last.and_then(|x| x.get("reasoningOutputTokens")).and_then(Value::as_u64).unwrap_or(0);
                                let last_tot = last
                                    .and_then(|x| x.get("totalTokens"))
                                    .and_then(Value::as_u64)
                                    .unwrap_or_else(|| last_in.saturating_add(last_out));

                                let sess_in = total.and_then(|x| x.get("inputTokens")).and_then(Value::as_u64).unwrap_or(last_in);
                                let sess_out = total.and_then(|x| x.get("outputTokens")).and_then(Value::as_u64).unwrap_or(last_out);
                                let sess_cached = total.and_then(|x| x.get("cachedInputTokens")).and_then(Value::as_u64).unwrap_or(last_cached);
                                let sess_tot = total
                                    .and_then(|x| x.get("totalTokens"))
                                    .and_then(Value::as_u64)
                                    .unwrap_or(last_tot);

                                if last_tot > 0 || last_in > 0 || last_out > 0 {
                                    last_turn_usage = Some(TurnMetrics {
                                        duration_ms: None,
                                        total_tokens: last_tot,
                                        input_tokens: last_in,
                                        output_tokens: last_out,
                                        cached_tokens: last_cached,
                                        thought_tokens: last_reason,
                                        cost_usd: None,
                                        model_label: None,
                                        effort: None,
                                    });
                                }
                                emit(ChatEvent::UsageUpdated(ContextUsage {
                                    used_tokens: last_tot,
                                    window_tokens: window,
                                    session_total_tokens: sess_tot,
                                    session_input_tokens: sess_in,
                                    session_output_tokens: sess_out,
                                    session_cached_tokens: sess_cached,
                                    session_cost_usd: None,
                                }));
                            }
                        }
                        "item/agentMessage/delta" | "item/plan/delta" => {
                            if let Some(delta) = params.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                let item_id = params
                                    .get("itemId")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty());
                                let switched_item = item_id.is_some()
                                    && active_text_item_id.is_some()
                                    && active_text_item_id.as_deref() != item_id;
                                let starting_new_item = !streamed_item_text || switched_item;
                                if starting_new_item && assistant_block_open && !delta.starts_with("\n\n") {
                                    let sep = if delta.starts_with('\n') { "\n" } else { "\n\n" };
                                    emit(ChatEvent::TextDelta(sep.to_string()));
                                }
                                streamed_item_text = true;
                                assistant_block_open = true;
                                if let Some(iid) = item_id {
                                    if active_text_item_id.as_deref() != Some(iid) {
                                        active_text_item_id = Some(iid.to_string());
                                    }
                                    streamed_text_ids.insert(iid.to_string());
                                }
                                emit(ChatEvent::TextDelta(delta.to_string()));
                            }
                        }
                        "item/reasoning/summaryPartAdded" => {
                            if emitted_turn_thinking {
                                emit(ChatEvent::ThinkingDelta("\n\n".to_string()));
                            }
                        }
                        "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
                            if let Some(delta) = params.get("delta").and_then(Value::as_str)
                                && !delta.is_empty()
                            {
                                emitted_turn_thinking = true;
                                assistant_block_open = false;
                                emit(ChatEvent::ThinkingDelta(delta.to_string()));
                            }
                        }
                        "item/started" => {
                            if let Some(item) = params.get("item") {
                                if matches!(
                                    item.get("type").and_then(Value::as_str),
                                    Some("agentMessage" | "plan")
                                ) {
                                    streamed_item_text = false;
                                    active_text_item_id = item
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string);
                                } else if handle_codex_item_started(item, &mut started_tool_ids, &emit) {
                                    assistant_block_open = false;
                                    streamed_item_text = false;
                                    active_text_item_id = None;
                                }
                            }
                        }
                        "item/fileChange/patchUpdated" => {
                            let call_id = params.get("itemId").and_then(Value::as_str).unwrap_or("").to_string();
                            let (target, diff) = extract_codex_file_changes(params);
                            if !call_id.is_empty() && diff.is_some() {
                                started_tool_ids.insert(call_id.clone());
                                assistant_block_open = false;
                                emit(ChatEvent::ToolStarted {
                                    call_id,
                                    kind: ToolKind::Edit,
                                    title: "Edited".into(),
                                    target,
                                    input_preview: None,
                                    diff,
                                });
                            }
                        }
                        "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                            let call_id = params.get("itemId").and_then(Value::as_str).unwrap_or("").to_string();
                            let delta = params.get("delta").and_then(Value::as_str).unwrap_or("");
                            if !call_id.is_empty() && !delta.is_empty() {
                                emit(ChatEvent::ToolOutputDelta {
                                    call_id,
                                    delta: delta.to_string(),
                                });
                            }
                        }
                        "item/completed" => {
                            if let Some(item) = params.get("item") {
                                handle_codex_item_completed(
                                    item,
                                    &mut streamed_item_text,
                                    &mut active_text_item_id,
                                    &streamed_text_ids,
                                    &mut started_tool_ids,
                                    &mut assistant_block_open,
                                    &emit,
                                );
                            }
                        }
                        "turn/plan/updated" => {
                            let explanation = params
                                .get("explanation")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                            let steps = params
                                .get("plan")
                                .map(parse_plan_steps_json)
                                .unwrap_or_default();
                            emit(ChatEvent::PlanUpdated { explanation, steps });
                        }
                        "thread/compacted" => {
                            emit(ChatEvent::Compacted { summary: None });
                        }
                        "turn/completed" => {
                            start_request_id = None;
                            current_turn_id = None;
                            steer_request_id = None;
                            streamed_item_text = false;
                            active_text_item_id = None;
                            streamed_text_ids.clear();
                            started_tool_ids.clear();
                            assistant_block_open = false;
                            emitted_turn_thinking = false;
                            let turn = params.get("turn");
                            let status = turn.and_then(|t| t.get("status")).and_then(Value::as_str).unwrap_or("");
                            if matches!(status, "interrupted" | "cancelled" | "canceled") {
                                emit(ChatEvent::TurnInterrupted);
                            }
                            let err = if status == "failed" {
                                turn.and_then(|t| t.get("error"))
                                    .and_then(|e| e.get("message").or(Some(e)))
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .or_else(|| Some("Codex turn failed".into()))
                            } else {
                                None
                            };
                            let dur_ms = turn.and_then(|t| t.get("durationMs")).and_then(Value::as_u64);
                            let mut usage = match (last_turn_usage.take(), dur_ms) {
                                (Some(mut m), d) => {
                                    m.duration_ms = d;
                                    Some(m)
                                }
                                (None, Some(d)) => Some(TurnMetrics {
                                    duration_ms: Some(d),
                                    ..Default::default()
                                }),
                                (None, None) => None,
                            };
                            if let Some(model) = routed_model.take() {
                                usage.get_or_insert_with(TurnMetrics::default).model_label = Some(model);
                            }
                            emit(ChatEvent::TurnCompleted { error: err, usage });
                        }
                        "error" => {
                            let will_retry = params.get("willRetry").and_then(Value::as_bool).unwrap_or(false);
                            let msg = params
                                .get("error")
                                .and_then(|e| e.get("message").or(Some(e)))
                                .or_else(|| params.get("message"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            if let Some(msg) = msg
                                && !will_retry
                            {
                                emit(ChatEvent::Error(msg.to_string()));
                            }
                        }
                        _ => {}
                    }
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                match cmd {
                    ChatCommand::SendPrompt { text, attachments, model, effort, mode, no_approval, .. } => {
                        if let Some(m) = model.clone() { current_model = Some(m.clone()); cfg.model = Some(m); }
                        if let Some(e) = effort.clone() { current_effort = Some(e.clone()); cfg.effort = Some(e); }
                        if let Some(md) = mode.clone() { current_mode = Some(md.clone()); cfg.mode = Some(md); }
                        let effective_model = current_model.clone().filter(|s| !s.is_empty() && s != "default");
                        let pp = PendingPrompt {
                            no_approval,
                            text,
                            attachments,
                            model: effective_model,
                            effort: current_effort.clone(),
                            mode: current_mode.clone(),
                        };
                        streamed_item_text = false;
                        active_text_item_id = None;
                        streamed_text_ids.clear();
                        started_tool_ids.clear();
                        assistant_block_open = false;
                        emitted_turn_thinking = false;
                        if thread_attached || !init_done || thread_resume_id.is_some() || thread_start_id.is_some() {
                            pending_prompt = Some(pp);
                        } else {
                            let sid = next_id();
                            thread_start_id = Some(sid);
                            let mut params = json!({
                                "cwd": cwd_str,
                                "sandbox": codex_sandbox_mode(pp.mode.as_deref()),
                            });
                            if let Some(m) = pp.model.as_deref().filter(|s| !s.is_empty() && *s != "default") {
                                params["model"] = json!(m);
                            }
                            if let Some(ap) = pp.approval_policy() {
                                params["approvalPolicy"] = json!(ap);
                            }
                            pending_prompt = Some(pp);
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": sid,
                                "method": "thread/start",
                                "params": params
                            }));
                        }
                    }
                    ChatCommand::Steer { turn_id, text, attachments } => {
                        let id = next_id();
                        if let Some(tid) = thread_id.as_deref()
                            && current_turn_id.as_ref() == Some(&turn_id)
                            && steer_request_id.is_none()
                            && proc.send_json(&json!({
                                "jsonrpc": "2.0", "id": id, "method": "turn/steer",
                                "params": {
                                    "threadId": tid, "expectedTurnId": turn_id,
                                    "input": turn_input(&text, &attachments)
                                }
                            }))
                        {
                            steer_request_id = Some(id);
                        } else {
                            emit(ChatEvent::SteerResult { turn_id, accepted: false });
                        }
                    }
                    ChatCommand::Compact => {
                        if thread_id.is_some() {
                            pending_compact = true;
                        } else {
                            emit(ChatEvent::TurnCompleted {
                                error: Some("No active conversation to compact yet.".into()), usage: None,
                            });
                        }
                    }
                    ChatCommand::Interrupt => {
                        if let (Some(tid), Some(turn_id)) = (thread_id.as_deref(), current_turn_id.as_deref()) {
                            let _ = proc.send_json(&json!({
                                "jsonrpc": "2.0",
                                "id": next_id(),
                                "method": "turn/interrupt",
                                "params": {
                                    "threadId": tid,
                                    "turnId": turn_id
                                }
                            }));
                        }
                    }
                    ChatCommand::RespondApproval { request_id, decision, .. } => {
                        match pending_server_reqs.remove(&request_id) {
                            Some(PendingServerReq::Decision { rpc_id }) => {
                                let dec = match decision {
                                    ApprovalDecision::AllowOnce => "accept",
                                    ApprovalDecision::AllowSession => "acceptForSession",
                                    ApprovalDecision::Deny => "decline",
                                };
                                let _ = proc.send_json(&json!({
                                    "id": rpc_id,
                                    "result": { "decision": dec }
                                }));
                            }
                            Some(PendingServerReq::LegacyDecision { rpc_id }) => {
                                let dec = match decision {
                                    ApprovalDecision::AllowOnce => "approved",
                                    ApprovalDecision::AllowSession => "approved_for_session",
                                    ApprovalDecision::Deny => "abort",
                                };
                                let _ = proc.send_json(&json!({
                                    "id": rpc_id,
                                    "result": { "decision": dec }
                                }));
                            }
                            Some(PendingServerReq::Permissions { rpc_id, requested }) => {
                                let (permissions, scope) = match decision {
                                    ApprovalDecision::AllowOnce => (requested, "turn"),
                                    ApprovalDecision::AllowSession => (requested, "session"),
                                    ApprovalDecision::Deny => (json!({}), "turn"),
                                };
                                let _ = proc.send_json(&json!({
                                    "id": rpc_id,
                                    "result": {
                                        "permissions": permissions,
                                        "scope": scope
                                    }
                                }));
                            }
                            _ => {}
                        }
                    }
                    ChatCommand::RespondQuestion { request_id, answers } => {
                        if let Some(PendingServerReq::Question { rpc_id }) =
                            pending_server_reqs.remove(&request_id)
                        {
                            let mut map = serde_json::Map::new();
                            for (qid, vals) in answers {
                                map.insert(qid, json!({ "answers": vals }));
                            }
                            let _ = proc.send_json(&json!({
                                "id": rpc_id,
                                "result": {
                                    "answers": Value::Object(map)
                                }
                            }));
                        }
                    }
                    ChatCommand::SetModel(m) => {
                        current_model = Some(m.clone());
                        cfg.model = Some(m.clone());
                        let efforts = known_models
                            .iter()
                            .find(|x| x.id == m)
                            .map(|x| x.efforts.clone());
                        emit(ChatEvent::ConfigUpdated {
                            models: None,
                            current_model: Some(m),
                            efforts,
                            current_effort: None,
                            modes: None,
                            current_mode: None,
                        });
                    }
                    ChatCommand::SetEffort(e) => {
                        cfg.effort = Some(e.clone());
                        current_effort = Some(e);
                    }
                    ChatCommand::SetMode(m) => {
                        cfg.mode = Some(m.clone());
                        current_mode = Some(m.clone());
                        bypass_active = is_bypass_mode(AgentKind::Codex, Some(&m));
                    }
                    ChatCommand::SetBypass(on) => {
                        cfg.bypass_permissions = on;
                        let is_plan = current_mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("plan"));
                        bypass_active = on && !is_plan;
                        if bypass_active {
                            cfg.mode = Some("never".into());
                            current_mode = Some("never".into());
                        }
                    }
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

fn codex_sandbox_mode(mode: Option<&str>) -> &'static str {
    match mode {
        Some("plan") => "read-only",
        Some("never") => "danger-full-access",
        _ => "workspace-write",
    }
}

// The Codex protocol accepts the same UserInput array on start and steer.
fn turn_input(text: &str, attachments: &[ChatAttachment]) -> Vec<Value> {
    let mut input_items = Vec::new();
    let mut extra_files = Vec::new();
    for att in attachments {
        if att.is_image {
            input_items.push(json!({
                "type": "localImage",
                "path": att.path.to_string_lossy()
            }));
        } else {
            extra_files.push(att.path.display().to_string());
        }
    }
    let final_text = if extra_files.is_empty() {
        text.to_owned()
    } else if text.trim().is_empty() {
        extra_files.iter().map(|p| format!("@{p}")).collect::<Vec<_>>().join(" ")
    } else {
        format!(
            "{}\n\nAttached files:\n{}",
            text,
            extra_files.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")
        )
    };
    input_items.push(json!({ "type": "text", "text": final_text }));

    input_items
}

fn send_turn_start(
    proc: &NdjsonProcess,
    id: i64,
    thread_id: &str,
    pp: &PendingPrompt,
    cwd: &str,
) -> bool {
    let mut params = json!({
        "threadId": thread_id,
        "cwd": cwd,
        "input": turn_input(&pp.text, &pp.attachments)
    });
    let clean_model = pp
        .model
        .as_deref()
        .filter(|s| !s.is_empty() && *s != "default");
    let clean_effort = pp.effort.as_deref().filter(|s| !s.is_empty());
    let is_plan = pp.mode.as_deref() == Some("plan");
    if let Some(m) = clean_model {
        params["model"] = json!(m);
        // Set `collaborationMode` explicitly for both `"plan"` and `"default"` so entering AND
        // exiting Codex Plan mode takes effect immediately on the active thread.
        params["collaborationMode"] = json!({
            "mode": if is_plan { "plan" } else { "default" },
            "settings": {
                "model": m,
                "reasoning_effort": clean_effort,
                "developer_instructions": Value::Null
            }
        });
    } else if is_plan {
        // Even if `model/list` has not resolved yet, still enforce Plan mode explicitly.
        params["collaborationMode"] = json!({
            "mode": "plan",
            "settings": {
                "model": "gpt-5.4",
                "reasoning_effort": clean_effort,
                "developer_instructions": Value::Null
            }
        });
    }
    if let Some(e) = clean_effort {
        params["effort"] = json!(e);
    }
    if is_plan {
        params["sandboxPolicy"] = json!({ "type": "readOnly" });
    } else {
        params["sandboxPolicy"] = if pp.mode.as_deref() == Some("never") {
            json!({ "type": "dangerFullAccess" })
        } else {
            json!({ "type": "workspaceWrite", "networkAccess": false })
        };
    }
    if let Some(ap) = pp.approval_policy() {
        params["approvalPolicy"] = json!(ap);
    }
    proc.send_json(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "turn/start",
        "params": params
    }))
}

fn codex_approval_options(allow_session: bool) -> Vec<ApprovalOption> {
    let mut opts = vec![ApprovalOption {
        id: "accept".into(),
        label: "Allow".into(),
        decision: ApprovalDecision::AllowOnce,
    }];
    if allow_session {
        opts.push(ApprovalOption {
            id: "acceptForSession".into(),
            label: "Always in session".into(),
            decision: ApprovalDecision::AllowSession,
        });
    }
    opts.push(ApprovalOption {
        id: "decline".into(),
        label: "Deny".into(),
        decision: ApprovalDecision::Deny,
    });
    opts
}

struct ParsedCodexModels {
    models: Vec<ModelOption>,
    default_model: Option<String>,
    default_efforts: HashMap<String, String>,
}

fn parse_codex_models(result: &Value) -> ParsedCodexModels {
    let Some(arr) = result.get("data").and_then(Value::as_array) else {
        return ParsedCodexModels {
            models: fallback_models(AgentKind::Codex),
            default_model: None,
            default_efforts: HashMap::new(),
        };
    };
    let mut out = Vec::new();
    let mut default_model = None;
    let mut default_efforts = HashMap::new();
    for m in arr {
        if m.get("hidden").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(id) = m
            .get("id")
            .or_else(|| m.get("model"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if m.get("isDefault").and_then(Value::as_bool) == Some(true) && default_model.is_none() {
            default_model = Some(id.to_string());
        }
        if let Some(def_eff) = m.get("defaultReasoningEffort").and_then(Value::as_str)
            && !def_eff.is_empty()
        {
            default_efforts.insert(id.to_string(), def_eff.to_string());
        }
        let label = m
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();
        let efforts = m
            .get("supportedReasoningEfforts")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|e| e.get("reasoningEffort").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        out.push(ModelOption {
            id: id.to_string(),
            label,
            tag: None,
            efforts,
        });
    }
    ParsedCodexModels {
        models: if out.is_empty() {
            fallback_models(AgentKind::Codex)
        } else {
            out
        },
        default_model,
        default_efforts,
    }
}

fn parse_codex_user_input(
    req_key: &str,
    submit_mode: crate::model::QuestionSubmitMode,
    params: &Value,
) -> Option<PendingQuestion> {
    crate::model::parse_questions_json(req_key, submit_mode, params.get("questions")?)
}

fn codex_tool_call_id(item: &Value, itype: &str) -> String {
    let raw = item.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if raw.is_empty() {
        format!("codex-{itype}")
    } else {
        raw.to_string()
    }
}

fn extract_function_call_output_text(output: Option<&Value>) -> Option<String> {
    let v = output?;
    if let Some(s) = v.as_str() {
        return (!s.is_empty()).then(|| s.to_string());
    }
    if let Some(arr) = v.as_array() {
        let parts: Vec<&str> = arr
            .iter()
            .filter_map(|entry| entry.get("text").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .collect();
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    None
}

fn receiver_ids(item: &Value) -> impl Iterator<Item = &str> {
    item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str)
        .chain(item["agentsStates"].as_object().into_iter().flat_map(|map| map.keys().map(String::as_str)))
        .filter(|id| !id.is_empty())
}

fn child_notification(thread: &str, method: &str, params: &Value, emit: &impl Fn(ChatEvent)) {
    let item = &params["item"];
    let (status, message) = match method {
        "turn/started" => (Some("running"), None),
        "turn/completed" => (params["turn"]["status"].as_str(), params["turn"]["error"]["message"].as_str()),
        "item/completed" if item["type"] == "agentMessage" && item["phase"] == "final_answer" =>
            (None, item["text"].as_str()),
        "item/started" => {
            let step = match item["type"].as_str() {
                Some("commandExecution") => "commandExecution",
                Some("fileChange") => "fileChange",
                Some("webSearch") => "webSearch",
                Some("mcpToolCall" | "dynamicToolCall") => item["tool"].as_str().unwrap_or("Tool"),
                _ => return,
            };
            emit(ChatEvent::SubagentActivity { thread: thread.into(), step: Some(step.into()), model: None });
            return;
        }
        _ => return,
    };
    emit(ChatEvent::Subagent { thread: thread.into(), task: None, status: status.map(str::to_owned),
        message: message.map(|s| s.chars().take(1600).collect()) });
}

fn emit_subagents(item: &Value, emit: &impl Fn(ChatEvent)) {
    let states = &item["agentsStates"];
    let ids = receiver_ids(item);
    let mut seen = HashSet::new();
    for thread in ids.filter(|id| seen.insert(*id)) {
        let state = &states[thread];
        let task = (item["tool"] == "spawnAgent").then(|| item["prompt"].as_str()).flatten();
        emit(ChatEvent::Subagent {
            thread: thread.into(),
            task: task.map(|s| s.chars().take(240).collect()),
            status: state["status"].as_str().map(str::to_owned),
            message: state["message"].as_str().map(|s| s.chars().take(800).collect()),
        });
    }
}

fn handle_codex_item_started(
    item: &Value,
    started_tool_ids: &mut HashSet<String>,
    emit: &impl Fn(ChatEvent),
) -> bool {
    let itype = item.get("type").and_then(Value::as_str).unwrap_or("");
    let id = codex_tool_call_id(item, itype);
    match itype {
        "commandExecution" => {
            let cmd = item.get("command").and_then(Value::as_str).unwrap_or("shell").to_string();
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Bash,
                title: "Ran".into(),
                target: cmd,
                input_preview: None,
                diff: None,
            });
            true
        }
        "fileChange" => {
            let (target, diff) = extract_codex_file_changes(item);
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Edit,
                title: "Edited".into(),
                target,
                input_preview: None,
                diff,
            });
            true
        }
        "mcpToolCall" | "dynamicToolCall" => {
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("Tool").to_string();
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Mcp,
                title: tool.clone(),
                target: tool,
                input_preview: item.get("arguments").and_then(|a| serde_json::to_string_pretty(a).ok()),
                diff: None,
            });
            true
        }
        "functionCallOutput" => {
            let name = item.get("name").and_then(Value::as_str).unwrap_or("").trim();
            if name.is_empty() || matches!(name, "request_user_input" | "update_plan") {
                return false;
            }
            let ns = item
                .get("namespace")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (kind, title, target) = if matches!(name, "exec" | "shell" | "exec_command" | "shell_command") {
                (ToolKind::Bash, "Ran".to_string(), name.to_string())
            } else {
                let full = match ns {
                    Some(prefix) => format!("{prefix}.{name}"),
                    None => name.to_string(),
                };
                (ToolKind::Other, full.clone(), full)
            };
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind,
                title,
                target,
                input_preview: None,
                diff: None,
            });
            true
        }
        "webSearch" => {
            let q = item.get("query").and_then(Value::as_str).unwrap_or("web").to_string();
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Web,
                title: "Searched".into(),
                target: q,
                input_preview: None,
                diff: None,
            });
            true
        }
        "imageView" => {
            let path = item.get("path").and_then(Value::as_str).unwrap_or("image").to_string();
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Read,
                title: "Viewed image".into(),
                target: path,
                input_preview: None,
                diff: None,
            });
            true
        }
        "collabAgentToolCall" => {
            emit_subagents(item, emit);
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("Subagent").to_string();
            let prompt = item.get("prompt").and_then(Value::as_str).unwrap_or("").to_string();
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Subagent,
                title: tool,
                target: prompt,
                input_preview: None,
                diff: None,
            });
            true
        }
        "enteredReviewMode" => {
            let rev = item.get("review").and_then(Value::as_str).unwrap_or("workspace").to_string();
            started_tool_ids.insert(id.clone());
            emit(ChatEvent::ToolStarted {
                call_id: id,
                kind: ToolKind::Search,
                title: "Code review".into(),
                target: rev,
                input_preview: None,
                diff: None,
            });
            true
        }
        _ => false,
    }
}

fn summarize_codex_permissions(requested: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(fs) = requested.get("fileSystem").filter(|v| !v.is_null()) {
        if let Some(writes) = fs.get("write").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            let list: Vec<&str> = writes.iter().filter_map(Value::as_str).collect();
            if !list.is_empty() {
                parts.push(format!("Write access: {}", list.join(", ")));
            }
        }
        if let Some(reads) = fs.get("read").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            let list: Vec<&str> = reads.iter().filter_map(Value::as_str).collect();
            if !list.is_empty() {
                parts.push(format!("Read access: {}", list.join(", ")));
            }
        }
    }
    if requested
        .get("network")
        .and_then(|n| n.get("enabled"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        parts.push("Network access".to_string());
    }
    if parts.is_empty() {
        "Grant requested additional permissions".to_string()
    } else {
        parts.join(" · ")
    }
}

fn handle_codex_item_completed(
    item: &Value,
    streamed_item_text: &mut bool,
    active_text_item_id: &mut Option<String>,
    streamed_text_ids: &HashSet<String>,
    started_tool_ids: &mut HashSet<String>,
    assistant_block_open: &mut bool,
    emit: &impl Fn(ChatEvent),
) {
    let raw_id = item.get("id").and_then(Value::as_str).unwrap_or("").trim();
    let itype = item.get("type").and_then(Value::as_str).unwrap_or("");
    let id = codex_tool_call_id(item, itype);
    match itype {
        "agentMessage" => {
            // Codex v2 Plan mode emits structured `AsyncUserInputQuestion` arrays directly on
            // `agentMessage.questions` (`delivery: "async"`). Surface them as an interactive
            // ReplyMessage Question Card instead of dropping or duplicating raw bullet lists.
            if let Some(raw_q) = item.get("questions").filter(|v| !v.is_null())
                && let Some(q) = crate::model::parse_questions_json(
                    if raw_id.is_empty() { "codex-async-q" } else { raw_id },
                    crate::model::QuestionSubmitMode::ReplyMessage,
                    raw_q,
                )
            {
                *streamed_item_text = false;
                *active_text_item_id = None;
                *assistant_block_open = false;
                emit(ChatEvent::QuestionRequested(q));
                return;
            }
            let already_streamed = (!raw_id.is_empty() && streamed_text_ids.contains(raw_id))
                || (raw_id.is_empty() && *streamed_item_text);
            if !already_streamed
                && let Some(text) = item.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                if *assistant_block_open && !text.starts_with("\n\n") {
                    let sep = if text.starts_with('\n') { "\n" } else { "\n\n" };
                    emit(ChatEvent::TextDelta(sep.to_string()));
                }
                *assistant_block_open = true;
                emit(ChatEvent::TextDelta(text.to_string()));
            }
            *streamed_item_text = false;
            if raw_id.is_empty() || active_text_item_id.as_deref() == Some(raw_id) {
                *active_text_item_id = None;
            }
        }
        "commandExecution" => {
            if !started_tool_ids.contains(&id) && handle_codex_item_started(item, started_tool_ids, emit) {
                *assistant_block_open = false;
                *streamed_item_text = false;
                *active_text_item_id = None;
            }
            let exit = item.get("exitCode").and_then(Value::as_i64);
            let output = item.get("aggregatedOutput").and_then(Value::as_str).map(str::to_string);
            let status = if exit.is_some_and(|c| c != 0)
                || matches!(item.get("status").and_then(Value::as_str), Some("failed" | "declined"))
            {
                ToolStatus::Error
            } else {
                ToolStatus::Done
            };
            emit(ChatEvent::ToolCompleted {
                call_id: id,
                output,
                diff: None,
                status,
            });
        }
        "fileChange" => {
            if !started_tool_ids.contains(&id) && handle_codex_item_started(item, started_tool_ids, emit) {
                *assistant_block_open = false;
                *streamed_item_text = false;
                *active_text_item_id = None;
            }
            let (_, diff) = extract_codex_file_changes(item);
            let status = if matches!(item.get("status").and_then(Value::as_str), Some("failed" | "declined")) {
                ToolStatus::Error
            } else {
                ToolStatus::Done
            };
            emit(ChatEvent::ToolCompleted {
                call_id: id,
                output: None,
                diff,
                status,
            });
        }
        "functionCallOutput" => {
            let started_now = !started_tool_ids.contains(&id)
                && handle_codex_item_started(item, started_tool_ids, emit);
            if started_now {
                *assistant_block_open = false;
                *streamed_item_text = false;
                *active_text_item_id = None;
            }
            if started_tool_ids.contains(&id) {
                let output = extract_function_call_output_text(item.get("output"));
                let failed = item.get("error").is_some_and(|e| !e.is_null())
                    || matches!(item.get("status").and_then(Value::as_str), Some("failed" | "declined"));
                emit(ChatEvent::ToolCompleted {
                    call_id: id,
                    output,
                    diff: None,
                    status: if failed { ToolStatus::Error } else { ToolStatus::Done },
                });
            }
        }
        "contextCompaction" => {
            let summary = item
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            emit(ChatEvent::Compacted { summary });
        }
        "plan" => {
            if let Some(body) = item.get("text").and_then(Value::as_str)
                && !body.trim().is_empty()
            {
                emit(ChatEvent::ProposedPlan(body.to_owned()));
            }
            let already_streamed = (!raw_id.is_empty() && streamed_text_ids.contains(raw_id))
                || (raw_id.is_empty() && *streamed_item_text);
            if !already_streamed
                && let Some(text) = item.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                if *assistant_block_open && !text.starts_with("\n\n") {
                    let sep = if text.starts_with('\n') { "\n" } else { "\n\n" };
                    emit(ChatEvent::TextDelta(sep.to_string()));
                }
                *assistant_block_open = true;
                emit(ChatEvent::TextDelta(text.to_string()));
            }
            *streamed_item_text = false;
            if raw_id.is_empty() || active_text_item_id.as_deref() == Some(raw_id) {
                *active_text_item_id = None;
            }
        }
        "imageView" | "enteredReviewMode" => {
            if !started_tool_ids.contains(&id) && handle_codex_item_started(item, started_tool_ids, emit) {
                *assistant_block_open = false;
                *streamed_item_text = false;
                *active_text_item_id = None;
            }
            emit(ChatEvent::ToolCompleted {
                call_id: id,
                output: None,
                diff: None,
                status: ToolStatus::Done,
            });
        }
        "mcpToolCall" | "dynamicToolCall" | "webSearch" | "collabAgentToolCall" => {
            if itype == "collabAgentToolCall" && started_tool_ids.contains(&id) {
                emit_subagents(item, emit);
            }
            if !started_tool_ids.contains(&id) && handle_codex_item_started(item, started_tool_ids, emit) {
                *assistant_block_open = false;
                *streamed_item_text = false;
                *active_text_item_id = None;
            }
            let failed = item.get("error").is_some_and(|e| !e.is_null())
                || item.get("status").and_then(Value::as_str) == Some("failed");
            let output = ["error", "result", "agentsStates"].into_iter()
                .find_map(|key| item.get(key).filter(|v| !v.is_null()))
                .and_then(|v| v.as_str().map(str::to_string).or_else(|| serde_json::to_string_pretty(v).ok()));
            emit(ChatEvent::ToolCompleted {
                call_id: id,
                output,
                diff: None,
                status: if failed { ToolStatus::Error } else { ToolStatus::Done },
            });
        }
        _ => {}
    }
}

fn extract_codex_file_changes(item: &Value) -> (String, Option<String>) {
    let Some(changes) = item.get("changes").and_then(Value::as_array) else {
        return ("workspace files".into(), None);
    };
    let mut paths = Vec::new();
    let mut diffs = Vec::new();
    for ch in changes {
        if let Some(p) = ch.get("path").and_then(Value::as_str) {
            paths.push(p.to_string());
        }
        if let Some(d) = ch.get("diff").and_then(Value::as_str) {
            diffs.push(d.to_string());
        }
    }
    let target = match paths.len() {
        0 => "workspace files".into(),
        1 => paths[0].clone(),
        n => format!("{} (+{} more)", paths[0], n - 1),
    };
    let diff = (!diffs.is_empty()).then(|| diffs.join("\n"));
    (target, diff)
}

fn parse_codex_skills(result: &Value) -> Vec<SlashCommand> {
    let Some(data) = result.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for entry in data {
        let Some(skills) = entry.get("skills").and_then(Value::as_array) else {
            continue;
        };
        for s in skills {
            if s.get("enabled").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let Some(name) = s.get("name").and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty()) else {
                continue;
            };
            if !seen.insert(name.to_string()) {
                continue;
            }
            let desc = s
                .get("interface")
                .and_then(|i| i.get("shortDescription"))
                .and_then(Value::as_str)
                .filter(|x| !x.trim().is_empty())
                .or_else(|| s.get("description").and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_string();
            out.push(SlashCommand {
                name: name.to_string(),
                description: desc,
                argument_hint: None,
                is_skill: true,
                trigger_prefix: '$',
            });
        }
    }
    out
}

#[cfg(test)]
mod subagent_tests {
    use super::*;

    #[test]
    fn child_events_only_expose_tool_names_and_final_answers() {
        let events = std::cell::RefCell::new(Vec::new());
        let emit = |e| events.borrow_mut().push(e);
        child_notification("a", "item/started", &json!({"item":{"type":"reasoning"}}), &emit);
        child_notification("a", "item/started", &json!({"item":{"type":"commandExecution","command":"private"}}), &emit);
        for phase in ["commentary", "final_answer"] {
            child_notification("a", "item/completed",
                &json!({"item":{"type":"agentMessage","phase":phase,"text":phase}}), &emit);
        }
        child_notification("a", "turn/completed", &json!({"turn":{"status":"completed"}}), &emit);
        assert!(matches!(events.into_inner().as_slice(), [
            ChatEvent::SubagentActivity { thread, step: Some(step), .. },
            ChatEvent::Subagent { message: Some(answer), .. },
            ChatEvent::Subagent { status: Some(status), .. },
        ] if thread == "a" && step == "commandExecution" && answer == "final_answer" && status == "completed"));
    }

    #[test]
    fn one_update_per_receiver_with_provider_status_only() {
        let item = json!({
            "tool":"wait", "status":"completed", "receiverThreadIds":["a","b","a"],
            "agentsStates":{"a":{"status":"running"},"c":{"status":"completed","message":"Found 3 paths"}}
        });
        let events = std::cell::RefCell::new(Vec::new());
        emit_subagents(&item, &|event| events.borrow_mut().push(event));
        let events = events.into_inner();
        assert_eq!(events.len(), 3);
        assert!(matches!(&events[0], ChatEvent::Subagent { status: Some(s), .. } if s == "running"));
        assert!(matches!(&events[1], ChatEvent::Subagent { status: None, .. }));
        assert!(matches!(&events[2], ChatEvent::Subagent { message: Some(m), .. } if m == "Found 3 paths"));
    }
}
