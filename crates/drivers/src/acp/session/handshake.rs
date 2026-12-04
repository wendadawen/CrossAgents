use crossagents_core::McpServerSpec;

use super::Reloadable;
use crate::acp::wire::{
    ClientCapabilities, EnvVariable, Implementation, InitializeRequest, InitializeResponse,
    McpServerStdio, NewSessionRequest, NewSessionResponse, PROTOCOL_VERSION, ProtocolSessionId,
    ResumeSessionRequest, ResumeSessionResponse, method,
};
use crate::acp::{AcpLaunch, ImageTurnOptions};
use crate::jsonrpc::{RpcError, RpcPeer};

/// Negotiates the protocol and opens or restores the vendor session.
pub(super) async fn open(
    peer: &RpcPeer,
    launch: &AcpLaunch,
    mcp_servers: &[McpServerSpec],
    image: Option<&ImageTurnOptions>,
    reloadable: Option<&Reloadable>,
) -> Result<(InitializeResponse, NewSessionResponse), RpcError> {
    let init: InitializeResponse = peer
        .request(
            method::INITIALIZE,
            InitializeRequest {
                protocol_version: PROTOCOL_VERSION,
                client_capabilities: ClientCapabilities::default(),
                client_info: Implementation {
                    name: "crossagents".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                },
            },
        )
        .await?;
    if image.is_some() && !init.agent_capabilities.prompt_capabilities.image {
        return Err(RpcError::new(
            crate::jsonrpc::INVALID_PARAMS,
            "this Antigravity CLI does not support ACP image prompts",
        ));
    }
    let request = NewSessionRequest {
        cwd: launch.cwd.display().to_string(),
        mcp_servers: mcp_servers.iter().map(to_wire_mcp).collect(),
    };
    if reloadable.is_some() && !init.agent_capabilities.load_session {
        return Err(RpcError::method_not_found(method::SESSION_LOAD));
    }
    let reload_id = reloadable.and_then(|r| r.protocol_session_id.as_ref());
    let session: NewSessionResponse = if let Some(id) = reload_id {
        let response: ResumeSessionResponse = peer
            .request(
                method::SESSION_LOAD,
                ResumeSessionRequest {
                    session_id: id.clone(),
                    session: request,
                },
            )
            .await?;
        NewSessionResponse {
            session_id: id.clone(),
            modes: response.modes,
            config_options: response.config_options,
        }
    } else if let Some(id) = image.and_then(|image| image.resume.as_deref()) {
        if init
            .agent_capabilities
            .session_capabilities
            .resume
            .is_none()
        {
            return Err(RpcError::method_not_found(method::SESSION_RESUME));
        }
        let id = ProtocolSessionId::new(id);
        let response: ResumeSessionResponse = peer
            .request(
                method::SESSION_RESUME,
                ResumeSessionRequest {
                    session_id: id.clone(),
                    session: request,
                },
            )
            .await?;
        NewSessionResponse {
            session_id: id,
            modes: response.modes,
            config_options: response.config_options,
        }
    } else {
        peer.request(method::SESSION_NEW, request).await?
    };
    Ok((init, session))
}

fn to_wire_mcp(spec: &McpServerSpec) -> McpServerStdio {
    McpServerStdio {
        name: spec.name.clone(),
        command: spec.command.display().to_string(),
        args: spec.args.clone(),
        env: spec
            .env
            .iter()
            .map(|(name, value)| EnvVariable {
                name: name.clone(),
                value: value.clone(),
            })
            .collect(),
    }
}
