//! Hydrates past conversation turns from local CLI session logs (`tc-agent`) into structured
//! `ChatItem`s when switching from Terminal -> Chat on an existing session.

use std::path::Path;

use serde_json::Value;
use tc_agent::sessions::Roots;
use tc_core::agent::AgentKind;

use crate::model::{
    ChatAttachment, ChatItem, SessionSettings, ToolStatus, TurnMetrics, classify_tool, diff_line_counts,
};

/// Maximum tail bytes read from a session file during Terminal -> Chat hydration.
const HYDRATE_BUDGET: u64 = 384 * 1024;
/// Maximum items hydrated so giant multi-day transcripts stay instant to render.
const MAX_HYDRATED_ITEMS: usize = 120;

pub const LIMIT_RETRY_LABEL: &str = "Continue the interrupted task";
pub const LIMIT_RETRY_PROMPT: &str =
    "Continue the last task interrupted by the usage limit. Check what already completed and do not repeat completed actions.";

/// Keep delegation attached to the original request across automatic limit retries.
pub fn delegation_prompt(items: &[ChatItem]) -> Option<(u64, &str)> {
    let mut prompts = items.iter().rev().filter_map(|item| match item {
        ChatItem::User { id, text, .. } => Some((*id, text.trim())),
        _ => None,
    });
    let latest = prompts.clone().next()?;
    prompts.find(|(_, text)| !matches!(*text, LIMIT_RETRY_LABEL | LIMIT_RETRY_PROMPT))
        .or(Some(latest))
}

/// The UI owns private attachment storage. A transcript path is a hint only.
pub type ImageResolver = fn(Option<&Path>, &str) -> Option<ChatAttachment>;

fn no_images(_: Option<&Path>, _: &str) -> Option<ChatAttachment> { None }

/// Only structured TernaryCode tool results can restore legacy task placement.
/// The prompt ID refers to the returned item list, never to a saved UI item ID.
#[derive(Debug)]
pub struct Delegation {
    pub id: u64,
    pub title: String,
    pub prompt_id: u64,
    pub report: Option<String>,
}

pub fn hydrate_delegations(roots: &Roots, cwd: &Path, session_id: &str) -> (Vec<ChatItem>, Vec<Delegation>) {
    hydrate_delegations_with_images(roots, cwd, session_id, no_images)
}

pub fn hydrate_delegations_with_images(roots: &Roots, cwd: &Path, session_id: &str, images: ImageResolver) -> (Vec<ChatItem>, Vec<Delegation>) {
    let Some(path) = tc_agent::transcript::find(AgentKind::Codex, roots, cwd, session_id) else {
        return Default::default();
    };
    // Only needed for legacy parent chats. Tool outputs often dwarf visible messages.
    let records = history_records(&path, AgentKind::Codex, true);
    let mut tasks = Vec::new();
    let mut items = codex_history(&records, Some(&mut tasks), images);
    items.drain(..items.len().saturating_sub(MAX_HYDRATED_ITEMS));
    (items, tasks)
}

fn delegation_event(item: &Value, items: &[ChatItem], tasks: &mut Vec<Delegation>) {
    if item["type"] != "McpToolCall" || item["server"] != "ternarycode"
        || item["status"] != "completed" || item["result"]["isError"] == true
        || !matches!(item["tool"].as_str(), Some("agent_spawn" | "agent_status")) { return; }
    let Some(text) = item["result"]["content"][0]["text"].as_str() else { return };
    let Ok(data) = serde_json::from_str::<Value>(text) else { return };
    let Some(workers) = data["workers"].as_array() else { return };
    for worker in workers {
        let Some(id) = worker["id"].as_u64() else { continue };
        if item["tool"] == "agent_spawn" && data["created"].as_array().is_some_and(|ids| ids.contains(&worker["id"]))
            && let Some((prompt_id, _)) = delegation_prompt(items)
            && let Some(title) = worker["title"].as_str()
        {
            tasks.push(Delegation { id, title: title.into(), prompt_id, report: None });
        }
        if let Some(task) = tasks.iter_mut().rev().find(|t| t.id == id) {
            match worker["state"].as_str() {
                Some("done") => task.report = worker["report"].as_str().map(str::to_owned),
                Some("working" | "failed" | "blocked" | "rate_limited") => task.report = None,
                _ => {}
            }
        }
    }
}

/// Loads recent structured items for `(agent, cwd, session_id)` if a local transcript exists.
pub fn hydrate_session(
    agent: AgentKind,
    roots: &Roots,
    cwd: &Path,
    session_id: &str,
) -> Vec<ChatItem> {
    hydrate_with_images(agent, roots, cwd, session_id, no_images)
}

pub fn hydrate_with_images(
    agent: AgentKind, roots: &Roots, cwd: &Path, session_id: &str, images: ImageResolver,
) -> Vec<ChatItem> {
    if agent == AgentKind::OpenCode {
        let mut items = hydrate_opencode(session_id);
        if items.len() > MAX_HYDRATED_ITEMS {
            let drop_n = items.len() - MAX_HYDRATED_ITEMS;
            items.drain(..drop_n);
        }
        return items;
    }
    let path = match agent {
        AgentKind::Claude | AgentKind::Codex => {
            tc_agent::transcript::find(agent, roots, cwd, session_id)
        }
        AgentKind::Antigravity => {
            let p = roots
                .antigravity
                .join("brain")
                .join(session_id)
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            p.is_file().then_some(p)
        }
        _ => None,
    };
    let Some(path) = path else {
        return Vec::new();
    };
    let records = history_records(&path, agent, false);
    let mut items = match agent {
        AgentKind::Claude => parse_claude_records(&records, images),
        AgentKind::Codex => codex_history(&records, None, images),
        AgentKind::Antigravity => parse_agy_records(&records),
        _ => Vec::new(),
    };
    if items.len() > MAX_HYDRATED_ITEMS {
        let drop_n = items.len() - MAX_HYDRATED_ITEMS;
        items.drain(..drop_n);
    }
    items
}

/// Lists recent OpenCode sessions matching `cwd` (via `opencode session list --format json`).
pub fn list_opencode_sessions(cwd: &Path, limit: usize) -> Vec<tc_agent::sessions::Session> {
    let mut cmd = crate::transport::std_command(
        "opencode",
        &["session", "list", "--format", "json", "--max-count", "40"],
        None,
    );
    cmd.stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let Some(start) = raw.find('[') else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw[start..]) else {
        return Vec::new();
    };
    parse_opencode_sessions_json(&val, cwd, limit)
}

