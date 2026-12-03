use std::time::Duration;

use crossagents_core::{AgentId, EventBus, EventKind, OutputStream};

use super::publish;

pub(super) const FLUSH_INTERVAL: Duration = Duration::from_millis(32);
const IMMEDIATE_FLUSH_BYTES: usize = 256;

// Flush accumulated tool output without dropping bytes from the durable event log.
const TOOL_FLUSH_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stream {
    Output(OutputStream),
    Tool(String),
}

/// Joins streamed text into fewer events while flushing leading tokens promptly.
#[derive(Default)]
pub(super) struct Coalescer {
    buffer: Option<(Stream, String)>,
    last_flush: Option<tokio::time::Instant>,
}

impl Coalescer {
    pub(super) async fn push(&mut self, bus: &EventBus, id: AgentId, stream: Stream, text: String) {
        match &mut self.buffer {
            Some((current, buf)) if *current == stream => buf.push_str(&text),
            _ => {
                self.flush(bus, id).await;
                self.buffer = Some((stream, text));
            }
        }
        let should_flush = self
            .buffer
            .as_ref()
            .is_some_and(|(stream, text)| match stream {
                Stream::Output(_) => {
                    text.len() >= IMMEDIATE_FLUSH_BYTES
                        || self
                            .last_flush
                            .is_none_or(|t| t.elapsed() >= FLUSH_INTERVAL)
                }
                Stream::Tool(_) => text.len() >= TOOL_FLUSH_BYTES,
            });
        if should_flush {
            self.flush(bus, id).await;
        }
    }

    pub(super) async fn flush(&mut self, bus: &EventBus, id: AgentId) {
        let Some((stream, text)) = self.buffer.take() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.last_flush = Some(tokio::time::Instant::now());
        let kind = match stream {
            Stream::Output(stream) => EventKind::AgentOutput { id, stream, text },
            Stream::Tool(tool_call_id) => EventKind::AgentToolOutput {
                id,
                tool_call_id,
                text,
            },
        };
        publish(bus, kind).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossagents_store_sqlite::SqliteStore;

    use super::*;

    #[tokio::test]
    async fn command_output_is_preserved_in_sqlite_and_live_events() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.sqlite");
        let id = AgentId::new();
        let store = Arc::new(SqliteStore::open(&path).await.unwrap());
        let bus = EventBus::new(store);
        let mut receiver = bus.subscribe();
        let mut coalescer = Coalescer::default();
        let stream = Stream::Tool("command".into());
        let chunks = ["头".repeat(25_000), "尾部\n".to_owned()];
        for chunk in &chunks {
            coalescer
                .push(&bus, id, stream.clone(), chunk.clone())
                .await;
        }
        coalescer.flush(&bus, id).await;
        let live: Vec<_> = std::iter::from_fn(|| receiver.try_recv().ok()).collect();
        let output = |events: &[crossagents_core::Event]| -> String {
            events
                .iter()
                .filter_map(|event| match &event.kind {
                    EventKind::AgentToolOutput {
                        tool_call_id, text, ..
                    } if tool_call_id == "command" => Some(text.as_str()),
                    _ => None,
                })
                .collect()
        };
        assert!(output(&live) == chunks.concat(), "live output lost bytes");
        drop(bus);
        let reopened = EventBus::new(Arc::new(SqliteStore::open(&path).await.unwrap()));
        let saved = reopened.store().events_since(0, 100).await.unwrap();
        assert!(
            output(&saved) == chunks.concat(),
            "persistent output lost bytes"
        );
    }
}
