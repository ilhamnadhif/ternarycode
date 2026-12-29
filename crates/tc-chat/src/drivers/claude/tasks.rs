//! Normalize Claude task callbacks without exposing the workflow script, child
//! conversations, tool input or output-file paths to the parent transcript.
use super::*;

const LIMIT: usize = 128;

#[derive(Default)]
pub(super) struct ClaudeTasks {
    calls: HashMap<String, bool>,
    by_task: HashMap<String, String>,
    // An untyped terminal event may arrive before the launch / resume snapshot.
    // Keep only bounded display data until the task is identified as an agent.
    early: HashMap<String, Value>,
    runs: HashMap<String, String>,
    seen: HashSet<(String, String)>,
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str().filter(|s| !s.trim().is_empty())
}

impl ClaudeTasks {
    // A workflow launch can return a validation error even with is_error=false.
    pub(super) fn launch_error(&self, call: &str, result: &Value, output: &str) -> Option<String> {
        if self.calls.get(call) != Some(&true) { return None; }
        let parsed;
        let value = if field(result, "error").is_some() { result } else {
            parsed = serde_json::from_str::<Value>(output).ok()?;
            &parsed
        };
        field(value, "error").map(|s| s.chars().take(1600).collect())
    }

    pub(super) fn observe(&mut self, v: &Value, emit: &impl Fn(ChatEvent)) -> bool {
        let kind = field(v, "type").unwrap_or_default();
        let origin = field(v, "agent_id").map(|id| self.by_task.get(id).map_or(id, String::as_str))
            .or_else(|| field(v, "parent_tool_use_id"));
        if let Some(thread) = origin && matches!(kind, "stream_event" | "assistant" | "user" | "result") {
            if kind == "assistant" {
                let message = &v["message"];
                let model = field(message, "model").map(str::to_owned);
                emit(ChatEvent::SubagentActivity { thread: thread.into(), model, step: None });
                for block in message["content"].as_array().into_iter().flatten() {
                    if block["type"] == "tool_use" && let Some(name) = field(block, "name") {
                        emit(ChatEvent::SubagentActivity { thread: thread.into(), model: None, step: Some(name.into()) });
                    }
                }
            }
            return true;
        }
        if matches!(kind, "assistant" | "stream_event") {
            for block in v["message"]["content"].as_array().into_iter().flatten()
                .chain(v.pointer("/event/content_block"))
            {
                if block["type"] == "tool_use" && let Some(name) = field(block, "name")
                    && classify_tool(name) == crate::model::ToolKind::Subagent
                    && let Some(id) = field(block, "id") && self.calls.len() < LIMIT
                {
                    self.calls.insert(id.into(), name.eq_ignore_ascii_case("workflow"));
                }
            }
        }
        if kind != "system" { return false; }
        let subtype = field(v, "subtype").unwrap_or_default();
        if subtype == "background_tasks_changed" {
            // Snapshots also arrive on resume. Disappearance alone is not proof of success.
            for task in v["tasks"].as_array().into_iter().flatten().take(LIMIT) {
                self.update(task, "snapshot", emit);
            }
            return true;
        }
        if !matches!(subtype, "task_started" | "task_progress" | "task_updated" | "task_notification") {
            return false;
        }
        self.update(v, subtype, emit)
    }