fn parse_opencode_sessions_json(
    val: &Value,
    cwd: &Path,
    limit: usize,
) -> Vec<tc_agent::sessions::Session> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let want_norm = normalize_dir_key(cwd);
    let mut out = Vec::new();
    for s in arr {
        let Some(id) = s.get("id").and_then(Value::as_str).filter(|x| !x.is_empty()) else {
            continue;
        };
        if let Some(dir) = s.get("directory").and_then(Value::as_str).filter(|d| !d.is_empty())
            && normalize_dir_key(Path::new(dir)) != want_norm
        {
            continue;
        }
        let title = s
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("OpenCode session")
            .to_string();
        let ms = s.get("updated").and_then(Value::as_u64).unwrap_or(0);
        let updated = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms);
        out.push(tc_agent::sessions::Session {
            id: id.to_string(),
            title,
            updated,
            branch: None,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn normalize_dir_key(p: &Path) -> String {
    let canonical = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canonical
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn hydrate_opencode(session_id: &str) -> Vec<ChatItem> {
    if !tc_agent::sessions::valid_session_id(session_id) {
        return Vec::new();
    }
    let mut cmd = crate::transport::std_command("opencode", &["export", session_id], None);
    cmd.stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let Some(start) = raw.find('{') else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw[start..]) else {
        return Vec::new();
    };
    parse_opencode_export_json(&val)
}

fn parse_opencode_export_json(val: &Value) -> Vec<ChatItem> {
    let Some(messages) = val.get("messages").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut next_id = 1u64;
    let mut next = || {
        let id = next_id;
        next_id += 1;
        id
    };
    for msg in messages {
        let role = msg
            .get("info")
            .and_then(|i| i.get("role"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(parts) = msg.get("parts").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            let ptype = part.get("type").and_then(Value::as_str).unwrap_or("");
            match (role, ptype) {
                ("user", "text") => {
                    if part.get("synthetic").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    if let Some(t) = part.get("text").and_then(Value::as_str).map(str::trim)
                        && !t.is_empty()
                    {
                        out.push(ChatItem::User {
                            id: next(),
                            text: t.to_string(),
                            attachments: Vec::new(),
                        });
                    }
                }
                ("assistant", "reasoning") => {
                    if let Some(t) = part.get("text").and_then(Value::as_str).map(str::trim)
                        && !t.is_empty()
                    {
                        let dur = part.get("time").and_then(|tm| {
                            let s = tm.get("start").and_then(Value::as_u64)?;
                            let e = tm.get("end").and_then(Value::as_u64)?;
                            (e >= s).then_some(e - s)
                        });
                        out.push(ChatItem::Thinking {
                            id: next(),
                            text: t.to_string(),
                            done: true,
                            duration_ms: dur,
                        });
                    }
                }
                ("assistant", "text") => {
                    if let Some(t) = part.get("text").and_then(Value::as_str).map(str::trim)
                        && !t.is_empty()
                    {
                        out.push(ChatItem::Assistant {
                            id: next(),
                            text: t.to_string(),
                            done: true,
                            metrics: None,
                        });
                    }
                }
                ("assistant", "tool") => {
                    let cid = part
                        .get("callID")
                        .or_else(|| part.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let tool = part
                        .get("tool")
                        .and_then(Value::as_str)
                        .unwrap_or("Tool")
                        .to_string();
                    let state = part.get("state");
                    let input = state.and_then(|s| s.get("input"));
                    let title = state
                        .and_then(|s| s.get("title"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&tool)
                        .to_string();
                    let target = summarize_tool_target(&title, input);
                    let diff = synthesize_edit_diff(input);
                    let (lines_added, lines_removed) =
                        diff.as_deref().map(diff_line_counts).unwrap_or((0, 0));
                    let output = state
                        .and_then(|s| s.get("output"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let status = match state.and_then(|s| s.get("status")).and_then(Value::as_str) {
                        Some("error") | Some("failed") => ToolStatus::Error,
                        _ => ToolStatus::Done,
                    };
                    out.push(ChatItem::ToolCall {
                        id: next(),
                        call_id: cid,
                        kind: classify_tool(&tool),
                        title,
                        target,
                        input_preview: input.and_then(|v| serde_json::to_string_pretty(v).ok()),
                        output,
                        diff,
                        status,
                        lines_added,
                        lines_removed,
                        duration_ms: None,
                    });
                }
                _ => {}
            }
        }
    }
    out
}

fn read_tail_jsonl(path: &Path, budget: u64) -> Vec<Value> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return Vec::new();
    };
    let start = len.saturating_sub(budget);
    if start > 0 && f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    // A byte window can start in the middle of a UTF-8 code point.
    let mut bytes = Vec::new();
    if f.take(budget).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&bytes);
    let slice = if start > 0 {
        raw.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        raw.as_ref()
    };
    slice
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

// A screenshot alone can exceed the old 384 KiB window. Scan backwards in
// chunks, skipping tool payloads before parsing and bounding retained JSON.
fn history_records(path: &Path, agent: AgentKind, tasks: bool) -> Vec<Value> {
    use std::io::{Read, Seek, SeekFrom};
    use std::collections::VecDeque;
    if !matches!(agent, AgentKind::Codex | AgentKind::Claude) {
        return read_tail_jsonl(path, HYDRATE_BUDGET);
    }
    let Ok(mut file) = std::fs::File::open(path) else { return vec![] };
    let Ok(mut end) = file.metadata().map(|m| m.len()) else { return vec![] };
    let floor = end.saturating_sub(64 * 1024 * 1024);
    let mut records = VecDeque::new();
    let mut tail: Vec<Vec<u8>> = Vec::new();
    let mut retained = 0;
    while end > floor && records.len() < 2 * MAX_HYDRATED_ITEMS {
        let start = end.saturating_sub(512 * 1024).max(floor);
        let mut block = vec![0; (end - start) as usize];
        if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut block).is_err() { break; }
        end = start;
        let mut lines = block.rsplit(|&b| b == b'\n').peekable();
        while let Some(line) = lines.next() {
            let partial = lines.peek().is_none() && start != 0;
            let mut joined;
            let line = if partial && line.len() == block.len() {
                tail.push(line.to_vec());
                break;
            } else if partial || !tail.is_empty() {
                joined = line.to_vec();
                while let Some(part) = tail.pop() { joined.extend(part); }
                if partial { tail.push(joined); break; }
                joined.as_slice()
            } else { line };
            if line.is_empty() || line.len() > 32 * 1024 * 1024 { continue; }
            if agent == AgentKind::Codex {
                let prefix = String::from_utf8_lossy(&line[..line.len().min(512)]);
                if !prefix.contains("\"message\"") && !prefix.contains("\"user_message\"")
                    && !prefix.contains("\"agent_message\"") && !(tasks && prefix.contains("\"item_completed\""))
                { continue; }
            }
            let Ok(record) = serde_json::from_slice::<Value>(line) else { continue };
            if agent == AgentKind::Codex {
                let payload = &record["payload"];
                match payload["type"].as_str() {
                    Some("message") if matches!(payload["role"].as_str(), Some("assistant" | "user")) => {}
                    Some("agent_message" | "user_message") => {}
                    Some("item_completed") if tasks && payload["item"]["server"] == "ternarycode" => {}
                    _ => continue,
                }
            }
            retained += line.len();
            if retained > 32 * 1024 * 1024 { return records.into(); }
            records.push_front(record);
            if records.len() == 2 * MAX_HYDRATED_ITEMS { break; }
        }
    }
    records.into()
}

fn parse_claude_records(records: &[Value], images: ImageResolver) -> Vec<ChatItem> {
    let mut out = Vec::new();
    let mut next_id = 1u64;
    let mut next = || {
        let id = next_id;
        next_id += 1;
        id
    };

    for rec in records {
        if rec.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || rec.get("isMeta").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let kind = rec.get("type").and_then(Value::as_str).unwrap_or("");
        let Some(content) = rec.get("message").and_then(|m| m.get("content")) else {
            continue;
        };
        match kind {
            "user" => {
                if let Some(s) = content.as_str() {
                    let t = s.trim();
                    if !t.is_empty()
                        && !t.starts_with("<local-command")
                        && !t.starts_with("<command-name>")
                    {
                        out.push(ChatItem::User { id: next(), text: t.to_string(), attachments: Vec::new() });
                    }
                } else if let Some(arr) = content.as_array() {
                    let mut attachments = Vec::new();
                    let mut parts = Vec::new();
                    for b in arr {
                        let bt = b.get("type").and_then(Value::as_str).unwrap_or("");
                        if bt == "text" {
                            if let Some(t) = b["text"].as_str() { parts.push(t); }
                        } else if bt == "image" && b["source"]["type"] == "base64" {
                            if let Some(image) = b["source"]["data"].as_str().and_then(|data| images(None, data)) {
                                attachments.push(image);
                            }
                        } else if bt == "tool_result" {
                            let cid = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                            let is_err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            let res_text = extract_text_content(b.get("content"));
                            if let Some(ChatItem::ToolCall { output, status, .. }) = out
                                .iter_mut()
                                .rev()
                                .find(|it| matches!(it, ChatItem::ToolCall { call_id, .. } if call_id == cid))
                            {
                                if !res_text.is_empty() {
                                    *output = res_text;
                                }
                                *status = if is_err { ToolStatus::Error } else { ToolStatus::Done };
                            }
                        }
                    }
                    let text = parts.join("\n").trim().to_owned();
                    if !text.is_empty() || !attachments.is_empty() {
                        out.push(ChatItem::User { id: next(), text, attachments });
                    }
                }
            }
            "assistant" => {
                if let Some(arr) = content.as_array() {
                    for b in arr {
                        match b.get("type").and_then(Value::as_str).unwrap_or("") {
                            "thinking" => {
                                if let Some(t) = b.get("thinking").and_then(Value::as_str) {
                                    let t = t.trim();
                                    if !t.is_empty() {
                                        out.push(ChatItem::Thinking {
                                            id: next(),
                                            text: t.to_string(),
                                            done: true,
                                            duration_ms: None,
                                        });
                                    }
                                }
                            }
                            "text" => {
                                if let Some(t) = b.get("text").and_then(Value::as_str) {
                                    let t = t.trim();
                                    if !t.is_empty() {
                                        out.push(ChatItem::Assistant {
                                            id: next(),
                                            text: t.to_string(),
                                            done: true,
                                            metrics: None,
                                        });
                                    }
                                }
                            }
                            "tool_use" => {
                                let name = b.get("name").and_then(Value::as_str).unwrap_or("Tool");
                                if matches!(name, "AskUserQuestion" | "TodoWrite") {
                                    continue;
                                }
                                let cid = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                let inp = b.get("input");
                                let target = summarize_tool_target(name, inp);
                                let diff = synthesize_edit_diff(inp);
                                let (lines_added, lines_removed) =
                                    diff.as_deref().map(diff_line_counts).unwrap_or((0, 0));
                                out.push(ChatItem::ToolCall {
                                    id: next(),
                                    call_id: cid,
                                    kind: classify_tool(name),
                                    title: name.to_string(),
                                    target,
                                    input_preview: inp.and_then(|v| serde_json::to_string_pretty(v).ok()),
                                    output: String::new(),
                                    diff,
                                    status: ToolStatus::Done,
                                    lines_added,
                                    lines_removed,
                                    duration_ms: None,
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn is_codex_synthetic_user_block(t: &str) -> bool {
    let trimmed = t.trim_start();
    trimmed.starts_with("<environment_context>")
        || trimmed.starts_with("<permissions")
        || trimmed.starts_with("<user_instructions>")
        || trimmed.starts_with("<INSTRUCTIONS>")
        || trimmed.starts_with("<AGENTS.md")
        || trimmed.starts_with("# AGENTS.md instructions")
        || trimmed.starts_with("<turn_aborted>")
        || trimmed.starts_with("<skill")
        || trimmed.starts_with("<multi_agent")
}

// Consume only protocol triplets. Literal tags typed in a text block stay literal.
fn codex_prompt(content: &Value, images: ImageResolver) -> (String, Vec<ChatAttachment>) {
    let Some(blocks) = content.as_array() else { return (extract_text_content(Some(content)), vec![]) };
    let mut parts = Vec::new();
    let mut attachments = Vec::new();
    let mut i = 0;
    while i < blocks.len() {
        let block = &blocks[i];
        let text = block["text"].as_str().unwrap_or("").trim();
        let wrapped = text.starts_with("<image name=[Image #") && text.ends_with('>')
            && blocks.get(i+1).is_some_and(|v| v["type"] == "input_image")
            && blocks.get(i+2).is_some_and(|v| v["text"] == "</image>");
        if wrapped || block["type"] == "input_image" {
            let hint = text.split_once(" path=\"").and_then(|(_,p)| p.strip_suffix("\">")).map(Path::new);
            let image = &blocks[i + usize::from(wrapped)];
            if let Some(data) = image["image_url"].as_str().and_then(|url| url.strip_prefix("data:image/"))
                .and_then(|url| url.split_once(";base64,").map(|(_,data)| data))
                && let Some(attachment) = images(hint, data)
            {
                attachments.push(attachment);
            }
            if wrapped { i += 2; }
        } else if !text.is_empty() {
            parts.push(text);
        }
        i += 1;
    }
    (parts.join("\n"), attachments)
}

fn codex_history(records: &[Value], mut tasks: Option<&mut Vec<Delegation>>, images: ImageResolver) -> Vec<ChatItem> {
    let mut out = Vec::new();
    let mut next_id = 1u64;
    let mut next = || {
        let id = next_id;
        next_id += 1;
        id
    };

    let mut previous_source = None;
    let mut push_user = |out: &mut Vec<ChatItem>, id: u64, text: String, attachments: Vec<ChatAttachment>, event: bool| {
        if (text.is_empty() && attachments.is_empty()) || is_codex_synthetic_user_block(&text) { return; }
        // Codex can emit both a message and its text-only event, in either order.
        // Two consecutive messages from the same source can be distinct sends.
        if previous_source == Some(!event)
            && let Some(ChatItem::User { text: prev, attachments: saved, .. }) = out.last_mut()
            && prev == &text
        {
            if !attachments.is_empty() { *saved = attachments; }
            previous_source = None;
            return;
        }
        previous_source = Some(event);
        out.push(ChatItem::User { id, text, attachments });
    };
    let push_assistant = |out: &mut Vec<ChatItem>, id: u64, text: String| {
        if out.last().is_some_and(|it| matches!(it, ChatItem::Assistant { text: prev, .. } if prev == &text)) {
            return;
        }
        out.push(ChatItem::Assistant { id, text, done: true, metrics: None });
    };

    for rec in records {
        let rtype = rec.get("type").and_then(Value::as_str).unwrap_or("");
        if rtype == "event_msg"
            && let Some(payload) = rec.get("payload")
        {
            let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
            if ptype == "item_completed" && let Some(tasks) = tasks.as_deref_mut() {
                delegation_event(&payload["item"], &out, tasks);
            }
            if ptype == "user_message"
                && let Some(msg) = payload.get("message").and_then(Value::as_str)
            {
                let t = msg.trim();
                if !t.is_empty() {
                    push_user(&mut out, next(), t.to_string(), vec![], true);
                }
            } else if ptype == "agent_message"
                && let Some(msg) = payload.get("message").and_then(Value::as_str)
            {
                let t = msg.trim();
                if !t.is_empty() {
                    push_assistant(&mut out, next(), t.to_string());
                }
            }
        } else if rtype == "response_item"
            && let Some(payload) = rec.get("payload")
        {
            let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
            if ptype == "message" {
                let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                if role == "user" {
                    let (text, attachments) = codex_prompt(&payload["content"], images);
                    push_user(&mut out, next(), text, attachments, false);
                } else if role == "assistant" {
                    let text = extract_text_content(payload.get("content"));
                    if !text.is_empty() { push_assistant(&mut out, next(), text); }
                }
            }
        }
    }
    out
}

fn parse_agy_records(records: &[Value]) -> Vec<ChatItem> {
    let mut out = Vec::new();
    let mut next_id = 1u64;
    let mut next = || {
        let id = next_id;
        next_id += 1;
        id
    };
    for rec in records {
        let rtype = rec
            .get("type")
            .or_else(|| rec.get("role"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let raw_text = rec
            .get("content")
            .or_else(|| rec.get("text"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| Some(extract_text_content(Some(v))))
            })
            .unwrap_or_default();
        match rtype {
            "USER_INPUT" => {
                // Real `agy` transcript wraps user messages inside `<USER_REQUEST>...</USER_REQUEST>`.
                let cleaned = extract_agy_user_request(&raw_text);
                if !cleaned.is_empty() {
                    out.push(ChatItem::User { id: next(), text: cleaned, attachments: Vec::new() });
                }
            }
            "PLANNER_RESPONSE" | "assistant" | "model" => {
                let trimmed = raw_text.trim();
                if !trimmed.is_empty() {
                    let inp = rec.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let cached = rec.get("cache_read_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let out_t = rec.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let total = inp.saturating_add(out_t);
                    let metrics = (total > 0).then_some(TurnMetrics {
                        duration_ms: None,
                        total_tokens: total,
                        input_tokens: inp,
                        output_tokens: out_t,
                        cached_tokens: cached,
                        thought_tokens: 0,
                        cost_usd: None,
                        model_label: None,
                        effort: None,
                    });
                    out.push(ChatItem::Assistant {
                        id: next(),
                        text: trimmed.to_string(),
                        done: true,
                        metrics,
                    });
                }
            }
            "user" => {
                let trimmed = raw_text.trim();
                if !trimmed.is_empty() {
                    out.push(ChatItem::User {
                        id: next(),
                        text: trimmed.to_string(),
                        attachments: Vec::new(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

fn extract_agy_user_request(raw: &str) -> String {
    if let Some(after) = raw.split_once("<USER_REQUEST>").map(|(_, r)| r) {
        let inner = after
            .split_once("</USER_REQUEST>")
            .map(|(l, _)| l)
            .unwrap_or(after);
        return inner.trim().to_string();
    }
    raw.trim().to_string()
}

pub(crate) fn extract_text_content(v: Option<&Value>) -> String {
    let Some(v) = v else {
        return String::new();
    };
    if let Some(s) = v.as_str() {
        return s.trim().to_string();
    }
    if let Some(arr) = v.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(Value::as_str) {
                let t = t.trim();
                if !t.is_empty() {
                    parts.push(t.to_string());
                }
            }
        }
        return parts.join("\n");
    }
    String::new()
}

pub(crate) fn summarize_tool_target(name: &str, input: Option<&Value>) -> String {
    let Some(obj) = input.and_then(Value::as_object) else {
        return name.to_string();
    };
    for key in [
        "CommandLine",
        "command",
        "file_path",
        "Path",
        "path",
        "Pattern",
        "pattern",
        "Query",
        "query",
        "Url",
        "url",
        "description",
    ] {
        if let Some(val) = obj.get(key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let first = trimmed.lines().next().unwrap_or(trimmed);
                // Shorten absolute paths to basename for tidy activity lines
                if (key == "Path" || key == "path" || key == "file_path")
                    && let Some(bn) = Path::new(first).file_name().and_then(|s| s.to_str())
                {
                    return bn.to_string();
                }
                return first.to_string();
            }
        }
    }
    name.to_string()
}

pub(crate) fn synthesize_edit_diff(input: Option<&Value>) -> Option<String> {
    let obj = input?.as_object()?;
    let old = obj
        .get("old_string")
        .or_else(|| obj.get("Target"))
        .and_then(Value::as_str);
    let new = obj
        .get("new_string")
        .or_else(|| obj.get("Replacement"))
        .and_then(Value::as_str);
    if old.is_none() && new.is_none() {
        return None;
    }
    let mut diff = String::new();
    if let Some(o) = old {
        for line in o.lines().take(60) {
            diff.push('-');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    if let Some(n) = new {
        for line in n.lines().take(60) {
            diff.push('+');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    (!diff.is_empty()).then_some(diff)
}

/// Normalizes a candidate effort word (`low`, `medium`, `high`, `xhigh`, `max`, `minimal`).
fn parse_effort_token(raw: &str) -> Option<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "minimal" | "min" => Some("minimal".into()),
        "low" => Some("low".into()),
        "medium" | "med" => Some("medium".into()),
        "high" => Some("high".into()),
        "xhigh" | "extra" | "extra-high" | "extra_high" => Some("xhigh".into()),
        "max" => Some("max".into()),
        _ => None,
    }
}

/// Splits an Antigravity compound model ID or display name into `(base_model, effort)`:
/// - `"gemini-4-hydrogen-low"` -> `("gemini-4-hydrogen", Some("low"))`
/// - `"Gemini 4 Hydrogen (Low)"` -> `("Gemini 4 Hydrogen", Some("low"))`
fn split_agy_model_and_effort(raw: &str) -> (Option<String>, Option<String>) {
    let s = raw.trim();
    if s.is_empty() {
        return (None, None);
    }
    // Display form: `"Gemini 4 Hydrogen (Low)"`
    if let Some(open) = s.rfind('(')
        && s.ends_with(')')
    {
        let inside = &s[open + 1..s.len() - 1];
        if let Some(eff) = parse_effort_token(inside) {
            let base = s[..open].trim();
            return ((!base.is_empty()).then(|| base.to_string()), Some(eff));
        }
    }
    // ID form: `"gemini-4-hydrogen-low"`
    if let Some((head, tail)) = s.rsplit_once('-')
        && let Some(eff) = parse_effort_token(tail)
        && !head.is_empty()
    {
        return (Some(head.to_string()), Some(eff));
    }
    (Some(s.to_string()), None)
}

/// Extracts the live `(model, effort, mode)` directly from the rendered Terminal TUI screen text
/// right before `Terminal -> Chat` handoff, so changes made via `Shift+Tab`, `/effort`, or `/model`
/// carry over instantaneously even if no prompt has been sent yet!
pub fn parse_tui_screen_settings(agent: AgentKind, screen: &str) -> SessionSettings {
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return SessionSettings::default();
    }
    let tail_start = lines.len().saturating_sub(12);
    let tail = &lines[tail_start..];
    let mut out = SessionSettings::default();

    match agent {
        AgentKind::Antigravity => {
            // Bottom status line formats verified live on `agy 1.5.25`:
            // - `? for shortcuts                    plan · Gemini 4 Hydrogen · low`
            // - `? for shortcuts                    accept-edits · Gemini 4 Hydrogen · low`
            // - `? for shortcuts                    auto · Gemini 4 Neon · high`
            // - `? for shortcuts                    Gemini 4 Neon · medium` (default mode!)
            for line in tail.iter().rev() {
                if !line.contains('·') {
                    continue;
                }
                // Strip left-aligned footer hints (`? for shortcuts`, `3% ctx`, `ctrl+c again`, etc.)
                // separated from the right-aligned `[mode · ]Model · effort` block by 2+ spaces.
                let rhs = line.rsplit("  ").next().unwrap_or(line).trim();
                let rhs = rhs
                    .strip_prefix("? for shortcuts")
                    .map(str::trim)
                    .unwrap_or(rhs);
                let parts: Vec<&str> = rhs.split('·').map(str::trim).filter(|s| !s.is_empty()).collect();
                if parts.len() == 3
                    && let Some(eff) = parse_effort_token(parts[2])
                {
                    let mode_id = match parts[0].to_ascii_lowercase().as_str() {
                        "plan" => Some("plan"),
                        "auto" => Some("auto"),
                        "accept-edits" | "accept edits" => Some("accept-edits"),
                        "default" => Some("default"),
                        _ => None,
                    };
                    if let Some(md) = mode_id {
                        out.mode = Some(md.to_string());
                        if !parts[1].is_empty() {
                            out.model = Some(parts[1].to_string());
                        }
                        out.effort = Some(eff);
                        break;
                    }
                } else if parts.len() == 2
                    && let Some(eff) = parse_effort_token(parts[1])
                    && !parts[0].contains("shortcuts")
                    && !parts[0].starts_with('?')
                {
                    out.mode = Some("default".into());
                    out.model = Some(parts[0].to_string());
                    out.effort = Some(eff);
                    break;
                }
            }
            // Fallback cues from prompt placeholder (`Plan mode:`, `Accept-edits mode:`, `Auto mode:`)
            if out.mode.is_none() {
                for line in tail.iter().rev() {
                    let low = line.to_ascii_lowercase();
                    if low.contains("plan mode:") {
                        out.mode = Some("plan".into());
                        break;
                    } else if low.contains("accept-edits mode:") || low.contains("accept edits mode:") {
                        out.mode = Some("accept-edits".into());
                        break;
                    } else if low.contains("auto mode:") {
                        out.mode = Some("auto".into());
                        break;
                    }
                }
            }
            // Backup banner model line (`Gemini 4 Hydrogen (Low)`)
            if out.model.is_none() || out.effort.is_none() {
                for line in lines.iter().take(12) {
                    if (line.contains("Gemini") || line.contains("Claude") || line.contains("Orchestrator"))
                        && line.ends_with(')')
                    {
                        let (m, e) = split_agy_model_and_effort(line);
                        if out.model.is_none() {
                            out.model = m;
                        }
                        if out.effort.is_none() {
                            out.effort = e;
                        }
                        if out.model.is_some() && out.effort.is_some() {
                            break;
                        }
                    }
                }
            }
        }
        AgentKind::Claude => {
            // Verified live on Claude Code v2.1:
            // - `● high · /effort` / `◉ xhigh · /effort` / `○ low · /effort`
            // - `⏸ plan mode on` / `⏵⏵ accept edits on` / `⏵⏵ auto mode on` / `⏸ manual mode on`
            for line in tail.iter().rev() {
                let low = line.to_ascii_lowercase();
                if out.effort.is_none()
                    && let Some((before, _)) = low.split_once("· /effort")
                {
                    for tok in before.split_whitespace().rev() {
                        if let Some(eff) = parse_effort_token(tok) {
                            out.effort = Some(eff);
                            break;
                        }
                    }
                }
                if out.mode.is_none() {
                    if low.contains("plan mode") {
                        out.mode = Some("plan".into());
                    } else if low.contains("accept edits") {
                        out.mode = Some("acceptEdits".into());
                    } else if low.contains("bypass permissions") {
                        out.mode = Some("bypassPermissions".into());
                    } else if low.contains("auto mode") {
                        out.mode = Some("auto".into());
                    } else if low.contains("manual mode") {
                        out.mode = Some("default".into());
                    }
                }
            }
            // Claude hides the mode banner when in Default permission mode (unlike plan / accept edits / auto).
            if out.mode.is_none()
                && tail
                    .iter()
                    .any(|l| l.contains("· /effort") || l.contains("? for shortcuts"))
            {
                out.mode = Some("default".into());
            }
            // Mid-session `/model` confirmation in recent output (`Set model to sonnet`)
            for line in tail.iter().rev() {
                let low = line.to_ascii_lowercase();
                if let Some(idx) = low.find("set model to ") {
                    let m = line[idx + "set model to ".len()..]
                        .trim()
                        .trim_end_matches(['.', ')'])
                        .trim();
                    if !m.is_empty() {
                        out.model = Some(m.to_string());
                        break;
                    }
                }
            }
            // Optional header line: `Opus 5.5 with low effort · Claude Ultra`
            for line in lines.iter().take(12) {
                let low = line.to_ascii_lowercase();
                if low.contains("opus") || low.contains("sonnet") || low.contains("haiku") {
                    if out.model.is_none() {
                        if let Some((before_with, _)) = line.split_once(" with ") {
                            let m = before_with.trim();
                            if !m.is_empty() {
                                out.model = Some(m.to_string());
                            }
                        } else if let Some((before_dot, _)) = line.split_once('·') {
                            let m = before_dot.trim();
                            if !m.is_empty() {
                                out.model = Some(m.to_string());
                            }
                        }
                    }
                    if out.effort.is_none()
                        && let Some((_, after_with)) = low.split_once(" with ")
                        && let Some(first) = after_with.split_whitespace().next()
                    {
                        out.effort = parse_effort_token(first);
                    }
                }
            }
        }
        AgentKind::Codex => {
            // Verified live on Codex v0.172:
            // `GPT-6-Luna low · ~/Developments/RUST/ternarycode`
            for line in tail.iter().rev() {
                if let Some((before_dot, _)) = line.split_once('·') {
                    let head = before_dot.trim();
                    if let Some((model_part, last_word)) = head.rsplit_once(' ')
                        && let Some(eff) = parse_effort_token(last_word)
                    {
                        let m = model_part.trim();
                        if !m.is_empty() && !m.starts_with('?') && !m.starts_with('←') {
                            out.model = Some(m.to_string());
                            out.effort = Some(eff);
                            break;
                        }
                    }
                }
            }
            for line in tail.iter().rev() {
                let low = line.to_ascii_lowercase();
                if low.contains("full access") || low.contains("approval: never") {
                    out.mode = Some("never".into());
                    break;
                } else if low.contains("strict") || low.contains("untrusted") {
                    out.mode = Some("untrusted".into());
                    break;
                }
            }
        }
        AgentKind::OpenCode => {
            // Verified live on OpenCode v1.19:
            // `Build · Grok 4.6 XHigh juan` or `Plan · Claude Sonnet 4.6 anthropic`
            for line in tail.iter().rev() {
                let cleaned = line.trim_start_matches(['┃', '│', '▪', '■', '•', ' ']);
                if let Some((left, right)) = cleaned.split_once('·') {
                    let mode_tok = left.trim().to_ascii_lowercase();
                    if matches!(mode_tok.as_str(), "build" | "plan") {
                        out.mode = Some(mode_tok);
                        // Strip trailing cwd if present on the same line
                        let model_part = right.split("  ").next().unwrap_or(right).trim();
                        if !model_part.is_empty() {
                            out.model = Some(model_part.to_string());
                        }
                        break;
                    }
                }
            }
        }
        _ => {}
    }

    out
}

/// Extracts persisted `(model, effort, mode)` from the session's on-disk transcript / export
/// (and Antigravity's `settings.json` as fallback) so exact model IDs & approval policies stay
/// synchronized when switching `Terminal -> Chat` or resuming a past session.
pub fn extract_session_settings(
    agent: AgentKind,
    roots: &Roots,
    cwd: &Path,
    session_id: &str,
) -> SessionSettings {
    let mut out = SessionSettings::default();
    match agent {
        AgentKind::Antigravity => {
            if !session_id.is_empty() {
                let p = roots
                    .antigravity
                    .join("brain")
                    .join(session_id)
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");
                if p.is_file() {
                    let records = read_tail_jsonl(&p, 128 * 1024);
                    for rec in records.iter().rev() {
                        if let Some(m) = rec.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            let (base, eff) = split_agy_model_and_effort(m);
                            out.model = base;
                            out.effort = eff;
                            break;
                        }
                    }
                }
            }
            // Fallback to Antigravity's `settings.json` (`"model": "Gemini 4 Hydrogen (Low)"`)
            if out.model.is_none() || out.effort.is_none() {
                let cfg_p = roots.antigravity.join("settings.json");
                if let Ok(raw) = std::fs::read_to_string(cfg_p)
                    && let Ok(val) = serde_json::from_str::<Value>(&raw)
                    && let Some(m) = val.get("model").and_then(Value::as_str)
                {
                    let (base, eff) = split_agy_model_and_effort(m);
                    if out.model.is_none() {
                        out.model = base;
                    }
                    if out.effort.is_none() {
                        out.effort = eff;
                    }
                }
            }
        }
        AgentKind::Codex => {
            if let Some(path) = tc_agent::transcript::find(AgentKind::Codex, roots, cwd, session_id) {
                let records = read_tail_jsonl(&path, 128 * 1024);
                for rec in records.iter().rev() {
                    let rtype = rec.get("type").and_then(Value::as_str).unwrap_or("");
                    let payload = rec.get("payload").unwrap_or(&Value::Null);
                    let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
                    if out.effort.is_none()
                        && rtype == "response_item"
                        && ptype == "configuration_update"
                        && let Some(e) = payload
                            .get("reasoning")
                            .and_then(|r| r.get("effort"))
                            .and_then(Value::as_str)
                            .and_then(parse_effort_token)
                    {
                        out.effort = Some(e);
                    }
                    if rtype == "event_msg" && ptype == "thread_settings_applied" {
                        if let Some(ts) = payload.get("thread_settings") {
                            if out.model.is_none()
                                && let Some(m) = ts.get("model").and_then(Value::as_str).filter(|s| !s.is_empty())
                            {
                                out.model = Some(m.to_string());
                            }
                            if out.mode.is_none() {
                                if ts
                                    .get("collaboration_mode")
                                    .and_then(|c| c.get("mode"))
                                    .and_then(Value::as_str)
                                    == Some("plan")
                                {
                                    out.mode = Some("plan".into());
                                } else if let Some(ap) = ts.get("approval_policy").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                    out.mode = Some(ap.to_string());
                                }
                            }
                        }
                    } else if rtype == "turn_context" {
                        if out.mode.is_none() {
                            if payload
                                .get("collaboration_mode")
                                .and_then(|c| c.get("mode"))
                                .and_then(Value::as_str)
                                == Some("plan")
                            {
                                out.mode = Some("plan".into());
                            } else if let Some(ap) = payload.get("approval_policy").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                out.mode = Some(ap.to_string());
                            }
                        }
                        if out.model.is_none()
                            && let Some(m) = payload.get("model").and_then(Value::as_str).filter(|s| !s.is_empty())
                        {
                            out.model = Some(m.to_string());
                        }
                        if out.effort.is_none()
                            && let Some(e) = payload.get("effort").and_then(Value::as_str).and_then(parse_effort_token)
                        {
                            out.effort = Some(e);
                        }
                    }
                    if out.model.is_some() && out.effort.is_some() && out.mode.is_some() {
                        break;
                    }
                }
            }
        }
        AgentKind::Claude => {
            if let Some(path) = tc_agent::transcript::find(AgentKind::Claude, roots, cwd, session_id) {
                let records = read_tail_jsonl(&path, 128 * 1024);
                for rec in records.iter().rev() {
                    if out.mode.is_none()
                        && let Some(pm) = rec.get("permissionMode").and_then(Value::as_str).filter(|s| !s.is_empty())
                    {
                        out.mode = Some(pm.to_string());
                    }
                    if out.model.is_none()
                        && rec.get("type").and_then(Value::as_str) == Some("assistant")
                        && let Some(m) = rec
                            .get("message")
                            .and_then(|msg| msg.get("model"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    {
                        out.model = Some(m.to_string());
                    }
                    if out.model.is_some() && out.mode.is_some() {
                        break;
                    }
                }
            }
        }
        AgentKind::OpenCode if tc_agent::sessions::valid_session_id(session_id) => {
            let mut cmd = crate::transport::std_command("opencode", &["export", session_id], None);
            cmd.stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if let Ok(res) = cmd.output()
                && res.status.success()
            {
                let raw = String::from_utf8_lossy(&res.stdout);
                if let Some(start) = raw.find('{')
                    && let Ok(val) = serde_json::from_str::<Value>(&raw[start..])
                {
                    // Prefer the newest message's `info` (reflects mid-session switches),
                    // then fall back to top-level session `info`.
                    if let Some(msgs) = val.get("messages").and_then(Value::as_array) {
                        for msg in msgs.iter().rev() {
                            let Some(minfo) = msg.get("info") else { continue };
                            if out.mode.is_none()
                                && let Some(ag) = minfo
                                    .get("agent")
                                    .or_else(|| minfo.get("mode"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                            {
                                out.mode = Some(ag.to_string());
                            }
                            if out.model.is_none() {
                                let nested = minfo.get("model");
                                let pid = nested
                                    .and_then(|m| m.get("providerID"))
                                    .or_else(|| minfo.get("providerID"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let mid = nested
                                    .and_then(|m| m.get("modelID").or_else(|| m.get("id")))
                                    .or_else(|| minfo.get("modelID"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if !pid.is_empty() && !mid.is_empty() {
                                    out.model = Some(format!("{pid}/{mid}"));
                                } else if !mid.is_empty() {
                                    out.model = Some(mid.to_string());
                                }
                            }
                            if out.effort.is_none()
                                && let Some(v) = minfo
                                    .get("variant")
                                    .or_else(|| minfo.get("model").and_then(|m| m.get("variant")))
                                    .and_then(Value::as_str)
                                    .and_then(parse_effort_token)
                            {
                                out.effort = Some(v);
                            }
                            if out.mode.is_some() && out.model.is_some() {
                                break;
                            }
                        }
                    }
                    if let Some(info) = val.get("info") {
                        if out.mode.is_none()
                            && let Some(ag) = info.get("agent").and_then(Value::as_str).filter(|s| !s.is_empty())
                        {
                            out.mode = Some(ag.to_string());
                        }
                        if out.model.is_none()
                            && let Some(m) = info.get("model")
                        {
                            let pid = m.get("providerID").and_then(Value::as_str).unwrap_or("");
                            let mid = m.get("id").or_else(|| m.get("modelID")).and_then(Value::as_str).unwrap_or("");
                            if !pid.is_empty() && !mid.is_empty() {
                                out.model = Some(format!("{pid}/{mid}"));
                            } else if !mid.is_empty() {
                                out.model = Some(mid.to_string());
                            }
                            if out.effort.is_none()
                                && let Some(v) = m.get("variant").and_then(Value::as_str).and_then(parse_effort_token)
                            {
                                out.effort = Some(v);
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod transcript_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn images_survive_large_records_repeated_prompts_and_mirrored_events() {
        use std::io::Write;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        let event = json!({"type":"event_msg","payload":{"type":"user_message","message":"same"}});
        let message = |path: &str, text: &str| json!({"type":"response_item","payload":{
            "type":"message","role":"user","content":[
                {"type":"input_text","text":format!("<image name=[Image #1] path=\"{path}\">")},
                {"type":"input_image","image_url":format!("data:image/png;base64,{}", "a".repeat(1300000))},
                {"type":"input_text","text":"</image>"},{"type":"input_text","text":text}]}});
        writeln!(f,"{event}\n{}\n{}\n{event}\n{}",message("one space.png","same"),message("two.png","same"),message("three.png","")).unwrap();
        writeln!(f,"{}",json!({"type":"response_item","payload":{"type":"function_call_output","output":"x".repeat(1500000)}})).unwrap();
        let records = history_records(f.path(), AgentKind::Codex, false);
        let items = codex_history(&records, None, |path, data| {
            assert_eq!(data.len(),1300000);
            Some(ChatAttachment::from_path(path?.to_owned()))
        });
        assert_eq!(items.len(),3);
        for (item,(file,body)) in items.iter().zip([("one space.png","same"),("two.png","same"),("three.png","")]) {
            assert!(matches!(item,ChatItem::User { text, attachments, .. }
                if text == body && attachments.len() == 1 && attachments[0].display_name == file));
        }
    }

    #[test]
    fn text_alone_cannot_turn_a_path_into_an_attachment() {
        let literal = "<image name=[Image #1] path=\"/private/a.png\">\n</image>";
        let (body, attachments) = codex_prompt(&json!([{"type":"input_text","text":literal}]), |_,_| panic!());
        assert_eq!(body,literal);
        assert!(attachments.is_empty());
    }

    #[test]
    fn claude_replays_multiple_blocks_as_one_prompt() {
        let record = json!({"type":"user","message":{"content":[
            {"type":"image","source":{"type":"base64","data":"first"}},
            {"type":"image","source":{"type":"base64","data":"second"}},
            {"type":"text","text":"compare"}]}});
        let items = parse_claude_records(&[record], |_, data| Some(ChatAttachment::from_path(data.into())));
        assert!(matches!(items.as_slice(), [ChatItem::User { text, attachments, .. }]
            if text == "compare" && attachments[0].display_name == "first" && attachments[1].display_name == "second"));
    }

    #[test]
    fn recover_only_confirmed_launches_and_their_latest_report() {
        let user = |message: &str| json!({"type":"event_msg","payload":{"type":"user_message","message":message}});
        let tool = |server: &str, tool: &str, result: Value| json!({"type":"event_msg","payload":{
            "type":"item_completed","item":{"type":"McpToolCall","status":"completed","server":server,
                "tool":tool,"result":{"content":[{"type":"text","text":result.to_string()}]}}}});
        let launch = json!({"created":[7],"workers":[{"id":6,"title":"Other"},{"id":7,"title":"Review"}]});
        let records = [
            user("First"), tool("other","agent_spawn",launch.clone()), user("Review this"),
            user("Continue the interrupted task"), tool("ternarycode","agent_spawn",launch),
            user("Later"), tool("ternarycode","agent_status",json!({"workers":[{"id":7,"state":"done","report":"OK"}]})),
            tool("ternarycode","agent_status",json!({"workers":[{"id":7,"state":"ready"}]})),
        ];
        let mut tasks = vec![];
        let items = codex_history(&records, Some(&mut tasks), no_images);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, 7);
        assert_eq!(tasks[0].report.as_deref(), Some("OK"));
        assert!(matches!(&items[1],ChatItem::User {id, text, ..} if *id == tasks[0].prompt_id && text == "Review this"));
    }

    #[test]
    fn parses_real_agy_transcript_records() {
        let recs = vec![
            json!({"type": "USER_INPUT", "content": "<USER_REQUEST>\nhai\n</USER_REQUEST>\n<ADDITIONAL_METADATA>meta</ADDITIONAL_METADATA>"}),
            json!({"type": "PLANNER_RESPONSE", "content": "Hai! Ada yang bisa saya bantu?"}),
        ];
        let items = parse_agy_records(&recs);
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], ChatItem::User { text, .. } if text == "hai"));
        assert!(matches!(&items[1], ChatItem::Assistant { text, .. } if text == "Hai! Ada yang bisa saya bantu?"));
    }

    #[test]
    fn parses_real_opencode_export_and_session_list() {
        let exported = json!({
            "messages": [
                {
                    "info": {"role": "user"},
                    "parts": [
                        {"type": "text", "text": "Note: synthetic file context", "synthetic": true},
                        {"type": "text", "text": "halo opencode"}
                    ]
                },
                {
                    "info": {"role": "assistant"},
                    "parts": [
                        {"type": "reasoning", "text": "User said hello", "time": {"start": 1000, "end": 2350}},
                        {"type": "tool", "callID": "c1", "tool": "bash", "state": {"status": "completed", "title": "List files", "input": {"command": "ls -la"}, "output": "Cargo.toml"}},
                        {"type": "text", "text": "Halo! Ada yang bisa dibantu?"}
                    ]
                }
            ]
        });
        let items = parse_opencode_export_json(&exported);
        assert_eq!(items.len(), 4);
        assert!(matches!(&items[0], ChatItem::User { text, .. } if text == "halo opencode"));
        assert!(matches!(&items[1], ChatItem::Thinking { duration_ms: Some(1350), .. }));
        assert!(matches!(&items[2], ChatItem::ToolCall { target, output, .. } if target == "ls -la" && output == "Cargo.toml"));
        assert!(matches!(&items[3], ChatItem::Assistant { text, .. } if text == "Halo! Ada yang bisa dibantu?"));

        let list_json = json!([
            {"id": "ses_a", "title": "Fix bug", "updated": 1700000000000u64, "directory": "/tmp/proj"},
            {"id": "ses_b", "title": "Other", "updated": 1700000000000u64, "directory": "/tmp/other"}
        ]);
        let sessions = parse_opencode_sessions_json(&list_json, Path::new("/tmp/proj"), 10);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "ses_a");
    }

    #[test]
    fn codex_hydration_filters_environment_context_and_deduplicates_turns() {
        let recs = vec![
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context><cwd>/tmp</cwd></environment_context>"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Reply ALPHA"}]}}),
            json!({"type": "event_msg", "payload": {"type": "user_message", "message": "Reply ALPHA"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "ALPHA"}]}}),
            json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "ALPHA"}}),
        ];
        let items = codex_history(&recs, None, no_images);
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], ChatItem::User { text, .. } if text == "Reply ALPHA"));
        assert!(matches!(&items[1], ChatItem::Assistant { text, .. } if text == "ALPHA"));
    }

    #[test]
    fn parses_live_tui_screen_settings_for_all_four_agents() {
        // Antigravity: plan + low + Gemini 4 Hydrogen
        let agy_plan = "\
> Plan mode: research & plan only (shift+tab to cycle)
────────────────────────────────────────────────────────
? for shortcuts          plan · Gemini 4 Hydrogen · low";
        let s = parse_tui_screen_settings(AgentKind::Antigravity, agy_plan);
        assert_eq!(s.mode.as_deref(), Some("plan"));
        assert_eq!(s.model.as_deref(), Some("Gemini 4 Hydrogen"));
        assert_eq!(s.effort.as_deref(), Some("low"));

        // Antigravity: default mode with left-aligned context meter on same row
        let agy_def = "3% · 12k tokens           Gemini 4 Neon · medium";
        let s = parse_tui_screen_settings(AgentKind::Antigravity, agy_def);
        assert_eq!(s.mode.as_deref(), Some("default"));
        assert_eq!(s.model.as_deref(), Some("Gemini 4 Neon"));
        assert_eq!(s.effort.as_deref(), Some("medium"));

        // Claude Code: plan mode + low effort + Opus 5.5
        let claude_tui = "\
Claude Code v2.1.337
Opus 5.5 with low effort · Claude Ultra
○ low · /effort
────────────────────────────────────────
⏸ plan mode on (shift+tab to cycle)";
        let s = parse_tui_screen_settings(AgentKind::Claude, claude_tui);
        assert_eq!(s.model.as_deref(), Some("Opus 5.5"));
        assert_eq!(s.effort.as_deref(), Some("low"));
        assert_eq!(s.mode.as_deref(), Some("plan"));

        // Codex: GPT-6-Luna low
        let codex_tui = "\
› Ask Codex to do anything
GPT-6-Luna low · ~/Developments/RUST/ternarycode
← for agents · ? for shortcuts";
        let s = parse_tui_screen_settings(AgentKind::Codex, codex_tui);
        assert_eq!(s.model.as_deref(), Some("GPT-6-Luna"));
        assert_eq!(s.effort.as_deref(), Some("low"));

        // OpenCode: Plan · Grok 4.6 XHigh juan
        let oc_tui = "\
┃ Plan · Grok 4.6 XHigh juan       ~/Developments/RUST/ternarycode:main
/Users/developer/Developments/RUST/ternarycode  tab agents";
        let s = parse_tui_screen_settings(AgentKind::OpenCode, oc_tui);
        assert_eq!(s.mode.as_deref(), Some("plan"));
        assert_eq!(s.model.as_deref(), Some("Grok 4.6 XHigh juan"));
    }
}
