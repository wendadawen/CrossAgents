mod interrupt;

use std::path::PathBuf;

use crossagents_core::{Agent, AgentId, AgentStatus, NameSource, PermissionPolicy, SessionSpec};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::launch_for;
use super::wire::{self, Flavor, Start};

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

#[test]
fn fork_routes_command_through_shim_unwrapping() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.exe");
    let shim = dir.path().join("claude.cmd");
    std::fs::write(&real, b"").unwrap();
    std::fs::write(&shim, "\"%~dp0\\real.exe\" %*\r\n").unwrap();

    let locator: crate::locate::Locator = toml::from_str(r#"shim = "batch-exe""#).unwrap();
    let cli = crate::locate::Cli::new(vec![], locator, Default::default());
    let mut fork_spec = spec(json!({}));
    fork_spec.command = Some(vec![shim.display().to_string()]);
    assert_eq!(
        super::command_for(&cli, &fork_spec),
        vec![real.display().to_string()]
    );
}
