//! Unified network configuration, real exit-IP probing, and anti-China-direct guard.
//!
//! Settings are kept in `<home>/network.json`:
//! - `default_proxy`: optional Hub-wide default proxy (`None` = auto/system, `"direct"` = force
//!   direct, or an explicit `http(s)://` / `socks5://` URL).
//! - `cn_guard_providers`: providers protected against accidental mainland-China (`CN`) direct
//!   connections (`claude`, `codex`, `antigravity` by default).

pub(crate) mod egress;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_api_types::ExitProbeInfo;
use crossagents_core::CoreError;
use crossagents_drivers::process::{effective_proxy_url, normalize_proxy_url, redact_proxy_url};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

/// Providers with anti-China-direct IP protection enabled by default.
pub(crate) const DEFAULT_CN_GUARD_PROVIDERS: &[&str] = &["claude", "codex", "antigravity"];

/// How long a successful exit-IP probe stays cached per resolved route.
const PROBE_CACHE_TTL: Duration = Duration::from_secs(180);

fn default_cn_guard_vec() -> Vec<String> {
    DEFAULT_CN_GUARD_PROVIDERS
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NetworkConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_proxy: Option<String>,
    #[serde(default = "default_cn_guard_vec")]
    pub cn_guard_providers: Vec<String>,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            default_proxy: None,
            cn_guard_providers: default_cn_guard_vec(),
        }
    }
}

#[derive(Clone)]
struct CachedExitProbe {
    info: ExitProbeInfo,
    observed_at: Instant,
}

pub(crate) struct NetworkService {
    path: Option<PathBuf>,
    enforce_guard: bool,
    config: RwLock<NetworkConfig>,
    probe_cache: Mutex<HashMap<String, CachedExitProbe>>,
}

