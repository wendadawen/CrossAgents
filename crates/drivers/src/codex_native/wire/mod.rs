//! The part of the `codex app-server` protocol CrossAgents speaks, and its translation into
//! the hub's events. Verified against codex-cli 0.158.0, see
//!. Everything here is JSON in, JSON or events out, so
//! unknown fields and notifications are simply ignored.

/// The upstream version this module was checked against.
pub const VERIFIED_VERSION: &str = "0.158.0";

pub mod method {
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const THREAD_START: &str = "thread/start";
    pub const THREAD_RESUME: &str = "thread/resume";
    pub const THREAD_FORK: &str = "thread/fork";
    pub const THREAD_REVERT: &str = "thread/revert";
    pub const THREAD_UNSUBSCRIBE: &str = "thread/unsubscribe";
    pub const THREAD_LOADED_LIST: &str = "thread/loaded/list";
    pub const THREAD_COMPACT: &str = "thread/compact/start";
    /// Deprecated by Codex in favour of the `contextCompaction` item; both are read.
    pub const THREAD_COMPACTED: &str = "thread/compacted";
    pub const TURN_START: &str = "turn/start";
    pub const TURN_STEER: &str = "turn/steer";
    pub const TURN_INTERRUPT: &str = "turn/interrupt";

    pub const TURN_STARTED: &str = "turn/started";
    pub const TURN_COMPLETED: &str = "turn/completed";
    pub const TURN_DIFF: &str = "turn/diff/updated";
    pub const ITEM_STARTED: &str = "item/started";
    pub const ITEM_COMPLETED: &str = "item/completed";
    pub const AGENT_MESSAGE_DELTA: &str = "item/agentMessage/delta";
    pub const REASONING_SUMMARY_DELTA: &str = "item/reasoning/summaryTextDelta";
    pub const REASONING_TEXT_DELTA: &str = "item/reasoning/textDelta";
    pub const TOKEN_USAGE: &str = "thread/tokenUsage/updated";
    pub const RATE_LIMITS: &str = "account/rateLimits/updated";
    pub const RATE_LIMITS_READ: &str = "account/rateLimits/read";
    pub const COMMAND_OUTPUT_DELTA: &str = "item/commandExecution/outputDelta";
    pub const ERROR: &str = "error";
    pub const WARNING: &str = "warning";

    pub const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
    pub const FILE_CHANGE_APPROVAL: &str = "item/fileChange/requestApproval";
    pub const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";
    pub const MCP_ELICITATION: &str = "mcpServer/elicitation/request";
    pub const LEGACY_PATCH_APPROVAL: &str = "applyPatchApproval";
    pub const LEGACY_EXEC_APPROVAL: &str = "execCommandApproval";
}

mod events;
mod limits;
mod requests;

pub use events::{
    TurnEnd, error_message, stop_reason, thread_id_of, thread_of, token_counts, translate,
    turn_end, turn_started_id,
};
pub use limits::{
    permission_request, permission_response, policies, rate_limits_read, sorted_env,
};
pub use requests::{
    ThreadSettings, initialize_params, mcp_config, thread_fork, thread_resume, thread_start,
    turn_start, turn_steer, user_input,
};

#[cfg(test)]
mod tests;
