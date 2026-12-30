//! Delegation controls are scoped to one driver. Never rewrite user / project
//! configuration, and never treat a reasoning tier as a delegation permission.
use super::*;

pub(crate) fn driver_controls(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Codex | AgentKind::Claude)
}

pub(crate) fn restrict_driver(cfg: &mut tc_chat::ChatAgentConfig) {
    match cfg.agent {
        AgentKind::Codex => {
            cfg.extra_args.extend(["-c", "agents.enabled=false", "-c", "features.multi_agent=false"].map(str::to_owned));
        }
        AgentKind::Claude => {
            cfg.env.insert("CLAUDE_CODE_DISABLE_WORKFLOWS".into(), "1".into());
            cfg.env.insert("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS".into(), "0".into());
            // A depth of one still lets a fresh worker spawn its own children.
            // Deny the tools as well, without dropping an existing deny list.
            let mut denied = vec!["Agent".to_string(), "Task".into(), "Workflow".into(), "TeamCreate".into()];
            let mut args = std::mem::take(&mut cfg.extra_args).into_iter().peekable();
            while let Some(arg) = args.next() {
                let (name, value) = arg.split_once('=').map_or((arg.as_str(), None), |(k,v)| (k, Some(v)));
                if matches!(name, "--disallowedTools" | "--disallowed-tools") {
                    if let Some(value) = value {
                        denied.push(value.to_owned());
                    } else {
                        while let Some(value) = args.next_if(|s| !s.starts_with('-')) { denied.push(value); }
                    }
                } else {
                    cfg.extra_args.push(arg);
                }
            }
            cfg.extra_args.extend(["--disallowedTools".into(), denied.join(",")]);
        }
        _ => {}
    }
}

fn tier(level: &str) -> Option<u8> {
    Some(match level.to_ascii_lowercase().as_str() {
        "none" => 0, "minimal" => 1, "low" => 2, "medium" => 3,
        "high" => 4, "xhigh" => 5, "max" | "ultra" => 6,
        _ => return None,
    })
}

pub(super) fn check_effort(cap: Option<&str>, selected: Option<&str>, ready: bool) -> Result<(), &'static str> {
    if selected.is_some_and(|e| e.eq_ignore_ascii_case("ultracode")) {
        return Err("Ultracode is a native Claude workflow. Choose a listed reasoning effort for a worker.");
    }
    let Some(limit) = cap.and_then(tier) else { return Ok(()) };
    match selected.and_then(tier) {
        Some(level) if level > limit => Err("Child effort exceeds the main session's effort limit."),
        None if ready || selected.is_some() => Err("Cannot verify the child's effort against the main session's limit."),
        _ => Ok(()),
    }
}

impl App {
    pub(crate) fn is_delegation_root(&self, id: PaneId) -> bool {
        !self.team.read_only(id) && self.panes.get(&id).is_some_and(|p| p.branch.is_none())
    }

    pub(crate) fn stop_child_assignments(&mut self, parent: PaneId) {
        self.team.pending.retain(|p| p.call.pane != parent);
        self.team.checkouts.retain(|p| p.call.pane != parent);
        let children: Vec<_> = self.team.children(parent).collect();
        for id in children {
            let w = self.team.workers.get_mut(&id).unwrap();
            w.follow = None;
            // A legacy PTY cannot be stopped by retiring a chat driver.
            let Some(c) = self.chats.get(&id) else { continue };
            let busy = c.turn_state.is_busy();
            if !busy && !w.job.pending && w.initial.is_none() && w.question.is_none()
                && !matches!(w.state, "working" | "starting" | "verifying" | "retrying" | "needs_input" | "switching")
            { continue; }
            self.team.checking.remove(&id);
            self.answer_jobs.remove(&id);
            w.cancel_question();
            w.initial = None;
            w.retry_at = None;
            w.job.resume = false;
            w.job.pending = false;
            w.job.retry_limit = 0;
            w.job.prompt.clear();
            w.chat_ready = false;
            w.state = "interrupted";
            w.error = Some("parent_stopped".into());
            w.job.issue = Some(t("Stopped by the main session.").into());
            if let Some(pending) = w.submit.take() && let Some(reply) = pending.reply {
                send(reply, Err("Parent stopped before submission.".into()));
            }
            if let Some(chat) = self.chats.get_mut(&id) {
                // Retire the generation before a queued callback can report success.
                chat.stop_driver();
                if busy {
                    chat.apply_event(tc_chat::ChatEvent::TurnCompleted {
                        error: Some(t("Stopped by the main session.").into()), usage: None,
                    });
                }
                chat.turn_state = tc_chat::TurnState::Idle;
            }
            if let Some(pane) = self.panes.get_mut(&id) {
                pane.tracker.status = Status::Idle;
                pane.tracker.unseen = false;
            }
            self.team.inboxes.entry(parent).or_default().push(id, "interrupted", None);
            self.mark_dirty();
        }
    }