impl NetworkService {
    /// Reads `<home>/network.json` if present; falls back to defaults.
    pub(crate) fn load(path: PathBuf, enforce_guard: bool) -> Self {
        let config = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<NetworkConfig>(&text).unwrap_or_else(|err| {
                tracing::warn!(path = %path.display(), error = %err, "ignoring malformed network.json");
                NetworkConfig::default()
            }),
            Err(_) => NetworkConfig::default(),
        };
        Self {
            path: Some(path),
            enforce_guard,
            config: RwLock::new(config),
            probe_cache: Mutex::default(),
        }
    }

    /// In-memory configuration with enforcement off, for isolated unit/integration tests.
    pub(crate) fn in_memory() -> Self {
        Self {
            path: None,
            enforce_guard: false,
            config: RwLock::new(NetworkConfig::default()),
            probe_cache: Mutex::default(),
        }
    }

    pub(crate) fn config(&self) -> NetworkConfig {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(crate) fn default_proxy(&self) -> Option<String> {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .default_proxy
            .clone()
    }

    pub(crate) fn cn_guard_enabled(&self, provider: &str) -> bool {
        let needle = provider.trim().to_ascii_lowercase();
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .cn_guard_providers
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&needle))
    }

    /// Updates `default_proxy` and/or `cn_guard_providers` and persists `<home>/network.json`.
    pub(crate) async fn update(
        &self,
        default_proxy: Option<Option<String>>,
        cn_guard_providers: Option<Vec<String>>,
    ) -> Result<NetworkConfig, CoreError> {
        let next_proxy = match &default_proxy {
            Some(inner) => match inner.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => Some(None),
                Some(raw) => {
                    let normalized = normalize_proxy_url(raw).ok_or_else(|| {
                        let redacted = redact_proxy_url(raw);
                        CoreError::InvalidName(format!(
                            "代理地址无效：{redacted:?}（示例：http://127.0.0.1:7890、socks5://127.0.0.1:1080 或 direct）"
                        ))
                    })?;
                    Some(Some(normalized))
                }
            },
            None => None,
        };

        let snapshot = {
            let mut cfg = self.config.write().unwrap_or_else(|p| p.into_inner());
            if let Some(proxy_val) = next_proxy {
                cfg.default_proxy = proxy_val;
            }
            if let Some(providers) = cn_guard_providers {
                let mut clean = Vec::new();
                for item in providers {
                    let normalized = item.trim().to_ascii_lowercase();
                    if !normalized.is_empty() && !clean.contains(&normalized) {
                        clean.push(normalized);
                    }
                }
                cfg.cn_guard_providers = clean;
            }
            cfg.clone()
        };

        if default_proxy.is_some() {
            self.probe_cache.lock().await.clear();
        }

        if let Some(path) = &self.path {
            let bytes = serde_json::to_vec_pretty(&snapshot)
                .map_err(|e| CoreError::Storage(format!("cannot serialize network.json: {e}")))?;
            crate::paths::write_atomic(path, &bytes)
                .map_err(|e| CoreError::Storage(format!("cannot write network.json: {e}")))?;
        }
        Ok(snapshot)
    }

    /// Resolves the explicit proxy setting (`"direct"`, proxy URL, or `None` for auto/system)
    /// for an account or session: explicit account setting beats the Hub default.
    pub(crate) fn effective_proxy_choice(&self, account_proxy: Option<&str>) -> Option<String> {
        if let Some(raw) = account_proxy.map(str::trim).filter(|s| !s.is_empty()) {
            return normalize_proxy_url(raw).or_else(|| Some(raw.to_owned()));
        }
        self.default_proxy()
    }

    /// Resolves the concrete route (`"direct"`, proxy URL, or `None` when auto and no system/env
    /// proxy exists) to probe.
    pub(crate) fn resolve_probe_target(&self, choice: Option<&str>) -> Option<String> {
        match choice.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) if raw.eq_ignore_ascii_case("direct") => Some("direct".to_owned()),
            Some(url) => normalize_proxy_url(url).or_else(|| Some(url.to_owned())),
            None => effective_proxy_url(&[]),
        }
    }

    /// Returns a recent cached exit probe for `choice` without initiating network I/O.
    pub(crate) async fn cached_exit_probe(&self, choice: Option<&str>) -> Option<ExitProbeInfo> {
        let target = self.resolve_probe_target(choice);
        let key = target.as_deref().unwrap_or("<auto>");
        let cache = self.probe_cache.lock().await;
        cache
            .get(key)
            .filter(|entry| entry.observed_at.elapsed() < PROBE_CACHE_TTL)
            .map(|entry| entry.info.clone())
    }

    /// Probes the live public exit IP for `choice`, caching successful responses for 3 minutes
    /// unless `force` is `true`.
    pub(crate) async fn probe_exit_cached(
        &self,
        echo_url: Option<&str>,
        choice: Option<&str>,
        force: bool,
    ) -> ExitProbeInfo {
        let target = self.resolve_probe_target(choice);
        let via_proxy = target.as_deref().is_some_and(|t| t != "direct");
        let cache_key = target.as_deref().unwrap_or("<auto>").to_owned();
        if !force {
            let cache = self.probe_cache.lock().await;
            if let Some(hit) = cache
                .get(&cache_key)
                .filter(|entry| entry.observed_at.elapsed() < PROBE_CACHE_TTL)
            {
                return hit.info.clone();
            }
        }

        let started = Instant::now();
        let (ip, asn, country) = crate::network::egress::probe_exit(echo_url, target.as_deref()).await;
        let latency_ms = ip.is_some().then(|| started.elapsed().as_millis() as u64);
        let error = ip
            .is_none()
            .then(|| "未能探测到公网出口 IP，请检查网络连接或代理端口是否可用".to_owned());
        let info = ExitProbeInfo {
            ip: ip.clone(),
            country,
            asn,
            latency_ms,
            via_proxy,
            checked_at: Some(Utc::now()),
            error,
        };
        if ip.is_some() {
            self.probe_cache.lock().await.insert(
                cache_key,
                CachedExitProbe {
                    info: info.clone(),
                    observed_at: Instant::now(),
                },
            );
        }
        info
    }

    /// Checks real exit IP before opening a session or running self-check for protected
    /// providers (`claude`, `codex`, `antigravity`, or user-selected providers).
    /// Blocks whenever real exit country resolves to mainland China (`CN`), and fails closed
    /// when an explicit proxy cannot be verified (e.g. bad credentials, unreachable port, or dead node).
    pub(crate) async fn enforce_cn_guard(
        &self,
        provider: &str,
        account_label: &str,
        echo_url: Option<&str>,
        choice: Option<&str>,
        explicit_allow_direct: bool,
    ) -> Result<Option<ExitProbeInfo>, CoreError> {
        if !self.enforce_guard || explicit_allow_direct || !self.cn_guard_enabled(provider) {
            return Ok(None);
        }
        let probe = self.probe_exit_cached(echo_url, choice, false).await;
        if probe
            .country
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("CN"))
        {
            let ip = probe.ip.as_deref().unwrap_or("未知");
            return Err(CoreError::Conflict(format!(
                "防国内 IP 直连保护已拦截：当前检测到 {account_label} 的真实出口 IP 为 {ip}（中国大陆），\
                 为防止账号风险已阻止启动 {provider}。请前往「设置 → 代理」配置海外代理，或关闭 {provider} 的防国内 IP 保护。"
            )));
        }
        if probe.ip.is_none()
            && crossagents_drivers::process::is_explicit_proxy_url(choice)
        {
            let redacted = choice.map(redact_proxy_url).unwrap_or_default();
            return Err(CoreError::Conflict(format!(
                "代理出口验证失败：{account_label} 配置的代理（{redacted}）无法探测到公网出口 IP，\
                 为防直连泄露已阻止启动 {provider}。请前往「设置 → 代理」确认代理端口、账密及上游节点连通性。"
            )));
        }
        Ok(Some(probe))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_cn_guard_covers_claude_codex_and_antigravity() {
        let net = NetworkService::in_memory();
        assert!(net.cn_guard_enabled("claude"));
        assert!(net.cn_guard_enabled("codex"));
        assert!(net.cn_guard_enabled("antigravity"));
        assert!(!net.cn_guard_enabled("codebuddy"));
        assert!(!net.cn_guard_enabled("cursor"));
        assert!(!net.cn_guard_enabled("custom"));
    }

    #[tokio::test]
    async fn account_override_beats_hub_default_and_persists_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("network.json");
        let net = NetworkService::load(file.clone(), true);

        let updated = net
            .update(
                Some(Some("127.0.0.1:7890".into())),
                Some(vec!["claude".into(), "codex".into(), "ANTIGRAVITY".into()]),
            )
            .await
            .unwrap();
        assert_eq!(
            updated.default_proxy.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            net.effective_proxy_choice(None).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            net.effective_proxy_choice(Some("direct")).as_deref(),
            Some("direct")
        );
        assert_eq!(
            net.effective_proxy_choice(Some("socks5://127.0.0.1:1080"))
                .as_deref(),
            Some("socks5://127.0.0.1:1080")
        );

        let reloaded = NetworkService::load(file, true);
        assert_eq!(
            reloaded.default_proxy().as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(reloaded.cn_guard_enabled("antigravity"));
    }
}
