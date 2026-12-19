//! Mid-turn switch guard and Chat <-> Terminal handoff state machine.

use tc_core::agent::AgentKind;
use tc_core::model::PaneMode;

use crate::model::{TurnState, default_program};

/// Outcome of requesting a switch between `Chat` and `Terminal` on an agent pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchDecision {
    /// Already in the requested mode — nothing to do.
    Noop,
    /// Safe to switch immediately (agent is idle or hasn't started a turn yet).
    SwitchNow { target: PaneMode },
    /// Agent is actively running or waiting for input: prompt the user before switching.
    RequireConfirm {
        target: PaneMode,
        turn_state: TurnState,
        session_id: Option<String>,
    },
}

/// Tracks queued post-turn switches and mid-turn confirmation state for one pane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HandoffGuard {
    /// If set, switch automatically to this mode as soon as the current turn completes.
    pub pending_target: Option<PaneMode>,
    /// If set, the mid-turn confirmation modal is open for switching to this mode.
    pub confirm_target: Option<PaneMode>,
    /// True after the user chose "Interrupt and switch now" and we're waiting briefly for flush.
    pub interrupting_to: Option<PaneMode>,
}

impl HandoffGuard {
    pub fn request_switch(
        &mut self,
        current_mode: PaneMode,
        target: PaneMode,
        turn_state: TurnState,
        session_id: Option<&str>,
    ) -> SwitchDecision {
        if current_mode == target {
            self.confirm_target = None;
            return SwitchDecision::Noop;
        }
        if !turn_state.is_busy() {
            self.clear();
            return SwitchDecision::SwitchNow { target };
        }
        self.confirm_target = Some(target);
        SwitchDecision::RequireConfirm {
            target,
            turn_state,
            session_id: session_id.map(str::to_string),
        }
    }

    /// User picked "Wait and switch when done".
    pub fn confirm_wait(&mut self) -> Option<PaneMode> {
        let target = self.confirm_target.take()?;
        self.pending_target = Some(target);
        self.interrupting_to = None;
        Some(target)
    }

    /// User picked "Interrupt and switch now".
    pub fn confirm_interrupt(&mut self) -> Option<PaneMode> {
        let target = self.confirm_target.take().or(self.pending_target.take())?;
        self.interrupting_to = Some(target);
        Some(target)
    }

    /// User dismissed the modal ("Keep running").
    pub fn dismiss_confirm(&mut self) {
        self.confirm_target = None;
    }

    /// User cancelled a queued post-turn switch from the banner.
    pub fn cancel_pending(&mut self) {
        self.pending_target = None;
        self.interrupting_to = None;
    }

    /// Called when the current turn finishes (normally or via interrupt). Returns the mode to
    /// switch to now, if a handoff was queued or interrupting.
    pub fn on_turn_finished(&mut self) -> Option<PaneMode> {
        self.confirm_target = None;
        self.interrupting_to.take().or_else(|| self.pending_target.take())
    }

    pub fn clear(&mut self) {
        self.pending_target = None;
        self.confirm_target = None;
        self.interrupting_to = None;
    }
}

/// Builds the exact shell resume command when switching `Chat -> Terminal` on the same session.
/// Falls back to the base command if no valid session ID has been recorded yet.
pub fn terminal_handoff_command(
    agent: AgentKind,
    base_command: Option<&str>,
    session_id: Option<&str>,
) -> String {
    terminal_handoff_command_with_config(agent, base_command, session_id, None, None, None)
}

/// Safe single-token CLI flag value check (prevents shell metacharacter injection).
fn safe_flag_token(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'@'))
}

/// True if `cmd` already specifies `flag` as a whitespace-delimited CLI flag (exact match or `flag=value`).
fn has_flag(cmd: &str, flag: &str) -> bool {
    cmd.split_whitespace()
        .any(|w| w == flag || w.strip_prefix(flag).is_some_and(|r| r.starts_with('=')))
}

