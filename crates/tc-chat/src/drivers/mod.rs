//! Driver routing and handle lifecycle for all supported structured agent protocols.

pub mod acp;
pub mod claude;
pub mod codex;

use tc_core::agent::AgentKind;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::model::{ChatAgentConfig, ChatCommand, ChatEvent};

/// Active handle to a background structured agent driver task.
/// Dropping the handle cleanly signals shutdown so no orphaned child process outlives the tab.
pub struct DriverHandle {
    cmd_tx: mpsc::UnboundedSender<ChatCommand>,
    task: JoinHandle<()>,
}

impl DriverHandle {
    pub fn send(&self, cmd: ChatCommand) -> bool {
        self.cmd_tx.send(cmd).is_ok()
    }

    pub fn shutdown(self) {
        let _ = self.cmd_tx.send(ChatCommand::Shutdown);
        self.task.abort();
    }
}

impl Drop for DriverHandle {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(ChatCommand::Shutdown);
        self.task.abort();
    }
}

pub fn supported(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity)
}

/// Spawns the appropriate structured protocol driver for `cfg.agent` on `rt`.
pub fn spawn_driver(
    rt: &Handle,
    cfg: ChatAgentConfig,
    emit: impl Fn(ChatEvent) + Send + Sync + 'static,
) -> DriverHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let task = match cfg.agent {
        AgentKind::Claude => rt.spawn(claude::run(cfg, cmd_rx, emit)),
        AgentKind::Codex => rt.spawn(codex::run(cfg, cmd_rx, emit)),
        AgentKind::Antigravity => rt.spawn(acp::run(cfg, cmd_rx, emit)),
        _ => rt.spawn(async move {
            emit(ChatEvent::Error("This provider requires a terminal.".into()));
        }),
    };
    DriverHandle { cmd_tx, task }
}