    pub(super) fn effort_limit(&self, parent: PaneId) -> Option<&str> {
        let chat = self.chats.get(&parent)?;
        model_catalog::chat_selection(chat.agent, chat.model.as_deref(), chat.effort.as_deref()).1
    }

    pub(crate) fn check_worker_turn(&self, id: PaneId) -> Result<(), &'static str> {
        let Some(link) = self.team.link(id) else { return Ok(()) };
        let chat = self.chats.get(&id).ok_or("Child session closed.")?;
        if !chat.matches_selection(link.provider, link.model.as_deref(), link.effort.as_deref()) {
            return Err("The child model or effort no longer matches the assignment.");
        }
        let (_, actual) = model_catalog::chat_selection(chat.agent, chat.model.as_deref(), chat.effort.as_deref());
        check_effort(self.effort_limit(link.parent), actual, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_controls_preserve_existing_denials_and_unrelated_options() {
        let mut cfg = tc_chat::ChatAgentConfig {
            agent: AgentKind::Claude, program: "claude".into(),
            extra_args: ["--disallowedTools", "Bash", "Write", "--verbose", "--disallowed-tools=Edit"].map(String::from).to_vec(),
            cwd: Default::default(), env: Default::default(), unset_env: vec![], mcp_servers: vec![],
            resume_session_id: None, model: None, effort: None, mode: None, bypass_permissions: false,
        };
        restrict_driver(&mut cfg);
        assert_eq!(cfg.extra_args, ["--verbose", "--disallowedTools", "Agent,Task,Workflow,TeamCreate,Bash,Write,Edit"]);
        assert_eq!(cfg.env["CLAUDE_CODE_DISABLE_WORKFLOWS"], "1");
        assert!(!cfg.bypass_permissions);

        cfg.agent = AgentKind::Codex;
        cfg.extra_args = vec!["--verbose".into()];
        restrict_driver(&mut cfg);
        assert_eq!(cfg.extra_args, ["--verbose", "-c", "agents.enabled=false", "-c", "features.multi_agent=false"]);
    }

    #[test]
    fn effort_is_not_a_workflow_and_caps_never_downgrade_silently() {
        let cap = Some("high");
        for level in ["minimal","low","medium","high"] { assert!(check_effort(cap,Some(level),true).is_ok()); }
        for level in ["xhigh","max","ultra","ultracode","unknown"] { assert!(check_effort(cap,Some(level),true).is_err()); }
        assert!(check_effort(None,Some("ultracode"),false).is_err());
        assert!(check_effort(cap,None,false).is_ok());
        assert!(check_effort(cap,None,true).is_err());
        assert!(check_effort(Some("max"),Some("xhigh"),true).is_ok());
        let packed = model_catalog::chat_selection(AgentKind::Antigravity, Some("model-xhigh"), None);
        assert!(check_effort(cap,packed.1,false).is_err());
    }

    #[test]
    fn retired_switches_are_ignored_without_losing_existing_limits() {
        let saved = json!({"parallel":2,"native_subagents":false,"limit_effort":false,
            "allow_monitored_workers":false,"daily_usd":12.5,"recover":true});
        let settings: tc_core::model::DelegationSettings = serde_json::from_value(saved).unwrap();
        assert_eq!(settings.parallel, 2);
        assert_eq!(settings.daily_usd, 12.5);
        assert!(settings.recover);
        let written = serde_json::to_value(settings).unwrap();
        for key in ["native_subagents", "limit_effort", "allow_monitored_workers"] {
            assert!(written.get(key).is_none());
        }
    }

    #[test]
    fn worker_guard_tracks_the_actual_driver() {
        assert!(driver_controls(AgentKind::Claude));
        assert!(driver_controls(AgentKind::Codex));
        assert!(!driver_controls(AgentKind::Antigravity));
    }
}
