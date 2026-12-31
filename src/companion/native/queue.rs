//! Queue actions are independent of the composer. Compare the exact row seen by
//! the phone on the UI thread before changing it, including on slow uploads.
use super::*;
use tc_chat::ChatAttachment;

#[derive(Clone, Debug, serde::Deserialize)]
pub struct QueueRequest {
    pub pane: PaneId,
    thread: String,
    operation: String,
    #[serde(default)]
    index: usize,
    #[serde(default)]
    key: String,
    #[serde(default)]
    turn: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    keep: Vec<usize>,
}

pub(super) fn turn_key(chat: &ChatSession) -> String {
    handle((thread_id(chat), chat.turn_started_at))
}

fn editable(q: &crate::chat::QueuedPrompt, secrets: &[String]) -> bool {
    q.attachments.len() <= 8 && shareable(&q.text, secrets)
}

fn file_info(q: &crate::chat::QueuedPrompt, secrets: &[String], key: &str) -> Vec<Value> {
    q.attachments.iter().take(8).enumerate().map(|(i, f)| json!({
        "name":clipped(&f.display_name, 180, secrets),
        "image":f.is_image.then(|| handle((key, i, &f.path))),
        "upload":(!f.is_image && crate::companion::files::uploaded(&f.path, &f.display_name))
            .then(|| handle((key, i, &f.path))),
    })).collect()
}

pub(super) fn page(chat: &ChatSession, secrets: &[String], start: usize) -> Vec<Value> {
    let unlocked = chat.queue_edit.is_none() && chat.steering_row().is_none();
    chat.queued_prompts.iter().enumerate().skip(start).take(10).map(|(i, q)| {
        let key = queue_key(chat, i).unwrap();
        json!({
            "index":i, "key":key, "text":clipped(&q.text, 256, secrets),
            "files":file_info(q, secrets, &key), "file_count":q.attachments.len(),
            "edit":unlocked && editable(q, secrets), "remove":unlocked,
            "steer":chat.can_steer_row(i), "pending":chat.steering_row()==Some(i),
        })
    }).collect()
}

// Only attachment handles already shown on that row can be resolved. Draft files,
// including any unsaved desktop edits, never appear on this route.
pub(super) fn images(chat: &ChatSession, secrets: &[String], index: usize, key: &str) -> Option<Page> {
    if queue_key(chat, index).as_deref() != Some(key) { return None; }
    let q = chat.queued_prompts.get(index)?;
    let files = file_info(q, secrets, key);
    let mut paths = std::collections::HashMap::new();
    let mut row = json!({"role":"user", "files":files.iter().map(|f| &f["name"]).collect::<Vec<_>>()});
    for (i, f) in files.iter().enumerate() {
        if let Some(id) = f["image"].as_str().or_else(|| f["upload"].as_str()) {
            let kind = if f["image"].is_string() { "images" } else { "uploads" };
            row[kind][i.to_string()] = json!(id);
            paths.insert(id.to_owned(), q.attachments[i].path.clone());
        }
    }
    Some(Page { items:vec![row], older:false, images:paths })
}

fn replace(q: &mut crate::chat::QueuedPrompt, request: &QueueRequest, files: Vec<ChatAttachment>, secrets: &[String]) -> bool {
    let keep = &request.keep;
    if !editable(q, secrets) || !shareable(&request.text, secrets) || keep.len() + files.len() > 8
        || (request.text.trim().is_empty() && keep.is_empty() && files.is_empty())
        || keep.windows(2).any(|pair| pair[0] >= pair[1])
        || keep.iter().any(|&i| i >= q.attachments.len()) { return false; }
    q.attachments = keep.iter().map(|&i| q.attachments[i].clone()).chain(files).collect();
    q.text = request.text.trim().into();
    true
}

