//! The part of the `codex app-server` protocol CrossAgents speaks, and its translation into
//! the hub's events. Verified against codex-cli 0.158.0, see
//!. Everything here is JSON in, JSON or events out, so
//! unknown fields and notifications are simply ignored.

pub(crate) mod method {
    pub(crate) const INITIALIZE: &str = "initialize";
    pub(crate) const INITIALIZED: &str = "initialized";
    pub(crate) const THREAD_START: &str = "thread/start";
    pub(crate) const THREAD_RESUME: &str = "thread/resume";
    pub(crate) const THREAD_FORK: &str = "thread/fork";
    pub(crate) const THREAD_REVERT: &str = "thread/revert";
    pub(crate) const THREAD_UNSUBSCRIBE: &str = "thread/unsubscribe";
    pub(crate) const THREAD_LOADED_LIST: &str = "thread/loaded/list";
    pub(crate) const THREAD_COMPACT: &str = "thread/compact/start";
    /// Deprecated by Codex in favour of the `contextCompaction` item; both are read.
    pub(crate) const THREAD_COMPACTED: &str = "thread/compacted";
    pub(crate) const TURN_START: &str = "turn/start";
    pub(crate) const TURN_STEER: &str = "turn/steer";
    pub(crate) const TURN_INTERRUPT: &str = "turn/interrupt";

    pub(crate) const TURN_STARTED: &str = "turn/started";
    pub(crate) const TURN_COMPLETED: &str = "turn/completed";
    pub(crate) const TURN_DIFF: &str = "turn/diff/updated";
    pub(crate) const ITEM_STARTED: &str = "item/started";
    pub(crate) const ITEM_COMPLETED: &str = "item/completed";
    pub(crate) const AGENT_MESSAGE_DELTA: &str = "item/agentMessage/delta";
    pub(crate) const REASONING_SUMMARY_DELTA: &str = "item/reasoning/summaryTextDelta";
    pub(crate) const REASONING_TEXT_DELTA: &str = "item/reasoning/textDelta";
    pub(crate) const TOKEN_USAGE: &str = "thread/tokenUsage/updated";
    pub(crate) const RATE_LIMITS: &str = "account/rateLimits/updated";
    pub(crate) const RATE_LIMITS_READ: &str = "account/rateLimits/read";
    pub(crate) const COMMAND_OUTPUT_DELTA: &str = "item/commandExecution/outputDelta";
    pub(crate) const ERROR: &str = "error";
    pub(crate) const WARNING: &str = "warning";

    pub(crate) const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
    pub(crate) const FILE_CHANGE_APPROVAL: &str = "item/fileChange/requestApproval";
    pub(crate) const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";
    pub(crate) const MCP_ELICITATION: &str = "mcpServer/elicitation/request";
    pub(crate) const LEGACY_PATCH_APPROVAL: &str = "applyPatchApproval";
    pub(crate) const LEGACY_EXEC_APPROVAL: &str = "execCommandApproval";
}

mod events;
mod limits;
mod requests;

pub(crate) use events::{
    TurnEnd, stop_reason, thread_id_of, thread_of, token_counts, translate, turn_end,
    turn_started_id,
};
pub(crate) use limits::{
    permission_request, permission_response, policies, rate_limits_read, sorted_env,
};
pub(crate) use requests::{
    ThreadSettings, initialize_params, thread_fork, thread_resume, thread_start, turn_start,
    turn_steer,
};

#[cfg(test)]
mod tests;
