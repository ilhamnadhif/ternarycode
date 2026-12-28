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

/// Providers with native delegation, automation and legacy session migration.
pub fn supported(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity)
}

/// Interactive ACP providers must not silently opt in to background work.
pub fn interactive(agent: AgentKind) -> bool {
    supported(agent) || matches!(agent, AgentKind::Copilot | AgentKind::OpenCode)
}

/// Spawns the appropriate structured protocol driver for `cfg.agent` on `rt`.
pub fn spawn_driver(
    rt: &Handle,
    cfg: ChatAgentConfig,
    emit: impl Fn(ChatEvent) + Send + Sync + 'static,
) -> DriverHandle {
    let prepared = if supported(cfg.agent) { Ok(cfg) } else {
        Err("This provider requires a terminal.".into())
    };
    spawn_prepared(rt, std::future::ready(prepared), emit)
}

/// Resolve protected settings asynchronously, under the same cancellation
/// handle as the driver. No provider starts if preparation fails.
pub fn spawn_prepared(
    rt: &Handle,
    prepare: impl std::future::Future<Output = Result<ChatAgentConfig, String>> + Send + 'static,
    emit: impl Fn(ChatEvent) + Send + Sync + 'static,
) -> DriverHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let task = rt.spawn(async move {
        let cfg = match prepare.await {
            Ok(cfg) => cfg,
            Err(error) => {
                emit(ChatEvent::Error(error));
                emit(ChatEvent::Exited { code: None, stderr_tail: String::new() });
                return;
            }
        };
        match cfg.agent {
            AgentKind::Claude => claude::run(cfg, cmd_rx, emit).await,
            AgentKind::Codex => codex::run(cfg, cmd_rx, emit).await,
            AgentKind::Antigravity | AgentKind::Copilot | AgentKind::OpenCode => acp::run(cfg, cmd_rx, emit).await,
            _ => emit(ChatEvent::Error("This provider requires a terminal.".into())),
        }
    });
    DriverHandle { cmd_tx, task }
}
