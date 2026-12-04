use std::sync::Weak;

use crossagents_core::{AgentId, Envelope, MessageSource};

use super::inbox::SteerFailure;
use super::{Runtime, RuntimeInner};
use crate::runtime::stream_rules::Injection;

/// The event pump must keep receiving while the driver acknowledges a steer or interrupt.
/// A matching batch is one message, with the same identity whether steered or queued.
pub(super) async fn inject(
    runtime: Weak<RuntimeInner>,
    id: AgentId,
    generation: u64,
    injections: Vec<Injection>,
) {
    let Some(inner) = runtime.upgrade() else {
        return;
    };
    if injections.is_empty() {
        return;
    }
    let runtime = Runtime { inner };
    tracing::debug!(rules = ?injections.iter().map(|injection| &injection.rule).collect::<Vec<_>>(), "matched stream rules");
    let text = injections
        .iter()
        .map(|injection| injection.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let envelope = Envelope::new(MessageSource::Notice, text);
    let message_id = envelope.id;
    match runtime.steer_stream_rules(id, generation, envelope).await {
        Ok(delivery) => {
            tracing::debug!(%message_id, parent = ?delivery.parent_message_id, "stream rules delivered")
        }
        Err(SteerFailure::Refused { error, .. } | SteerFailure::Unknown { error, .. }) => {
            tracing::warn!(%message_id, %error, "stream rule delivery did not settle successfully");
        }
        Err(SteerFailure::Error(error)) => {
            tracing::debug!(%message_id, %error, "stream rule admission failed");
        }
    }
}
