//! `acp-generic`: runs any ACP agent as a child process and drives it as the client.
//!
//! One process per session. The fallback driver for every agent without a native one.

mod events;
mod session;
pub(crate) mod wire;

use std::path::PathBuf;

use async_trait::async_trait;
use crossagents_core::{
    Capabilities, CoreError, Driver, DriverKind, DriverSession, McpServerSpec, PermissionPolicy,
    SessionEvent, SessionSpec,
};
use tokio::sync::mpsc;

use crate::process::{check_proxy, resolve_egress, system_proxy_env_for};
pub use session::AcpSession;
pub use wire::Implementation;

/// A Profile whose agent speaks ACP.
pub struct AcpDriver {
    name: String,
    command: Vec<String>,
    models: Vec<String>,
    /// Environment variable that receives the session's model, e.g. `ANTHROPIC_MODEL`.
    model_env: Option<String>,
}

impl AcpDriver {
    pub fn new(
        name: impl Into<String>,
        command: Vec<String>,
        models: Vec<String>,
        model_env: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            command,
            models,
            model_env,
        }
    }
}

#[async_trait]
impl Driver for AcpDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> DriverKind {
        DriverKind::AcpGeneric
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            interrupt: true,
            mcp: true,
            usage: true,
            permission_callback: true,
            // Generic sessions have no driver-level resume or between-turn model
            // switching. Startup model selection is independent of set_model.
            // Unknown until a session says: the agent declares `promptCapabilities` at
            // `initialize`.
            attachments: None,
            ..Capabilities::default()
        }
    }

    fn models(&self) -> Vec<String> {
        self.models.clone()
    }

    async fn open(&self, spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError> {
        let egress = resolve_egress(&spec.env, None, &spec.agent.plugin);
        check_proxy(&spec.env, None, egress).await?;
        let command = spec.command.clone().unwrap_or_else(|| self.command.clone());
        let mut launch = AcpLaunch::from_command(&command, spec.agent.cwd.clone())?;
        launch.env = system_proxy_env_for(&spec.env);
        if let (Some(var), Some(model)) = (&self.model_env, &spec.agent.model) {
            launch.env.push((var.clone(), model.clone()));
        }
        launch.env.extend(spec.env);
        let session = AcpSession::start_with_permissions(
            AcpOptions {
                launch,
                mcp_servers: spec.mcp_servers,
                permission: spec.permission,
                model: spec.agent.model,
                instructions: spec.instructions,
                events: spec.events,
            },
            spec.permissions,
        )
        .await?;
        Ok(Box::new(session))
    }
}

/// How to launch the agent process.
#[derive(Debug, Clone)]
pub struct AcpLaunch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

impl AcpLaunch {
    /// Builds a launch from a command line (`["npx", "-y", "pkg"]`).
    pub(crate) fn from_command(command: &[String], cwd: PathBuf) -> Result<Self, CoreError> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| CoreError::Agent("empty launch command".into()))?;
        Ok(Self {
            program: program.clone(),
            args: args.to_vec(),
            env: Vec::new(),
            cwd,
        })
    }
}

pub struct AcpOptions {
    pub launch: AcpLaunch,
    pub mcp_servers: Vec<McpServerSpec>,
    pub permission: PermissionPolicy,
    /// Model to select through the session's `model` config option.
    pub model: Option<String>,
    /// Sent ahead of the first prompt.
    pub instructions: Option<String>,
    pub events: mpsc::UnboundedSender<SessionEvent>,
}

pub(crate) struct ImageTurnOptions {
    pub resume: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<&'static str>,
}

#[cfg(test)]
mod tests;
