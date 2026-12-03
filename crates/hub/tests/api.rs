//! Integration tests of the local API against a real hub on a random port.

use crossagents_hub::{HubConfig, Paths, RunningHub};
use reqwest::Client;
use serde_json::json;

#[path = "api/agents.rs"]
mod agents;
#[path = "api/files_and_images.rs"]
mod files_and_images;
#[path = "api/runs_and_plugins.rs"]
mod runs_and_plugins;
#[path = "api/works.rs"]
mod works;

pub(crate) struct TestHub {
    pub(crate) hub: RunningHub,
    pub(crate) client: Client,
    pub(crate) base: String,
    pub(crate) paths: Paths,
    pub(crate) _home: tempfile::TempDir,
}

impl TestHub {
    pub(crate) async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    /// A hub whose configuration is adjusted before it starts (a plugin's CLI, say).
    pub(crate) async fn start_with(adjust: impl FnOnce(&mut HubConfig)) -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::new(home.path());
        let mut config = HubConfig::new(paths.clone(), 0);
        adjust(&mut config);
        let hub = crossagents_hub::start(config).await.unwrap();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client: Client::new(),
            base,
            paths,
            _home: home,
        }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub(crate) fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(self.url(path)).bearer_auth(&self.hub.token)
    }

    pub(crate) fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .post(self.url(path))
            .bearer_auth(&self.hub.token)
    }

    pub(crate) fn delete(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .delete(self.url(path))
            .bearer_auth(&self.hub.token)
    }

    pub(crate) async fn create_team(&self, name: &str) -> reqwest::Response {
        let cwd = self._home.path().display().to_string();
        self.post("/v1/team-agents")
            .json(&json!({ "name": name, "plugin": "claude", "model": "haiku", "cwd": cwd }))
            .send().await.unwrap()
    }

    pub(crate) async fn create(&self, name: &str) -> reqwest::Response {
        let cwd = self._home.path().display().to_string();
        self.post("/v1/agents")
            .json(&json!({ "name": name, "plugin": "claude", "model": "haiku", "cwd": cwd }))
            .send()
            .await
            .unwrap()
    }
}
