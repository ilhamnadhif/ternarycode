//! Session-local presentation data. Provider logs own message bodies. Never
//! serialize a driver, a live approval or an instruction to resume a turn.
use super::*;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) fn image(hint: Option<&Path>, data: &str) -> Option<ChatAttachment> {
    recover_image(&crate::paths::data_dir().join("chat-attachments"), hint, data)
}

// Only trust the bytes actually embedded by the provider. Never follow a path
// supplied by a chat message to a project file, URL, or arbitrary local file.
fn recover_image(dir: &Path, hint: Option<&Path>, data: &str) -> Option<ChatAttachment> {
    if data.len() > 22 * 1024 * 1024 { return None; }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    if bytes.len() > 16 * 1024 * 1024 { return None; }
    let format = image::guess_format(&bytes).ok()?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::WebP => "webp",
        _ => return None,
    };
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
        .into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > 64_000_000 { return None; }
    let matches = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64)
        && std::fs::read(p).is_ok_and(|b| b == bytes);
    if let Some(path) = hint.filter(|p| p.parent() == Some(dir) && matches(p)) {
        return Some(ChatAttachment::from_path(path.to_owned()));
    }
    let path = dir.join(format!("history-{}.{ext}", digest(&bytes)));
    if !matches(&path) {
        crate::paths::ensure_private_dir(dir).ok()?;
        if path.is_symlink() { return None; }
        crate::paths::write_private(&path, &bytes).ok()?;
    }
    let mut file = ChatAttachment::from_path(path);
    if let Some(name) = hint.and_then(Path::file_name).and_then(|s| s.to_str()) {
        file.display_name = name.to_owned();
    }
    Some(file)
}

#[derive(Clone, Serialize, Deserialize)]
struct File(PathBuf, String);

fn files(atts: &[ChatAttachment]) -> Vec<File> {
    atts.iter().map(|a| File(a.path.clone(), a.display_name.clone())).collect()
}