impl App {
    pub(crate) fn companion_queue(&mut self, req: QueueRequest, files: Vec<ChatAttachment>) -> Value {
        let pane = req.pane;
        let stale = json!({"error":t("Queue changed. Check the current messages and try again.")});
        if self.team.read_only(pane) || self.team.inline(pane)
            || !self.panes.get(&pane).is_some_and(|p| p.is_companion_active() && p.mode == tc_core::model::PaneMode::Chat)
            || (!files.is_empty() && req.operation != "save") { return stale; }
        let secrets = self.known_profile_secrets();
        let Some(chat) = self.chats.get_mut(&pane) else { return stale };
        if thread_id(chat) != req.thread { return stale; }
        if req.operation == "list" {
            return json!({"rows":page(chat, &secrets, req.index), "total":chat.queued_prompts.len()});
        }
        if chat.queue_edit.is_some() || chat.steering_row().is_some() { return stale; }
        if req.operation == "resume" && resume_token(chat).as_ref() == Some(&req.key) {
            let count = chat.queued_prompts.len();
            self.resume_chat_queue(pane);
            if self.chats.get(&pane).is_none_or(|c| c.queued_prompts.len() >= count) {
                return json!({"error":t("Could not resume. The message is still in the queue.")});
            }
        } else {
            let i = req.index;
            if queue_key(chat, i).as_ref() != Some(&req.key) { return stale; }
            match req.operation.as_str() {
                "read" if editable(&chat.queued_prompts[i], &secrets) => {
                    return json!({"text":chat.queued_prompts[i].text});
                }
                "save" => {
                    if !replace(&mut chat.queued_prompts[i], &req, files, &secrets) { return stale; }
                }
                "remove" => { chat.queued_prompts.remove(i); }
                "steer" if turn_key(chat) == req.turn && chat.can_steer_row(i) => {
                    self.steer_queued_prompt(pane, i);
                    if self.chats[&pane].steering_row() != Some(i) {
                        return json!({"error":t("Steer is unavailable. The message is still in the queue.")});
                    }
                }
                _ => return stale,
            }
        }
        self.mark_dirty();
        self.push_companion_now();
        json!({"ok":true})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::QueuedPrompt;
    use tc_core::agent::AgentKind;

    #[test]
    fn queue_controls_are_scoped_to_thread_row_and_turn() {
        let mut c = ChatSession::new(AgentKind::Codex, None, None);
        for i in 0..12 {
            c.queued_prompts.push_back(QueuedPrompt {
                text: format!("message {i}"), attachments:vec![ChatAttachment::from_path("private/path/image.png".into())],
            });
        }
        let first = page(&c, &[], 0);
        assert_eq!(first.len(), 10);
        assert_eq!(page(&c, &[], 10)[1]["index"], 11);
        assert!(snapshot(&c, &[], false)["queue_rows"].is_null());
        assert_eq!(first[1]["steer"], false);
        assert_eq!(first[1]["edit"], true);
        let key = first[1]["key"].as_str().unwrap();
        let preview = images(&c, &[], 1, key).unwrap();
        assert!(!serde_json::to_string(&preview).unwrap().contains("private/path"));
        assert_eq!(preview.images.len(), 1);
        assert!(images(&c, &[], 0, key).is_none());
        let before = turn_key(&c);
        c.turn_started_at = Some(std::time::Instant::now());
        assert_ne!(turn_key(&c), before);
        assert!(c.begin_queue_edit(1));
        let editing = page(&c, &[], 0);
        assert_eq!(editing[1]["remove"], false);
        assert_eq!(editing[1]["edit"], false);
        assert!(c.finish_queue_edit(false));
        c.queued_prompts.swap(1, 0);
        assert!(images(&c, &[], 1, key).is_none());
    }

    #[test]
    fn queue_edits_are_atomic_and_do_not_replace_the_composer() {
        let mut c = ChatSession::new(AgentKind::Codex, None, None);
        c.composer_text = "separate draft".into();
        let q = QueuedPrompt { text:"first".into(), attachments:vec![
            ChatAttachment::from_path("first.png".into()), ChatAttachment::from_path("second.png".into()),
        ] };
        c.queued_prompts.push_back(q.clone());
        let mut req: QueueRequest = serde_json::from_value(json!({
            "pane":1, "thread":thread_id(&c), "operation":"save", "text":"updated", "keep":[1],
        })).unwrap();
        for invalid in [vec![1, 1], vec![25], vec![1, 0]] {
            req.keep = invalid;
            assert!(!replace(&mut c.queued_prompts[0], &req, vec![], &[]));
            assert_eq!(c.queued_prompts[0], q);
        }
        req.keep = vec![1];
        let file = ChatAttachment::from_path("added.md".into());
        assert!(replace(&mut c.queued_prompts[0], &req, vec![file.clone()], &[]));
        assert_eq!(c.queued_prompts[0].text, "updated");
        assert_eq!(c.queued_prompts[0].attachments, vec![q.attachments[1].clone(), file]);
        assert_eq!(c.composer_text, "separate draft");
    }
}