/// Builds the exact shell resume command preserving the user's selected `model`, `effort`, and
/// `mode` from Chat mode when supported by that CLI's native flags.
pub fn terminal_handoff_command_with_config(
    agent: AgentKind,
    base_command: Option<&str>,
    session_id: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
    mode: Option<&str>,
) -> String {
    let cmd = base_command
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_program(agent));
    let mut out = if let Some(id) = session_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(resumed) = tc_agent::sessions::resume_command(agent, cmd, id)
    {
        resumed
    } else {
        cmd.to_string()
    };

    let clean_model = model
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("default") && safe_flag_token(m));
    let clean_effort = effort
        .map(str::trim)
        .filter(|e| !e.is_empty() && safe_flag_token(e));
    let clean_mode = mode
        .map(str::trim)
        .filter(|m| !m.is_empty() && safe_flag_token(m));

    match agent {
        AgentKind::Antigravity => {
            if let Some(m) = clean_model
                && !has_flag(&out, "--model")
            {
                out.push_str(" --model ");
                out.push_str(m);
            }
            if let Some(e) = clean_effort
                && !has_flag(&out, "--effort")
            {
                out.push_str(" --effort ");
                out.push_str(e);
            }
            if let Some(md) = clean_mode
                && !has_flag(&out, "--mode")
            {
                let cli_mode = if md.eq_ignore_ascii_case("bypass") {
                    "auto"
                } else {
                    md
                };
                if matches!(cli_mode, "accept-edits" | "auto" | "plan") {
                    out.push_str(" --mode ");
                    out.push_str(cli_mode);
                }
            }
        }
        AgentKind::Claude => {
            if let Some(m) = clean_model
                && !has_flag(&out, "--model")
            {
                out.push_str(" --model ");
                out.push_str(m);
            }
            if let Some(e) = clean_effort
                && !has_flag(&out, "--effort")
            {
                out.push_str(" --effort ");
                out.push_str(e);
            }
            if let Some(md) = clean_mode
                && matches!(
                    md,
                    "default" | "acceptEdits" | "plan" | "auto" | "dontAsk" | "bypassPermissions"
                )
                && !has_flag(&out, "--permission-mode")
            {
                out.push_str(" --permission-mode ");
                out.push_str(md);
            }
        }
        AgentKind::Codex => {
            // Skip Codex's blocking startup "Update available" prompt during Chat -> Terminal handoff
            // so switching into Terminal lands directly inside the resumed conversation.
            if !out.contains("check_for_update_on_startup") {
                out.push_str(" -c check_for_update_on_startup=false");
            }
            if let Some(m) = clean_model
                && !has_flag(&out, "-m")
                && !has_flag(&out, "--model")
            {
                out.push_str(" -m ");
                out.push_str(m);
            }
            if let Some(e) = clean_effort
                && !out.contains("model_reasoning_effort")
            {
                out.push_str(" -c model_reasoning_effort=");
                out.push_str(e);
            }
            if let Some(md) = clean_mode
                && matches!(md, "on-request" | "untrusted" | "never")
                && !has_flag(&out, "-a")
                && !has_flag(&out, "--ask-for-approval")
            {
                out.push_str(" -a ");
                out.push_str(md);
            }
        }
        AgentKind::OpenCode => {
            if let Some(m) = clean_model
                && !has_flag(&out, "-m")
                && !has_flag(&out, "--model")
            {
                out.push_str(" -m ");
                out.push_str(m);
            }
            if let Some(md) = clean_mode
                && !has_flag(&out, "--agent")
            {
                let cli_agent = if md.eq_ignore_ascii_case("bypass") {
                    "build"
                } else {
                    md
                };
                if matches!(cli_agent, "build" | "plan") {
                    out.push_str(" --agent ");
                    out.push_str(cli_agent);
                }
            }
        }
        _ => {}
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_switches_immediately_without_modal() {
        let mut g = HandoffGuard::default();
        assert_eq!(
            g.request_switch(PaneMode::Chat, PaneMode::Terminal, TurnState::Idle, Some("ses_1")),
            SwitchDecision::SwitchNow { target: PaneMode::Terminal }
        );
        assert!(g.confirm_target.is_none());
        assert!(g.pending_target.is_none());
    }

    #[test]
    fn running_or_waiting_requires_confirmation() {
        let mut g = HandoffGuard::default();
        for busy in [TurnState::Running, TurnState::WaitingApproval, TurnState::WaitingQuestion] {
            assert_eq!(
                g.request_switch(PaneMode::Chat, PaneMode::Terminal, busy, Some("ses_9f")),
                SwitchDecision::RequireConfirm {
                    target: PaneMode::Terminal,
                    turn_state: busy,
                    session_id: Some("ses_9f".into()),
                }
            );
            assert_eq!(g.confirm_target, Some(PaneMode::Terminal));
            g.dismiss_confirm();
            assert!(g.confirm_target.is_none());
        }
    }

    #[test]
    fn wait_and_switch_fires_when_turn_finishes() {
        let mut g = HandoffGuard::default();
        g.request_switch(PaneMode::Chat, PaneMode::Terminal, TurnState::Running, Some("thr_1"));
        assert_eq!(g.confirm_wait(), Some(PaneMode::Terminal));
        assert_eq!(g.pending_target, Some(PaneMode::Terminal));
        assert!(g.confirm_target.is_none());
        assert_eq!(g.on_turn_finished(), Some(PaneMode::Terminal));
        assert!(g.pending_target.is_none());
    }

    #[test]
    fn cancel_pending_stops_auto_switch() {
        let mut g = HandoffGuard::default();
        g.request_switch(PaneMode::Chat, PaneMode::Terminal, TurnState::Running, None);
        g.confirm_wait();
        g.cancel_pending();
        assert_eq!(g.on_turn_finished(), None);
    }

    #[test]
    fn interrupt_and_switch_clears_wait_and_completes_on_finish() {
        let mut g = HandoffGuard::default();
        g.request_switch(PaneMode::Chat, PaneMode::Terminal, TurnState::Running, Some("ses_2"));
        assert_eq!(g.confirm_interrupt(), Some(PaneMode::Terminal));
        assert_eq!(g.interrupting_to, Some(PaneMode::Terminal));
        assert_eq!(g.on_turn_finished(), Some(PaneMode::Terminal));
        assert!(g.interrupting_to.is_none());
    }

    #[test]
    fn terminal_handoff_commands_cover_all_agents() {
        assert_eq!(
            terminal_handoff_command(AgentKind::Claude, None, Some("ses_abc")),
            "claude --resume ses_abc"
        );
        assert_eq!(
            terminal_handoff_command(AgentKind::Codex, None, Some("thr_123")),
            "codex resume thr_123 -c check_for_update_on_startup=false"
        );
        assert_eq!(
            terminal_handoff_command(AgentKind::Antigravity, None, Some("conv-42")),
            "agy --conversation conv-42"
        );
        assert_eq!(
            terminal_handoff_command(AgentKind::OpenCode, None, Some("ses_oc1")),
            "opencode --session ses_oc1"
        );
        assert_eq!(
            terminal_handoff_command(AgentKind::Gemini, None, Some("gem_7")),
            "gemini --resume gem_7"
        );
        assert_eq!(
            terminal_handoff_command(AgentKind::Claude, None, None),
            "claude"
        );
        // Reject shell injection in session id
        assert_eq!(
            terminal_handoff_command(AgentKind::Claude, Some("claude"), Some("a; rm -rf /")),
            "claude"
        );
    }

    #[test]
    fn terminal_handoff_preserves_model_effort_and_mode_safely() {
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Antigravity,
                None,
                Some("conv-42"),
                Some("gemini-4-neon"),
                Some("high"),
                Some("plan"),
            ),
            "agy --conversation conv-42 --model gemini-4-neon --effort high --mode plan"
        );
        // Antigravity omits `--mode default` (`agy` only accepts accept-edits/auto/plan; omitting `--mode` uses Default)
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Antigravity,
                None,
                Some("conv-42"),
                Some("gemini-4-neon"),
                Some("high"),
                Some("default"),
            ),
            "agy --conversation conv-42 --model gemini-4-neon --effort high"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Claude,
                None,
                Some("ses_abc"),
                Some("opus"),
                Some("high"),
                Some("acceptEdits"),
            ),
            "claude --resume ses_abc --model opus --effort high --permission-mode acceptEdits"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Codex,
                None,
                Some("thr_123"),
                Some("gpt-6-luna"),
                Some("high"),
                Some("on-request"),
            ),
            "codex resume thr_123 -c check_for_update_on_startup=false -m gpt-6-luna -c model_reasoning_effort=high -a on-request"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::OpenCode,
                None,
                Some("ses_oc1"),
                Some("juan/grok-4.6-xhigh"),
                None,
                Some("build"),
            ),
            "opencode --session ses_oc1 -m juan/grok-4.6-xhigh --agent build"
        );
        // Reject unsafe shell metacharacters in flags
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Claude,
                None,
                Some("ses_1"),
                Some("opus; rm -rf /"),
                Some("$(id)"),
                Some("plan"),
            ),
            "claude --resume ses_1 --permission-mode plan"
        );
    }

    #[test]
    fn terminal_handoff_maps_chat_bypass_modes_cleanly() {
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Antigravity,
                None,
                Some("conv-9"),
                None,
                None,
                Some("bypass"),
            ),
            "agy --conversation conv-9 --mode auto"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::OpenCode,
                None,
                Some("ses_oc9"),
                None,
                None,
                Some("bypass"),
            ),
            "opencode --session ses_oc9 --agent build"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Claude,
                None,
                Some("ses_cl9"),
                None,
                None,
                Some("bypassPermissions"),
            ),
            "claude --resume ses_cl9 --permission-mode bypassPermissions"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Codex,
                None,
                Some("thr_9"),
                None,
                None,
                Some("never"),
            ),
            "codex resume thr_9 -c check_for_update_on_startup=false -a never"
        );
        assert_eq!(
            terminal_handoff_command_with_config(
                AgentKind::Gemini,
                None,
                Some("gem_9"),
                None,
                None,
                Some("yolo"),
            ),
            "gemini --resume gem_9"
        );
    }
}
