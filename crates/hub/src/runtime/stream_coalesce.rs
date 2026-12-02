use std::collections::HashMap;
use std::time::Duration;

use crossagents_core::{AgentId, EventBus, EventKind, OutputStream};

use super::publish;

pub(super) const FLUSH_INTERVAL: Duration = Duration::from_millis(32);
const IMMEDIATE_FLUSH_BYTES: usize = 256;

/// Live output of one tool call kept in the event log; the rest is dropped (the call's
/// detail still carries the tail of it).
const TOOL_OUTPUT_LIMIT: usize = 64 * 1024;
/// Output kept in a tool call's detail.
pub(super) const DETAIL_OUTPUT_LIMIT: usize = 32 * 1024;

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
    /// Bytes of live output published per tool call.
    tool_bytes: HashMap<String, usize>,
}

impl Coalescer {
    pub(super) async fn push(&mut self, bus: &EventBus, id: AgentId, stream: Stream, text: String) {
        let is_output = matches!(stream, Stream::Output(_));
        let text = match &stream {
            Stream::Tool(call) => {
                let used = self.tool_bytes.entry(call.clone()).or_default();
                let room = TOOL_OUTPUT_LIMIT.saturating_sub(*used);
                if room == 0 {
                    return;
                }
                let text = head(text, room);
                *used += text.len();
                text
            }
            Stream::Output(_) => text,
        };
        match &mut self.buffer {
            Some((current, buf)) if *current == stream => buf.push_str(&text),
            _ => {
                self.flush(bus, id).await;
                self.buffer = Some((stream, text));
            }
        }
        let should_flush = is_output
            && self.buffer.as_ref().is_some_and(|(_, b)| {
                b.len() >= IMMEDIATE_FLUSH_BYTES
                    || self.last_flush.is_none_or(|t| t.elapsed() >= FLUSH_INTERVAL)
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

/// At most `limit` bytes from the start of `text`, cut at a character boundary.
fn head(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// At most `limit` bytes from the end of `text`, marked when something was cut.
pub(super) fn tail(text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!(
        "…（前面省略 {start} 字节）\n{}",
        &text[start..]
    )
}