    fn update(&mut self, v: &Value, subtype: &str, emit: &impl Fn(ChatEvent)) -> bool {
        let task = field(v, "task_id");
        let call = field(v, "tool_use_id");
        let known = task.and_then(|t| self.by_task.get(t));
        let kind = field(v, "task_type");
        let named = matches!(kind, Some("local_agent" | "remote_agent" | "agent" | "local_workflow" | "workflow"));
        if kind.is_some() && !named {
            if let Some(task) = task { self.early.remove(task); }
            return false;
        }
        if !named && known.is_none() && !call.is_some_and(|id| self.calls.contains_key(id)) {
            if subtype == "task_notification" && let Some(task) = task.filter(|s| s.len() <= 256)
                && self.early.len() < LIMIT
                && matches!(field(v, "status"), Some("completed" | "failed" | "stopped" | "killed"))
            {
                self.early.insert(task.into(), json!({
                    "task_id": task, "run_id": field(v,"run_id").filter(|id| id.len() <= 256),
                    "status": v["status"], "summary": field(v,"summary").map(|s| s.chars().take(800).collect::<String>()),
                    "usage":{"total_tokens":v["usage"]["total_tokens"].as_u64(),
                             "duration_ms":v["usage"]["duration_ms"].as_u64()}
                }));
                return true;
            }
            return false;
        }
        let Some(thread) = call.or_else(|| known.map(String::as_str)).or(task).map(str::to_owned) else { return false };
        let workflow = matches!(kind, Some("local_workflow" | "workflow")) || field(v,"workflow_name").is_some()
            || self.calls.get(&thread) == Some(&true);
        let start = matches!(subtype, "task_started" | "snapshot");
        let mut previous = None;
        let mut restart = false;
        if let Some(task) = task {
            if let Some(run) = field(v, "run_id") {
                let key = (task.to_owned(), run.to_owned());
                if let Some(active) = self.runs.get(task) && active != run {
                    // Notifications for a previous run can arrive after a resume.
                    if !start || self.seen.contains(&key) { return true; }
                    restart = true;
                }
                if self.seen.len() >= LIMIT * 2 && !self.seen.contains(&key) { return true; }
                self.seen.insert(key);
                self.runs.insert(task.into(), run.into());
            }
            if known.is_none() && self.by_task.len() >= LIMIT { return true; }
            previous = self.by_task.insert(task.into(), thread.clone()).filter(|old| old != &thread);
        }
        if self.calls.len() < LIMIT { self.calls.insert(thread.clone(), workflow); }
        let patch = if subtype == "task_updated" { &v["patch"] } else { v };
        let status = match field(patch,"status") {
            Some("running" | "pending") => Some("running"),
            Some("completed") => Some("completed"),
            Some("failed") => Some("failed"),
            Some("killed" | "stopped" | "cancelled" | "canceled") => Some("interrupted"),
            _ if start => Some("running"),
            _ => None,
        };
        let short = |s: &str| s.chars().take(800).collect::<String>();
        let task_name = field(v,"workflow_name").or_else(|| field(patch,"description")).map(short);
        let message = field(patch, "error").or_else(|| field(v,"summary")).map(short);
        emit(ChatEvent::SubagentRun {
            thread: thread.clone(), previous, restart, workflow,
            task_id: task.map(str::to_owned), parent: field(v, "parent_task_id").map(str::to_owned),
            depth: v["spawn_depth"].as_u64().map(|n| n.min(255) as u8),
            background: workflow || patch["is_backgrounded"] == true || subtype == "snapshot",
            tokens: v["usage"]["total_tokens"].as_u64(),
            duration_ms: v["usage"]["duration_ms"].as_u64().or_else(|| v["duration_ms"].as_u64()),
        });
        if subtype == "task_progress" {
            emit(ChatEvent::SubagentActivity { thread, model: None,
                step: field(v,"last_tool_name").map(short).or(message).or(task_name) });
        } else if status.is_some() || message.is_some() || task_name.is_some() {
            emit(ChatEvent::Subagent { thread, task: task_name, status: status.map(str::to_owned), message });
        }
        if let Some(end) = task.and_then(|t| self.early.remove(t))
            && !matches!(status, Some("completed" | "failed" | "interrupted"))
        {
            self.update(&end, "task_notification", emit);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_reconciles_snapshot_tracks_children_and_ignores_old_runs() {
        let mut tasks = ClaudeTasks::default();
        let events = std::cell::RefCell::new(Vec::new());
        let emit = |e| events.borrow_mut().push(e);
        let mut observe = |v| assert!(tasks.observe(&v, &emit));
        observe(json!({"type":"system","subtype":"background_tasks_changed","tasks":[
            {"task_type":"local_workflow","task_id":"root","run_id":"a"},
            {"task_type":"local_bash","task_id":"shell"}
        ]}));
        observe(json!({"type":"system","subtype":"task_started","task_type":"local_workflow",
            "task_id":"root","tool_use_id":"call","run_id":"a"}));
        observe(json!({"type":"system","subtype":"task_started","task_type":"local_agent",
            "task_id":"child","parent_task_id":"root","spawn_depth":2}));
        observe(json!({"type":"assistant","agent_id":"child","message":{
            "model":"small","content":[{"type":"text","text":"private"}]}}));
        observe(json!({"type":"system","subtype":"task_progress","task_id":"child",
            "usage":{"total_tokens":123,"duration_ms":4567}}));
        observe(json!({"type":"system","subtype":"task_started","task_type":"local_workflow",
            "task_id":"root","run_id":"b"}));
        let before = events.borrow().len();
        for subtype in ["task_notification", "task_started", "task_updated"] {
            observe(json!({"type":"system","subtype":subtype,"task_id":"root","run_id":"a",
                "status":"completed","patch":{"status":"failed"}}));
        }
        assert_eq!(events.borrow().len(), before);
        observe(json!({"type":"system","subtype":"task_updated","task_id":"root","run_id":"b",
            "patch":{"status":"killed"}}));
        let events = events.into_inner();
        assert!(events.iter().any(|e| matches!(e, ChatEvent::SubagentRun {
            thread, previous: Some(old), workflow:true, restart:false, ..
        } if thread == "call" && old == "root")));
        assert!(events.iter().any(|e| matches!(e, ChatEvent::SubagentRun {
            thread, parent:Some(parent), depth:Some(2), ..
        } if thread == "child" && parent == "root")));
        assert!(events.iter().any(|e| matches!(e, ChatEvent::SubagentRun {
            tokens:Some(123), duration_ms:Some(4567), ..
        })));
        assert!(events.iter().any(|e| matches!(e, ChatEvent::SubagentRun {
            thread, restart:true, workflow:true, ..
        } if thread == "call")));
        assert!(events.iter().all(|e| matches!(e, ChatEvent::SubagentRun {thread,..}
            | ChatEvent::Subagent {thread,..} | ChatEvent::SubagentActivity {thread,..} if thread != "shell")));
        assert!(matches!(events.last(), Some(ChatEvent::Subagent {status:Some(s),..}) if s == "interrupted"));
    }

    #[test]
    fn a_notification_before_discovery_needs_a_matching_agent_and_run() {
        for (kind, run, expect_result) in [("local_workflow","a",true), ("local_agent","b",false), ("local_bash","a",false)] {
            let mut tasks = ClaudeTasks::default();
            let events = std::cell::RefCell::new(Vec::new());
            let emit = |e| events.borrow_mut().push(e);
            tasks.observe(&json!({"type":"system","subtype":"task_notification","task_id":"id",
                "run_id":"a","status":"completed","summary":"ready"}), &emit);
            assert!(events.borrow().is_empty());
            tasks.observe(&json!({"type":"system","subtype":"task_started","task_type":kind,
                "task_id":"id","tool_use_id":"call","run_id":run}), &emit);
            assert!(tasks.early.is_empty());
            assert_eq!(matches!(events.borrow().last(),Some(ChatEvent::Subagent {
                thread,message:Some(msg),status:Some(state),..
            }) if thread=="call" && msg=="ready" && state=="completed"),expect_result);
        }
    }

    #[test]
    fn validation_failure_is_distinct_from_a_launch_acknowledgement() {
        let mut tasks = ClaudeTasks::default();
        tasks.observe(&json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","name":"Workflow","id":"wf"}
        ]}}), &|_| {});
        let failure = json!({"status":"async_launched","error":"invalid script"});
        assert_eq!(tasks.launch_error("wf", &failure, "").as_deref(), Some("invalid script"));
        assert_eq!(tasks.launch_error("wf", &Value::Null, &failure.to_string()).as_deref(), Some("invalid script"));
        assert_eq!(tasks.launch_error("wf", &Value::Null, "launched"), None);
        assert_eq!(tasks.launch_error("unrelated", &failure, ""), None);
    }
}
