use chrono::Utc;
use uuid::Uuid;

use super::*;
use crate::ids::{AgentId, RunId, TaskId};

#[test]
fn serializes_flat_with_type_and_data() {
    let event = Event {
        seq: 7,
        id: Uuid::now_v7(),
        ts: Utc::now(),
        schema: EVENT_SCHEMA_VERSION,
        kind: EventKind::AgentRemoved {
            id: AgentId::new(),
            name: "alice".into(),
        },
    };
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["type"], "agent.removed");
    assert_eq!(value["data"]["name"], "alice");
    assert_eq!(value["seq"], 7);
    assert_eq!(serde_json::from_value::<Event>(value).unwrap(), event);
}

#[test]
fn type_name_matches_serde() {
    let kinds = [
        EventKind::HubStarted {
            version: "0".into(),
        },
        EventKind::HubStopping,
        EventKind::AgentToolUsed {
            id: AgentId::new(),
            tool: "task_complete".into(),
            ok: true,
        },
        EventKind::AgentPromptViaFile { id: AgentId::new() },
        EventKind::TaskReworkSession {
            run_id: RunId::new(),
            id: TaskId::new(),
            key: "a".into(),
            agent: AgentId::new(),
            context_tokens: 280_000,
            threshold: 150_000,
        },
        EventKind::AgentRound {
            id: AgentId::new(),
            message_ids: vec![],
            sources: vec![RoundSource::Reminder],
            notices: vec![RoundNotice {
                line: "check".into(),
                class: crate::NoticeClass::Decide,
            }],
            tokens: None,
            tools: vec![],
            decided: false,
            prompt_via_file: false,
        },
    ];
    for kind in kinds {
        let value = serde_json::to_value(&kind).unwrap();
        assert_eq!(value["type"], kind.type_name());
    }
}
