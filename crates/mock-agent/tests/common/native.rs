//! Real native protocol registrations reused by hosted, approval and review tests.
use super::{MOCK_AGENT, TestHub};
use crossagents_core::DriverKind;
use crossagents_hub::HubConfig;
use crossagents_plugins::PluginConfig;
use serde_json::json;

pub fn codex(config: &mut HubConfig) {
    config.plugins.insert(
        "codex".into(),
        PluginConfig {
            driver: Some(DriverKind::CodexNative),
            native_command: vec![MOCK_AGENT.into(), "app-server".into()],
            ..Default::default()
        },
    );
}

pub fn claude_with(args: &[&str]) -> impl FnOnce(&mut HubConfig) + use<> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    move |config| {
        let mut command = vec![MOCK_AGENT.into(), "stream-json".into()];
        command.extend(args);
        config.plugins.insert(
            "native".into(),
            PluginConfig {
                driver: Some(DriverKind::ClaudeNative),
                native_command: command,
                models: vec!["mock-native".into()],
                ..Default::default()
            },
        );
    }
}

pub fn claude(config: &mut HubConfig) {
    claude_with(&[])(config);
}

impl TestHub {
    pub async fn add_native(&self, name: &str, cwd: &std::path::Path) -> crossagents_core::Agent {
        self.post_expect("/v1/agents", json!({
            "name": name, "plugin": "native", "model": "mock-native", "cwd": cwd.display().to_string()
        }), 201).await.json().await.unwrap()
    }
}