fn attachments(files: Vec<File>) -> Vec<ChatAttachment> {
    files.into_iter().map(|File(path, name)| {
        let mut file = ChatAttachment::from_path(path);
        file.display_name = name;
        file
    }).collect()
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Resume {
    draft_files: Vec<File>,
    queue: Vec<(String, Vec<File>)>,
    collapsed: bool,
    editing: Option<(usize, String)>,
    // None denotes a legacy text-only editor. Some([]) is an explicit removal.
    editing_files: Option<Vec<File>>,
    usage: ContextUsage,
    cumulative: bool,
    plan: Vec<PlanStep>,
    proposal: Option<String>,
    explanation: Option<String>,
    plan_collapsed: bool,
    plan_dismissed: bool,
    rows: Vec<Row>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Row {
    key: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    files: Vec<File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sent: Option<String>,
    steer: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    question: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metrics: Option<TurnMetrics>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    activity: Vec<Activity>,
}

// Retain the collapsed activity summary, not command output, diffs or reasoning.
#[derive(Clone, Serialize, Deserialize)]
enum Activity {
    Tool(tc_chat::ToolKind, String, String, ToolStatus, usize, usize, Option<u64>),
    Trace(bool, String, String),
}

fn digest(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

fn key(user: bool, text: &str) -> String {
    format!("{}{}", if user { 'u' } else { 'a' }, digest(text.trim().as_bytes()))
}

fn visible(text: &str) -> &str {
    let text = text.trim();
    let text = if text.starts_with("<conversation_handoff ") {
        text.split_once("</conversation_handoff>").map_or(text, |(_, body)| body.trim())
    } else { text };
    if text == tc_chat::transcript::LIMIT_RETRY_PROMPT { tc_chat::transcript::LIMIT_RETRY_LABEL } else { text }
}

// Match provider-generated file references only against files we actually
// attached. Plain text that looks like a path must never become a file chip.
fn prompt_row<'a>(rows: &mut HashMap<String, Vec<Row>>, text: &'a str) -> (&'a str, Option<Row>) {
    if let Some(row) = rows.get_mut(&key(true, text)).and_then(Vec::pop) {
        return (text, Some(row));
    }
    let (body, refs, only_files) = if let Some((body, refs)) = text.rsplit_once("\n\nAttached files:\n") {
        (body, refs, false)
    } else if text.starts_with('@') {
        ("", text, true)
    } else { return (text, None) };
    if let Some(entries) = rows.get_mut(&key(true, body))
        && let Some(row) = entries.last()
    {
        let paths = row.files.iter().filter(|f| !tc_chat::detect_mime_type(&f.0).1)
            .map(|f| f.0.display().to_string()).collect::<Vec<_>>();
        let expected = if only_files { format!("@{}", paths.join(" @")) } else { format!("- {}", paths.join("\n- ")) };
        if !paths.is_empty() && expected == refs {
            return (body, entries.pop());
        }
    }
    (text, None)
}

impl ChatSession {
    pub(crate) fn save_input(&self, secrets: &[String]) -> Option<Value> {
        let mut draft_files = files(self.queue_edit.as_ref().map_or(&self.attachments, |(_, q)| &q.attachments));
        if let Some(prompt) = self.unconfirmed_composer() {
            draft_files.extend(files(&prompt.attachments));
        }
        if draft_files.is_empty() && self.queued_prompts.is_empty() && self.items.is_empty()
            && self.restored_rows.is_empty() && !self.context_usage.has_data() && self.plan.is_empty()
            && self.proposed_plan.is_none() { return None; }
        let redact = |s: &str| crate::profiles::redact_secrets(s, secrets);
        let mut plan = self.plan.clone();
        for step in &mut plan { step.label = redact(&step.label); }
        serde_json::to_value(Resume {
            draft_files,
            queue: self.queued_prompts.iter().map(|q| (q.text.clone(), files(&q.attachments))).collect(),
            collapsed: self.queue_collapsed,
            editing: self.queue_edit.as_ref().map(|(i, _)| (*i, self.composer_text.clone())),
            editing_files: self.queue_edit.as_ref().map(|_| files(&self.attachments)),
            usage: self.context_usage.clone(),
            cumulative: self.sdk_reports_session_totals,
            plan,
            proposal: self.proposed_plan.as_deref().map(redact),
            explanation: self.plan_explanation.as_deref().map(redact),
            plan_collapsed: self.plan_collapsed,
            plan_dismissed: self.plan_dismissed,
            rows: self.display_rows(secrets),
        }).ok()
    }

    pub(super) fn restore_input(&mut self, value: &Value) {
        let Ok(saved) = serde_json::from_value::<Resume>(value.clone()) else { return };
        self.attachments = attachments(saved.draft_files);
        self.queued_prompts = saved.queue.into_iter().map(|(text, f)| QueuedPrompt { text, attachments: attachments(f) }).collect();
        self.queue_mode = if self.queued_prompts.is_empty() { QueueMode::Automatic } else { QueueMode::NeedsResume };
        self.queue_collapsed = saved.collapsed;
        if let Some((index, text)) = saved.editing && self.begin_queue_edit(index) {
            self.composer_text = text;
            if let Some(f) = saved.editing_files { self.attachments = attachments(f); }
        }
        self.context_usage = saved.usage;
        self.sdk_reports_session_totals = saved.cumulative;
        self.plan = saved.plan;
        for step in &mut self.plan {
            if step.status == PlanStepStatus::InProgress { step.status = PlanStepStatus::Pending; }
        }
        self.proposed_plan = saved.proposal;
        self.plan_explanation = saved.explanation;
        self.plan_collapsed = saved.plan_collapsed;
        self.plan_dismissed = saved.plan_dismissed;
        self.restored_rows = saved.rows;
    }

    fn display_rows(&self, secrets: &[String]) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        let clip = |s: &str| crate::profiles::redact_secrets(&s[..s.floor_char_boundary(256)], secrets);
        let start = self.items.len().saturating_sub(240);
        for item in &self.items[start..] {
            match item {
                ChatItem::User { id, text, attachments } => rows.push(Row {
                    key: key(true, visible(text)), files: files(attachments),
                    sent: self.sent_at.get(id).cloned(), ..Default::default()
                }),
                ChatItem::Steer { text, attachments, question, .. } => rows.push(Row {
                    key: key(true, visible(text)), files: files(attachments), steer: true,
                    question: question.as_deref().map(|q| crate::profiles::redact_secrets(q, secrets)),
                    ..Default::default()
                }),
                ChatItem::Assistant { text, metrics, .. } => rows.push(Row {
                    key: key(false, text), metrics: metrics.clone(), ..Default::default()
                }),
                ChatItem::ToolCall { kind, title, target, status, lines_added, lines_removed, duration_ms, .. }
                    if *status != ToolStatus::Running && !rows.is_empty() => {
                    rows.last_mut().unwrap().activity.push(Activity::Tool(*kind, clip(title), clip(target),
                        *status, *lines_added, *lines_removed, *duration_ms));
                }
                ChatItem::ResolvedTrace { ok, label, detail, .. } if !rows.is_empty() => {
                    rows.last_mut().unwrap().activity.push(Activity::Trace(*ok, clip(label), clip(detail)));
                }
                _ => {}
            }
        }
        if !self.restored_rows.is_empty() {
            let mut previous = self.restored_rows.clone();
            previous.extend(rows);
            previous.drain(..previous.len().saturating_sub(240));
            return previous;
        }
        rows
    }

    pub(super) fn install_history(&mut self, mut items: Vec<ChatItem>) {
        // A local driver can accept the first new prompt before the background
        // disk read finishes. Keep that entire live suffix, including streaming
        // tool output. A terminal handoff instead owns an authoritative replay.
        let live = if self.needs_rehydrate && !self.handoff_syncing && self.loading_history.is_some() {
            self.items.iter().position(|item| matches!(item, ChatItem::User { .. }))
        } else { None };
        if let Some(start) = live {
            let ChatItem::User { text, .. } = &self.items[start] else { unreachable!() };
            if let Some(index) = items.iter().rposition(|it| matches!(it, ChatItem::User { text: t, .. } if visible(t) == text))
                && !items[index+1..].iter().any(|it| matches!(it, ChatItem::User { .. } | ChatItem::Assistant { .. }))
            {
                items.truncate(index);
            }
        }
        // Pair repeated prompts from the newest end because logs may contain only a tail.
        let mut rows = HashMap::<String, Vec<Row>>::new();
        let saved = if live.is_some() { self.restored_rows.clone() } else { self.display_rows(&[]) };
        for row in saved {
            rows.entry(row.key.clone()).or_default().push(row);
        }
        let mut stamps = Vec::new();
        let mut additions = Vec::new();
        let mut has_tools = false;
        for (index, item) in items.iter_mut().enumerate().rev() {
            let row = match item {
                ChatItem::User { id, text, attachments: current } => {
                    let (prompt, row) = prompt_row(&mut rows, visible(text));
                    *text = prompt.to_owned();
                    if let Some(saved) = row.as_ref() {
                        if !saved.files.is_empty() {
                            let mut embedded = current.iter().filter(|a| a.is_image);
                            let mut restored = attachments(saved.files.clone());
                            for file in &mut restored {
                                if file.is_image && let Some(copy) = embedded.next() && !file.path.is_file() {
                                    file.path.clone_from(&copy.path);
                                }
                            }
                            *current = restored;
                        }
                        if saved.steer {
                            *item = ChatItem::Steer {
                                id: *id, text: std::mem::take(text), attachments: std::mem::take(current),
                                question: saved.question.clone(),
                            };
                        }
                    }
                    if matches!(item, ChatItem::User { .. }) { stamps.push(row.as_ref().and_then(|r| r.sent.clone())); }
                    row
                }
                ChatItem::Assistant { text, metrics, .. } => {
                    let row = rows.get_mut(&key(false, text)).and_then(Vec::pop);
                    if let Some(m) = row.as_ref().and_then(|r| r.metrics.as_ref()) { *metrics = Some(m.clone()); }
                    row
                }
                ChatItem::ToolCall { .. } => { has_tools = true; continue; }
                _ => continue,
            };
            if let Some(row) = row {
                for act in row.activity.into_iter().rev() {
                    let extra = match act {
                        Activity::Tool(kind, title, target, status, lines_added, lines_removed, duration_ms) if !has_tools =>
                            ChatItem::ToolCall { id: 0, call_id: format!("history-{}", additions.len()), kind, title, target,
                                status, lines_added, lines_removed, duration_ms, input_preview: None, output: String::new(), diff: None },
                        Activity::Trace(ok, label, detail) => ChatItem::ResolvedTrace { id: 0, ok, label, detail },
                        _ => continue,
                    };
                    additions.push((index+1, extra));
                }
            }
            has_tools = false;
        }
        for (at, extra) in additions { items.insert(at, extra); }
        if let Some(start) = live {
            let suffix = self.items.split_off(start);
            for item in &suffix {
                if let ChatItem::User { id, .. } = item { stamps.insert(0, self.sent_at.get(id).cloned()); }
            }
            items.extend(suffix);
        }
        // Replayed transcripts have their own item IDs and a single provider.
        if !items.is_empty() { self.provider_spans.clear(); }
        self.items = self.agents.replay(&self.items, items);
        self.restored_rows.clear();
        self.sent_at.clear();
        self.prompt_history.clear();
        for item in &self.items {
            if let ChatItem::User { id, text, .. } = item {
                if let Some(Some(time)) = stamps.pop() { self.sent_at.insert(*id, time); }
                if !text.is_empty() && self.prompt_history.last() != Some(text) { self.prompt_history.push(text.clone()); }
            }
        }
        self.prompt_history.drain(..self.prompt_history.len().saturating_sub(80));
        self.row_heights.clear();
        self.search_cache = None;
        self.has_turns = true;
        self.needs_rehydrate = false;
        self.next_item_id = self.next_item_id.max(self.items.len() as u64 + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str) -> ChatItem {
        ChatItem::User { id: 42, text: text.into(), attachments: vec![] }
    }

    fn reopen(chat: &ChatSession) -> ChatSession {
        let mut saved = chat.to_save();
        saved.resume = chat.save_input(&["private-token".into()]);
        let bytes = serde_json::to_vec(&saved).unwrap();
        let data = serde_json::from_slice(&bytes).unwrap();
        ChatSession::new(chat.agent, Some(&data), None)
    }

    #[test]
    fn repeated_prompts_restore_in_order_and_keep_steering_separate() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, Some("session".into()));
        for path in ["one.png", "two.png"] {
            chat.push_user_with_attachments("same".into(), vec![ChatAttachment::from_path(path.into())]);
        }
        chat.items.push(ChatItem::Steer { id: 3, text: "follow up".into(), attachments: vec![], question: None });
        chat.items.push(ChatItem::Assistant { id: 4, text: "answer".into(), done: true,
            metrics: Some(TurnMetrics { duration_ms: Some(999), total_tokens: 42, ..Default::default() }) });
        chat.context_usage.used_tokens = 123;
        chat.push_trace(true, "Approved".into(), "private-token".into());
        let mut restored = reopen(&reopen(&chat));
        assert_eq!(restored.context_usage.used_tokens, 123);
        restored.install_history(vec![prompt("same"), prompt("same"), prompt("follow up"),
            ChatItem::Assistant { id: 2, text: "answer".into(), done: true, metrics: None }]);
        assert_eq!(restored.sent_at.len(), 2);
        assert!(matches!(&restored.items[0], ChatItem::User { attachments, .. } if attachments[0].display_name == "one.png"));
        assert!(matches!(&restored.items[1], ChatItem::User { attachments, .. } if attachments[0].display_name == "two.png"));
        assert!(matches!(&restored.items[2], ChatItem::Steer { .. }));
        assert!(matches!(&restored.items[3], ChatItem::Assistant { metrics: Some(m), .. } if m.duration_ms == Some(999)));
        assert!(matches!(&restored.items[4], ChatItem::ResolvedTrace { detail, .. } if !detail.contains("private-token")));
        assert_eq!(restored.prompt_history, ["same"]);
    }

    #[test]
    fn steering_restores_reply_context_and_files_without_creating_a_turn() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, Some("thread".into()));
        chat.push_user("first".into());
        chat.items.push(ChatItem::Steer {
            id: 2, text: "Blue".into(), attachments: vec![], question: Some(format!("Which private-token?\n{} End?", "word ".repeat(85))),
        });
        chat.items.push(ChatItem::Steer {
            id: 3, text: "Review".into(), attachments: vec![ChatAttachment::from_path("notes.txt".into())],
            question: None,
        });
        let mut restored = reopen(&chat);
        restored.install_history(vec![prompt("first"), prompt("Blue"), prompt("Review\n\nAttached files:\n- notes.txt")]);
        assert!(matches!(&restored.items[1], ChatItem::Steer { question: Some(q), text, .. }
            if text == "Blue" && q.starts_with("Which") && q.ends_with(" End?") && q.contains('\n') && !q.contains("private-token")));
        assert!(matches!(&restored.items[2], ChatItem::Steer { attachments, text, question: None, .. }
            if text == "Review" && attachments[0].display_name == "notes.txt"));
        assert_eq!(restored.prompt_history, ["first"]);
    }

    #[test]
    fn file_only_and_mixed_prompts_restore_without_transport_text() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, Some("one".into()));
        for text in ["", "read this"] {
            chat.push_user_with_attachments(text.into(), vec![ChatAttachment::from_path("a b.pdf".into())]);
        }
        let mut restored = reopen(&chat);
        restored.install_history(vec![prompt("@a b.pdf"), prompt("read this\n\nAttached files:\n- a b.pdf"), prompt("@unrelated")]);
        assert!(matches!(&restored.items[0], ChatItem::User { text, attachments, .. } if text.is_empty() && attachments.len()==1));
        assert!(matches!(&restored.items[1], ChatItem::User { text, attachments, .. } if text=="read this" && attachments.len()==1));
        assert!(matches!(&restored.items[2], ChatItem::User { text, attachments, .. } if text=="@unrelated" && attachments.is_empty()));
    }

    #[test]
    fn unconfirmed_steer_restores_text_and_files_on_restart_or_rejection() {
        let mut chat = ChatSession::new(AgentKind::Codex, None, None);
        chat.composer_text = "new".into();
        chat.attachments.push(ChatAttachment::from_path("new.png".into()));
        chat.pending_steer = Some(PendingSteer::Composer(QueuedPrompt {
            text: "pending".into(), attachments: vec![ChatAttachment::from_path("pending.png".into())],
        }));
        let restored = reopen(&chat);
        assert!(restored.pending_steer.is_none() && restored.queued_prompts.is_empty());
        assert_eq!(restored.composer_text, "new\npending");
        assert_eq!(restored.attachments.len(), 2);
        assert_eq!(restored.attachments[1].display_name, "pending.png");
        chat.finish_steer(false);
        assert_eq!(chat.attachments, restored.attachments);
        assert_eq!(chat.composer_text, restored.composer_text);
    }

    #[test]
    fn rich_queue_edit_keeps_the_parked_draft_and_original_fifo_across_restart() {
        let make = |text: &str, file: &str| QueuedPrompt { text: text.into(),
            attachments: vec![ChatAttachment::from_path(file.into())] };
        for save in [false,true] {
            let mut chat = ChatSession::new(AgentKind::Codex,None,Some("session".into()));
            let draft = make("draft","draft.png");
            chat.composer_text = draft.text.clone();
            chat.attachments = draft.attachments.clone();
            chat.queued_prompts.extend([make("a","a.png"),make("b","b.png")]);
            assert!(chat.begin_queue_edit(1));
            assert!(!chat.begin_queue_edit(0));
            chat.composer_text.clear();
            chat.attachments.clear();
            assert!(!chat.finish_queue_edit(true));
            let mut chat = reopen(&chat);
            assert!(chat.attachments.is_empty());
            let edit = make("pagi\n你好","c.png");
            chat.composer_text = edit.text.clone();
            chat.attachments = edit.attachments.clone();
            let mut chat = reopen(&chat);
            assert_eq!(chat.composer_text,edit.text);
            assert_eq!(chat.attachments,edit.attachments);
            assert_eq!(chat.queued_prompts[1],make("b","b.png"));
            assert!(chat.finish_queue_edit(save));
            assert_eq!(chat.composer_text,draft.text);
            assert_eq!(chat.attachments,draft.attachments);
            assert_eq!(chat.queued_prompts[0],make("a","a.png"));
            assert_eq!(chat.queued_prompts[1],if save { edit } else { make("b","b.png") });
            assert!(!chat.can_advance_queue());
        }
    }

    #[test]
    fn legacy_edit_inherits_attachments_and_allows_image_only_save() {
        let mut chat = ChatSession::new(AgentKind::Codex,None,Some("session".into()));
        chat.queued_prompts.push_back(QueuedPrompt { text: "old".into(),
            attachments: vec![ChatAttachment::from_path("one.png".into())] });
        let mut resume = chat.save_input(&[]).unwrap();
        resume.as_object_mut().unwrap().remove("editing_files");
        resume["editing"] = serde_json::json!([0,""]);
        chat.restore_input(&resume);
        assert!(chat.finish_queue_edit(true));
        assert!(chat.queued_prompts[0].text.is_empty());
        assert_eq!(chat.queued_prompts[0].attachments[0].display_name,"one.png");
    }

    #[test]
    fn pending_input_never_auto_sends_or_crosses_sessions() {
        let mut chat = ChatSession::new(AgentKind::Claude, None, Some("one".into()));
        chat.attachments.push(ChatAttachment::from_path("draft.png".into()));
        chat.queued_prompts.push_back(QueuedPrompt { text: "later".into(), attachments: chat.attachments.clone() });
        assert!(chat.begin_queue_edit(0));
        chat.composer_text = "changed".into();
        chat.queue_collapsed = true;
        let new = reopen(&chat);
        assert!(new.queue_mode == QueueMode::NeedsResume && new.queue_collapsed && new.driver.is_none());
        assert_eq!(new.queue_edit, chat.queue_edit);
        assert_eq!(new.attachments, chat.attachments);
        assert_eq!(new.queued_prompts[0].attachments, chat.attachments);
        let mut saved = chat.to_save();
        saved.resume = chat.save_input(&[]);
        let other = ChatSession::new(AgentKind::Claude, Some(&saved), Some("other".into()));
        assert!(other.queued_prompts.is_empty() && other.attachments.is_empty());
    }

    #[test]
    fn hydration_does_not_discard_a_new_streaming_turn() {
        for logged in [true, false] {
            let mut chat = ChatSession::new(AgentKind::Codex, None, Some("session".into()));
            chat.needs_rehydrate = true;
            chat.loading_history = chat.session_id.clone();
            chat.push_user("new".into());
            chat.items.push(ChatItem::Assistant { id: 2, text: "still streaming".into(), done: false, metrics: None });
            let mut items = vec![prompt("old")];
            if logged { items.push(prompt("new")); }
            chat.install_history(items);
            assert_eq!(chat.prompt_history, ["old", "new"]);
            assert_eq!(chat.items.len(), 3);
            assert!(matches!(chat.items.last(), Some(ChatItem::Assistant { done:false, .. })));
            assert!(chat.sent_at.contains_key(&2));
        }
    }

    #[test]
    fn restore_only_recovers_embedded_pixels_and_never_overwrites_the_original() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("chat-attachments");
        let original = dir.join("clipboard-1.png");
        let bytes = include_bytes!("../../assets/icon_256.png");
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let first = recover_image(&dir, Some(&original), &data).unwrap();
        assert_ne!(first.path, original);
        assert_eq!(std::fs::read(&first.path).unwrap(), bytes);
        std::fs::write(&original, b"different").unwrap();
        assert_eq!(recover_image(&dir, Some(&original), &data).unwrap(), first);
        assert_eq!(std::fs::read(&original).unwrap(), b"different");
        std::fs::write(&original, bytes).unwrap();
        assert_eq!(recover_image(&dir, Some(&original), &data).unwrap().path, original);
        assert!(recover_image(&dir, Some(&original), "invalid").is_none());
        assert!(recover_image(&dir, None, "YWJj").is_none());
    }
}
