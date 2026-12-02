//! Auto-discovery of relay / custom API `/v1/models` endpoints.
//!
//! Queries OpenAI-compatible and Anthropic-compatible model listing endpoints while
//! honoring the account's proxy and fail-closed egress policy, then merges discovered
//! model IDs with any manually configured `AccountApi::models` overrides.

use std::collections::HashSet;
use std::time::Duration;

use crossagents_core::{
    Account, AccountApi, AccountStatus, DataSource, EgressPolicy, ModelInfo, read_api_key,
};
use reqwest::StatusCode;
use serde_json::Value;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(8);
const USER_AGENT: &str = concat!("crossagents/", env!("CARGO_PKG_VERSION"));

/// Builds candidate model-listing URLs for a relay `base_url`:
/// - trims whitespace and trailing `/`
/// - if ending with `/v1` (case-insensitive), queries `{base}/models`
/// - otherwise queries `{base}/v1/models` first and falls back to `{base}/models` on 404.
pub fn model_discovery_urls(base_url: &str) -> Vec<String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Vec::new();
    }
    let ends_with_v1 = base
        .rsplit('/')
        .next()
        .is_some_and(|seg| seg.eq_ignore_ascii_case("v1"));
    if ends_with_v1 {
        vec![format!("{base}/models")]
    } else {
        vec![format!("{base}/v1/models"), format!("{base}/models")]
    }
}

/// Parses OpenAI `{ "data": [{ "id": "..." }] }`, Anthropic `{ "data": [...] }`,
/// `{ "models": [...] }`, or string/object arrays into deduplicated model IDs.
pub fn parse_models_payload(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let items = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array))
        .or_else(|| value.as_array());
    for item in items.into_iter().flatten() {
        let id = match item {
            Value::String(s) => Some(s.as_str()),
            Value::Object(map) => map
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| map.get("name").and_then(Value::as_str))
                .or_else(|| map.get("slug").and_then(Value::as_str)),
            _ => None,
        };
        if let Some(id) = id.map(str::trim).filter(|s| !s.is_empty())
            && seen.insert(id.to_owned())
        {
            out.push(id.to_owned());
        }
    }
    out
}

/// Returns whether `model_id` clearly belongs to another CLI's protocol for `plugin`
/// (e.g. OpenAI/Codex models under `claude`, or Anthropic `claude-*` models under `codex`),
/// so default selection can avoid incompatible models without hiding them from `all_models`.
pub fn is_cross_protocol_mismatch(plugin: &str, model_id: &str) -> bool {
    let id = model_id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return false;
    }
    match plugin {
        "claude" => [
            "gpt-",
            "o1",
            "o3",
            "o4",
            "codex",
            "chatgpt-",
            "text-embedding",
            "whisper",
            "tts-",
            "dall-e",
        ]
        .iter()
        .any(|prefix| id.starts_with(prefix)),
        "codex" => id.starts_with("claude-"),
        _ => false,
    }
}

