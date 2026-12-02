mod interrupt;

use std::path::PathBuf;

use crossagents_core::{Agent, AgentId, AgentStatus, NameSource, PermissionPolicy, SessionSpec};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::launch_for;
use super::wire::{self, Flavor, Start};

/// The switches on `config` are read when the launch is built, together.
use crossagents_core::{Agent, AgentId, AgentStatus, NameSource};

fn spec(config: Value) -> SessionSpec {
    let (events, _rx) = mpsc::unbounded_channel();
    SessionSpec {
        agent: Agent {
            id: AgentId::new(),
            name_source: NameSource::Chosen,
            topic: None,
            archived_at: None,
            home: PathBuf::new(),
            name: "ada".into(),
            plugin: "claude".into(),
            driver: Some("claude-native".into()),
            model: None,
            cwd: PathBuf::from("/tmp/ada"),
            config,
            status: AgentStatus::Stopped,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        },
        mcp_servers: vec![],
        permission: PermissionPolicy::Bypass,
        permissions: None,
        command: None,
        instructions: None,
        env: vec![],
        events,
        context_windows: Default::default(),
    }
}

/// An agent that never chose: hooks off, and the launch says so.
#[test]
fn default_config_keeps_hooks_off() {
    let launch = launch_for(&spec(json!({})));
    assert!(!launch.allow_hooks);
    assert_eq!(launch.setting_sources, wire::DEFAULT_SETTING_SOURCES);
    let args = wire::args(&launch, &Start::New("s1".into()), Flavor::Claude);
    assert!(args.iter().any(|a| a == "--settings"), "{args:?}");
}

/// The switch only reads `true`, and only from `allow_hooks`.
#[test]
fn config_allow_hooks_turns_them_on() {
    assert!(launch_for(&spec(json!({ "allow_hooks": true }))).allow_hooks);
    assert!(!launch_for(&spec(json!({ "allow_hooks": false }))).allow_hooks);
    assert!(!launch_for(&spec(json!({ "allow_hooks": "yes" }))).allow_hooks);
}
