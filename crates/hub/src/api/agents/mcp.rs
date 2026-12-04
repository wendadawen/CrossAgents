//! Session-specific Cursor capability, independent of static MCP discovery.

use crate::runtime::Runtime;
use crossagents_api_types::CursorMcpStatus;
use crossagents_core::{Agent, CoreError, DriverKind, PermissionPolicy, RunPolicy, Store};
use crossagents_drivers::cursor_native::{ACP_ID_PREFIX, explicitly_unrestricted};
use crossagents_orchestrator::approval::effective_permission;

pub(super) async fn cursor_mcp_status(
    runtime: &Runtime,
    agent: &Agent,
    store: &dyn Store,
    policy: Option<&RunPolicy>,
) -> Result<Option<CursorMcpStatus>, CoreError> {
    if runtime.driver_kind(agent).await != Some(DriverKind::CursorNative) {
        return Ok(None);
    }
    let permission = effective_permission(store, agent, policy).await;
    let previous = runtime.previous_session(agent).await?;
    let status = match previous.as_deref().map(|id| id.strip_prefix(ACP_ID_PREFIX)) {
        Some(None) => CursorMcpStatus::HeadlessHistory,
        Some(Some("")) => CursorMcpStatus::InvalidAcpId,
        Some(Some(_)) if !explicitly_unrestricted(agent, permission) => {
            CursorMcpStatus::AcpResumeRestricted
        }
        _ if permission != PermissionPolicy::Bypass => CursorMcpStatus::Controlled,
        _ if !explicitly_unrestricted(agent, permission) => CursorMcpStatus::ExplicitBypassRequired,
        _ => CursorMcpStatus::AcpEligible,
    };
    Ok(Some(status))
}
