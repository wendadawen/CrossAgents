use crossagents_hub::{HubConfig, Paths, RunningHub};
use reqwest::Client;
use serde_json::json;

mod agents;
mod files_and_images;
mod runs_and_plugins;

pub(super) struct TestHub {
    pub(super) hub: RunningHub,
    pub(super) client: Client,
    pub(super) base: String,
    pub(super) paths: Paths,
    pub(super) _home: tempfile::TempDir,
}

impl TestHub {
    pub(super) async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    /// A hub whose configuration is adjusted before it starts (a plugin's CLI, say).
    pub(super) async fn start_with(adjust: impl FnOnce(&mut HubConfig)) -> Self {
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

    pub(super) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub(super) fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(self.url(path)).bearer_auth(&self.hub.token)
    }

    pub(super) fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .post(self.url(path))
            .bearer_auth(&self.hub.token)
    }

    pub(super) fn delete(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .delete(self.url(path))
            .bearer_auth(&self.hub.token)
    }

    pub(super) async fn create(&self, name: &str) -> reqwest::Response {
        let cwd = self._home.path().display().to_string();
        self.post("/v1/agents")
            .json(&json!({ "name": name, "plugin": "claude", "model": "haiku", "role": "worker", "cwd": cwd }))
            .send()
            .await
            .unwrap()
    }
}
