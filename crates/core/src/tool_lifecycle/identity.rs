use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids::{AgentId, MessageId};

// These ids are minted at their owning boundary and carried through the evidence stream.
// A retry/replay of the same fact retains the id. None is an authorization credential.
macro_rules! evidence_id {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        #[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(type = "string"))]
        pub struct $name(Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

// Hub-owned live conversation instance, stable across genuine runtime adoption. Opening
// another session, resuming in a new runtime or forking requires a new instance id.
evidence_id!(SessionInstanceId);
// Bridge-owned identity of a single MCP request, stable across transport replay.
// The original JSON-RPC id is scoped to its connection and is distinct from a vendor call id.
evidence_id!(McpRequestId);
// Owned by the actual execution boundary, including executions outside MCP.
evidence_id!(ExecutionId);
// Owned by the single approval request, independent of the vendor's item and RPC ids.
evidence_id!(ApprovalRequestId);

/// An observed vendor tool call. The message identifies the Hub turn to which the
/// protocol call belongs. Adapters must establish that association before making a key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ToolCallKey {
    pub agent_id: AgentId,
    pub session_instance_id: SessionInstanceId,
    pub message_id: MessageId,
    /// Opaque vendor protocol identifier, established by the driver.
    pub vendor_call_id: String,
}

/// Identity of an MCP request, obtained after authenticating its caller. Admission may
/// still refuse the request. A request outside a known driver session has no session
/// instance association.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct McpRequestKey {
    pub agent_id: AgentId,
    pub session_instance_id: Option<SessionInstanceId>,
    pub request_id: McpRequestId,
}

/// The actual execution at the MCP server. Keep admission/request identity and execution
/// identity distinct. Replaying this evidence must never invoke the underlying tool.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct McpExecutionKey {
    pub request: McpRequestKey,
    pub execution_id: ExecutionId,
}

/// Identity of one permission request. An approval may be session-wide or the protocol
/// may omit the turn. Preserve that uncertainty instead of assigning the current message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ApprovalKey {
    pub agent_id: AgentId,
    pub session_instance_id: SessionInstanceId,
    pub message_id: Option<MessageId>,
    pub request_id: ApprovalRequestId,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum RelatedRequest {
    Mcp(McpRequestKey),
    Approval(ApprovalKey),
}

/// Optional, explicit protocol correlation. The request and call remain independent
/// records even when this link exists. A missing link must remain missing until the
/// owning adapter obtains reliable correlation evidence.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(try_from = "LinkFields")]
pub struct ProtocolToolCallLink {
    call: ToolCallKey,
    related: RelatedRequest,
}

impl ProtocolToolCallLink {
    /// The caller must have a protocol relation identifying this exact call, such as an
    /// approval request naming the vendor item. Matching scope is a necessary check,
    /// never sufficient evidence by itself. Tool names, argument hashes, adjacency,
    /// timing, and user-controlled text are not correlation evidence.
    pub fn from_protocol(call: ToolCallKey, related: RelatedRequest) -> Option<Self> {
        let same_scope = match &related {
            RelatedRequest::Mcp(request) => {
                request.agent_id == call.agent_id
                    && request.session_instance_id == Some(call.session_instance_id)
            }
            RelatedRequest::Approval(approval) => {
                approval.agent_id == call.agent_id
                    && approval.session_instance_id == call.session_instance_id
                    && approval
                        .message_id
                        .is_none_or(|message| message == call.message_id)
            }
        };
        same_scope.then_some(Self { call, related })
    }

    pub fn call(&self) -> &ToolCallKey {
        &self.call
    }

    pub fn related(&self) -> &RelatedRequest {
        &self.related
    }
}

// Deserialization also validates the scope invariant. Protocol provenance itself must
// be established by the owner before accepting a link into the evidence stream.
#[derive(Deserialize)]
struct LinkFields {
    call: ToolCallKey,
    related: RelatedRequest,
}

impl TryFrom<LinkFields> for ProtocolToolCallLink {
    type Error = &'static str;

    fn try_from(fields: LinkFields) -> Result<Self, Self::Error> {
        Self::from_protocol(fields.call, fields.related).ok_or("tool call link scope mismatch")
    }
}
