//! Integration tests of the local API against a real hub on a random port.

use crossagents_hub::{HubConfig, Paths, RunningHub};
use reqwest::Client;
use serde_json::{Value, json};

#[path = "api/accounts.rs"]
mod accounts;
#[path = "api/agents.rs"]
mod agents;
#[path = "api/files_and_images.rs"]
mod files_and_images;
#[path = "api/runs_and_plugins.rs"]
mod runs_and_plugins;
#[path = "api/work_admission.rs"]
mod work_admission;
#[path = "api/work_permissions.rs"]
mod work_permissions;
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

    /// Registers an additional advertised plugin for API-only tests. No child is launched.
    pub(crate) async fn start_with_registered_mock() -> Self {
        Self::start_with(|config| {
            config.plugins.insert(
                "mock".into(),
                crossagents_plugins::PluginConfig {
                    command: vec!["crossagents-test-no-such-cli".into()],
                    models: vec!["mock-opus".into(), "mock-haiku".into()],
                    ..Default::default()
                },
            );
        })
        .await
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

    pub(crate) async fn get_json(&self, path: &str) -> serde_json::Value {
        self.get(path).send().await.unwrap().json().await.unwrap()
    }

    pub(crate) async fn post_json(&self, path: &str, body: serde_json::Value) -> serde_json::Value {
        self.post(path)
            .json(&body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    pub(crate) async fn post_expect(
        &self,
        path: &str,
        body: serde_json::Value,
        status: u16,
    ) -> reqwest::Response {
        let response = self.post(path).json(&body).send().await.unwrap();
        assert_eq!(
            response.status(),
            status,
            "{path}: {}",
            response.text().await.unwrap()
        );
        response
    }

    pub(crate) async fn create_team(&self, name: &str) -> reqwest::Response {
        let cwd = self._home.path().display().to_string();
        self.post("/v1/team-agents")
            .json(&json!({ "name": name, "plugin": "claude", "model": "haiku", "cwd": cwd }))
            .send()
            .await
            .unwrap()
    }

    /// Staged fixture session for admission-only contracts; its registered CLI never runs.
    pub(crate) async fn create_staged_mock(
        &self,
        name: &str,
        team: bool,
    ) -> crossagents_core::Agent {
        self.post_expect(
            if team {
                "/v1/team-agents"
            } else {
                "/v1/agents"
            },
            json!({
                "name": name, "plugin": "mock", "model": "mock-haiku", "cwd": self._home.path()
            }),
            201,
        )
        .await
        .json()
        .await
        .unwrap()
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

pub(crate) struct RoundHub {
    pub(crate) hub: RunningHub,
    pub(crate) client: Client,
    pub(crate) token: String,
    pub(crate) base: String,
}

impl RoundHub {
    pub(crate) fn from_parts(hub: RunningHub, client: Client) -> Self {
        let token = hub.token.clone();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client,
            token,
            base,
        }
    }

    pub(crate) async fn get(&self, path: &str) -> Value {
        let resp = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{path} -> {status} {text}");
        serde_json::from_str(&text).unwrap()
    }

    pub(crate) async fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        bearer: &str,
    ) -> Value {
        let url = format!("{}{path}", self.base);
        let call = match method {
            "POST" => self.client.post(url),
            "DELETE" => self.client.delete(url),
            _ => panic!("unsupported {method}"),
        };
        let call = call.bearer_auth(bearer);
        let resp = match body {
            Some(body) => call.json(&body).send().await.unwrap(),
            None => call.send().await.unwrap(),
        };
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{method} {path} -> {status} {text}");
        if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap()
        }
    }
}