/// Merges manually listed `api.models` overrides with server-discovered models,
/// preserving order and removing duplicates/blank entries.
pub fn merge_discovered_models(manual: &[String], discovered: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in manual.iter().chain(discovered.iter()) {
        let trimmed = id.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

async fn discovery_http_client(
    api: &AccountApi,
    proxy: Option<&str>,
    egress: Option<EgressPolicy>,
) -> Result<reqwest::Client, String> {
    let trimmed_proxy = proxy.map(str::trim).filter(|s| !s.is_empty());
    if api.is_loopback() && trimmed_proxy.is_none() {
        return crate::http_client_direct(DISCOVERY_TIMEOUT, Some(USER_AGENT));
    }
    crate::http_client_for_egress_async(
        proxy,
        egress.unwrap_or(EgressPolicy::AllowDirect),
        DISCOVERY_TIMEOUT,
        Some(USER_AGENT),
    )
    .await
}

/// Auto-discovers available models from an [`AccountApi`] endpoint (without an API key
/// header unless [`discover_api_models_with_key`] is used), honoring `proxy` and merging
/// `api.models`.
pub async fn discover_api_models(
    api: &AccountApi,
    proxy: Option<&str>,
) -> Result<Vec<String>, String> {
    discover_api_models_with_key(api, None, proxy, None).await
}

/// Auto-discovers available models from an [`AccountApi`] endpoint with optional API key,
/// proxy, and egress policy, merging any manually listed `api.models`.
pub async fn discover_api_models_with_key(
    api: &AccountApi,
    api_key: Option<&str>,
    proxy: Option<&str>,
    egress: Option<EgressPolicy>,
) -> Result<Vec<String>, String> {
    let urls = model_discovery_urls(&api.base_url);
    if urls.is_empty() {
        return Err("中转地址为空".to_owned());
    }
    let http = discovery_http_client(api, proxy, egress).await?;
    let key = api_key.map(str::trim).filter(|k| !k.is_empty());
    let mut last_status = None;

    for (idx, url) in urls.iter().enumerate() {
        let mut req = http.get(url).header("anthropic-version", "2023-06-01");
        if let Some(key) = key {
            req = req.bearer_auth(key).header("x-api-key", key);
        }
        let response = req
            .send()
            .await
            .map_err(|e| format!("请求 {url} 失败：{}", e.without_url()))?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND && idx + 1 < urls.len() {
            last_status = Some(status);
            continue;
        }
        if !status.is_success() {
            return Err(format!("请求 {url} 返回 HTTP {status}"));
        }
        let payload: Value = response
            .json()
            .await
            .map_err(|e| format!("解析 {url} 模型列表失败：{e}"))?;
        let discovered = parse_models_payload(&payload);
        return Ok(merge_discovered_models(&api.models, &discovered));
    }

    Err(format!(
        "模型列表接口返回 HTTP {}",
        last_status
            .map(|s| s.to_string())
            .unwrap_or_else(|| "404".to_owned())
    ))
}

/// What a relay / API account reads as. `None` for an account with a login of its own.
///
/// "Logged in" only means a key is stored; a relay has no plan and no quota to read, and the
/// note says so. Nothing here asks the vendor, so nothing leaves the machine.
pub(crate) fn api_status(account: &Account) -> Option<AccountStatus> {
    let api = account.api.as_ref()?;
    let key_set = read_api_key(&account.home).is_some();
    let place = api.host().unwrap_or_else(|| "（地址无法识别）".to_owned());
    let note = if key_set {
        format!("中转账号（{place}）：没有套餐和额度信息，「已登录」只表示已设置密钥")
    } else {
        format!("中转账号（{place}）：还没有设置密钥")
    };
    Some(AccountStatus {
        logged_in: key_set,
        auth_mode: Some("api_key".to_owned()),
        email: None,
        plan: None,
        subscription_until: None,
        rate_limits: Vec::new(),
        limit_reached: false,
        credits: None,
        limits: Vec::new(),
        reset_credits: Vec::new(),
        source: Some(DataSource::Snapshot),
        as_of: Some(chrono::Utc::now()),
        note: Some(note),
        login_unknown: false,
    })
}

/// Discovers models for a relay [`Account`], falling back to manually configured
/// `api.models` if live `/models` discovery fails. Returns `None` for non-relay accounts.
pub(crate) async fn account_api_models(account: &Account) -> Option<Vec<ModelInfo>> {
    let api = account.api.as_ref()?;
    let key = read_api_key(&account.home);
    let ids = match discover_api_models_with_key(
        api,
        key.as_deref(),
        account.proxy.as_deref(),
        account.egress,
    )
    .await
    {
        Ok(ids) => ids,
        Err(err) => {
            tracing::debug!(
                account = %account.id,
                "relay model discovery fell back to manual list: {err}"
            );
            merge_discovered_models(&api.models, &[])
        }
    };
    Some(
        ids.into_iter()
            .map(|id| ModelInfo {
                name: id.clone(),
                description: None,
                context_window: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: None,
                id,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn flags_cross_protocol_model_mismatches_for_claude_and_codex() {
        for model in [
            "gpt-5",
            "GPT-4.1",
            "o1-mini",
            "o3",
            "o4-mini",
            "codex-mini-latest",
            "chatgpt-4o-latest",
            "text-embedding-3-large",
            "whisper-1",
            "tts-1",
            "dall-e-3",
        ] {
            assert!(
                is_cross_protocol_mismatch("claude", model),
                "expected claude mismatch for {model}"
            );
            assert!(
                !is_cross_protocol_mismatch("codex", model),
                "expected codex match for {model}"
            );
        }
        for model in ["claude-sonnet-4", "Claude-Opus-4-5", "claude-haiku-4-5"] {
            assert!(
                !is_cross_protocol_mismatch("claude", model),
                "expected claude match for {model}"
            );
            assert!(
                is_cross_protocol_mismatch("codex", model),
                "expected codex mismatch for {model}"
            );
        }
        assert!(!is_cross_protocol_mismatch("claude", "glm-5"));
        assert!(!is_cross_protocol_mismatch("antigravity", "gpt-oss-120b"));
    }

    #[test]
    fn normalizes_base_url_for_model_discovery() {
        assert_eq!(
            model_discovery_urls("https://relay.example.com/v1"),
            ["https://relay.example.com/v1/models"]
        );
        assert_eq!(
            model_discovery_urls(" https://relay.example.com/v1/ "),
            ["https://relay.example.com/v1/models"]
        );
        assert_eq!(
            model_discovery_urls("https://relay.example.com/anthropic/"),
            [
                "https://relay.example.com/anthropic/v1/models",
                "https://relay.example.com/anthropic/models",
            ]
        );
        assert_eq!(
            model_discovery_urls("https://vm2api.example.com"),
            [
                "https://vm2api.example.com/v1/models",
                "https://vm2api.example.com/models",
            ]
        );
        assert!(model_discovery_urls("   ").is_empty());
    }

    #[test]
    fn parses_openai_anthropic_models_and_string_arrays() {
        assert_eq!(
            parse_models_payload(&json!({
                "object": "list",
                "data": [
                    { "id": "claude-sonnet-4-5", "object": "model" },
                    { "id": "gpt-5.2", "object": "model" },
                    { "id": "claude-sonnet-4-5" },
                    { "id": "" }
                ]
            })),
            ["claude-sonnet-4-5", "gpt-5.2"]
        );
        assert_eq!(
            parse_models_payload(&json!({
                "models": [
                    { "id": "m-a" },
                    { "name": "m-b" },
                    "m-c"
                ]
            })),
            ["m-a", "m-b", "m-c"]
        );
        assert_eq!(
            parse_models_payload(&json!(["gpt-4.1", "claude-opus-4-1", "gpt-4.1"])),
            ["gpt-4.1", "claude-opus-4-1"]
        );
        assert!(parse_models_payload(&json!({})).is_empty());
    }

    #[test]
    fn merges_and_deduplicates_manual_and_discovered_models_preserving_order() {
        let manual = vec![
            " custom-alias ".into(),
            "claude-sonnet-4-5".into(),
            "".into(),
            "custom-alias".into(),
        ];
        let discovered = vec![
            "claude-sonnet-4-5".into(),
            "gpt-5.2".into(),
            "claude-opus-4-5".into(),
        ];
        assert_eq!(
            merge_discovered_models(&manual, &discovered),
            [
                "custom-alias",
                "claude-sonnet-4-5",
                "gpt-5.2",
                "claude-opus-4-5"
            ]
        );
    }

    #[tokio::test]
    async fn discovers_models_with_404_fallback_and_auth_headers_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut seen_paths = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or_default().to_owned();
                let path = first_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                seen_paths.push(path.clone());
                let lower = req.to_ascii_lowercase();
                assert!(lower.contains("authorization: bearer sk-secret"));
                assert!(lower.contains("x-api-key: sk-secret"));
                assert!(lower.contains("anthropic-version: 2023-06-01"));

                let resp = if path == "/relay/v1/models" {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                } else {
                    let body = r#"{"data":[{"id":"claude-opus-4-5"},{"id":"gpt-5.2"}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                stream.write_all(resp.as_bytes()).await.unwrap();
            }
            seen_paths
        });

        let api = AccountApi {
            base_url: format!("http://{addr}/relay"),
            key_hint: Some("cret".into()),
            models: vec!["manual-first".into(), "gpt-5.2".into()],
        };
        let discovered = discover_api_models_with_key(&api, Some("sk-secret"), None, None)
            .await
            .unwrap();
        assert_eq!(discovered, ["manual-first", "gpt-5.2", "claude-opus-4-5"]);
        let paths = server.await.unwrap();
        assert_eq!(paths, ["/relay/v1/models", "/relay/models"]);
    }

    #[tokio::test]
    async fn proxy_only_egress_refuses_direct_discovery_for_remote_relay() {
        let api = AccountApi {
            base_url: "https://relay.example.com/v1".into(),
            key_hint: None,
            models: vec![],
        };
        let err = discover_api_models_with_key(
            &api,
            Some("sk-test"),
            Some("direct"),
            Some(EgressPolicy::ProxyOnly),
        )
        .await
        .unwrap_err();
        assert!(err.contains("proxy_only"), "{err}");
    }
}
