//! Shared assertions use the actual JSON transcript wire representation.
use crossagents_core::{AgentId, Event, EventKind};
use serde_json::Value;

pub fn turns(transcript: &Value) -> Vec<&Value> {
    transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["kind"] == "turn")
        .collect()
}

pub fn text(turn: &Value) -> String {
    turn["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["type"] == "output" && item["stream"] == "text")
        .map(|item| item["text"].as_str().unwrap())
        .collect()
}

pub fn agent_output(events: &[Event], agent: AgentId) -> String {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::AgentOutput { id, text, .. } if *id == agent => Some(text.as_str()),
            _ => None,
        })
        .collect()
}
