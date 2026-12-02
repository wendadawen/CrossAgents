use std::collections::BTreeMap;

use chrono::Utc;
use crossagents_api_types::{EgressFingerprint, ExitProbeInfo};
use crossagents_core::{
    Account, Agent, AgentId, CoreError, EgressPolicy, EventKind, HumanItem, HumanItemKind,
    HumanItemStatus,
};

use super::{Accounts, EgressSettings};

impl Accounts {
    /// Updates an account's proxy override and/or egress policy, refreshes its live status,
    /// and probes the selected exit in the background so the account's exit row updates.
    pub(crate) async fn update_egress(
        &self,
        id: &str,
        proxy: Option<Option<String>>,
        egress: Option<Option<EgressPolicy>>,
    ) -> Result<Account, CoreError> {
        let mut account = self.store().get_account(id).await?;
        if let Some(next_proxy) = proxy {
            account.proxy = match next_proxy.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => None,
                Some(raw) => Some(
                    crossagents_drivers::process::normalize_proxy_url(raw).ok_or_else(|| {
                        let redacted = crossagents_drivers::process::redact_proxy_url(raw);
                        CoreError::InvalidName(format!(
                            "proxy address {redacted:?} (expected \"direct\", http://host:port or socks5://host:port)"
                        ))
                    })?,
                ),
            };
        }
        if let Some(next_egress) = egress {
            account.egress = next_egress;
        }
        self.store().update_account(&account).await?;
        self.statuses.lock().unwrap().remove(id);
        self.invalidate_model_reads(id);
        if let Ok(provider) = self.provider(&account.provider).cloned() {
            provider.forget_status(&self.with_effective_proxy(&account));
            self.refresh_models(account.clone(), provider.clone());
            self.refresh_status(account.clone(), provider);
        }
        let store = self.store().clone();
        let bus = self.bus.clone();
        let echo_url = self.fingerprint_settings.echo_url.clone();
        let effective_choice = self.effective_proxy_for(&account);
        let network = self.network.clone();
        let account_id = account.id.clone();
        let via_proxy_map = self.fingerprint_proxy.clone();
        tokio::spawn(async move {
            let info = network
                .probe_exit_cached(echo_url.as_deref(), effective_choice.as_deref(), true)
                .await;
            {
                let mut states = via_proxy_map.lock().unwrap();
                states.insert(account_id.clone(), info.via_proxy);
            }
            if info.ip.is_some() {
                let record = crossagents_core::EgressRecord {
                    account: account_id.clone(),
                    egress_ip: info.ip,
                    asn: info.asn,
                    country: info.country,
                    at: Utc::now(),
                };
                let _ = store.insert_egress_record(&record).await;
            }
            let _ = bus
                .publish(EventKind::AccountUpdated {
                    id: account_id.clone(),
                })
                .await;
            let _ = bus
                .publish(EventKind::AccountQuotaUpdated { id: account_id })
                .await;
        });
        Ok(account)
    }

    /// The latest observation, without assuming an unknown proxy state survived a restart.
    pub(crate) async fn fingerprint(&self, account: &str) -> Option<EgressFingerprint> {
        let rows = self.store().list_egress_records(account).await.ok()?;
        let latest = rows.last()?;
        let changed_at = rows
            .iter()
            .rev()
            .take_while(|r| r.egress_ip == latest.egress_ip)
            .last()
            .map(|r| r.at);
        Some(EgressFingerprint {
            ip: latest.egress_ip.clone(),
            asn: latest.asn.clone(),
            country: latest.country.clone(),
            via_proxy: self.fingerprint_proxy.lock().unwrap().get(account).copied(),
            changed_at,
        })
    }

    /// Called after account and project environments are merged, before starting a session.
    pub(crate) async fn check_fingerprint(
        &self,
        agent: &Agent,
        env: &[(String, String)],
    ) -> Result<(), CoreError> {
        let Some(account) = self.account_for(agent).await else {
            return Ok(());
        };
        let proxy = crossagents_drivers::process::effective_proxy_url(env);
        let has_external_bypass = |raw: &str| {
            raw.split(',').any(|entry| {
                let trimmed = entry.trim();
                !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case("localhost")
                    && trimmed != "127.0.0.1"
                    && trimmed != "::1"
                    && trimmed != "[::1]"
            })
        };
        let env_no_proxy: Vec<&str> = env
            .iter()
            .filter(|(key, value)| key.eq_ignore_ascii_case("NO_PROXY") && !value.is_empty())
            .map(|(_, value)| value.as_str())
            .collect();
        let no_proxy = if !env_no_proxy.is_empty() {
            env_no_proxy.into_iter().any(has_external_bypass)
        } else {
            ["NO_PROXY", "no_proxy"].iter().any(|key| {
                std::env::var(key)
                    .ok()
                    .is_some_and(|value| !value.is_empty() && has_external_bypass(&value))
            })
        };
        let certain_proxy = EgressPolicy::from_env(env)
            .unwrap_or_else(|| EgressPolicy::default_for_provider(&agent.plugin))
            == EgressPolicy::ProxyOnly
            && !no_proxy;
        let _guard = self.fingerprint_lock.lock().await;
        {
            let mut states = self.fingerprint_proxy.lock().unwrap();
            if proxy.is_none() {
                states.insert(account.clone(), false);
            } else if certain_proxy {
                states.insert(account.clone(), true);
            } else {
                states.remove(&account);
            }
        }
        let (ip, asn, country) = match (
            &self.fingerprint_settings.echo_url,
            proxy.as_deref().filter(|_| certain_proxy),
        ) {
            (Some(url), Some(proxy)) => lookup_fingerprint(url, proxy).await.unwrap_or_default(),
            _ => Default::default(),
        };
        let record = crossagents_core::EgressRecord {
            account: account.clone(),
            egress_ip: ip,
            asn,
            country,
            at: Utc::now(),
        };
        self.apply_fingerprint(agent.id, record).await
    }

    pub(super) async fn apply_fingerprint(
        &self,
        agent_id: AgentId,
        mut record: crossagents_core::EgressRecord,
    ) -> Result<(), CoreError> {
        if record.asn.is_none() {
            record.country = None;
        }
        if record.egress_ip.is_none() && record.asn.is_none() && record.country.is_none() {
            return Ok(());
        }
        let account = &record.account;
        let history = self
            .store()
            .list_egress_records(account)
            .await
            .unwrap_or_default();
        let previous_country_record = history.iter().rev().find(|r| r.country.is_some());
        let previous_country = previous_country_record.and_then(|r| r.country.as_deref());
        let country_changed = record.asn.is_some()
            && previous_country
                .zip(record.country.as_deref())
                .is_some_and(|(a, b)| a != b);
        if country_changed && self.fingerprint_settings.block_country_change {
            let text = format!(
                "账号 {account} 的出口国家从 {} 变为 {}（IP {}）。确认后重试启动。",
                previous_country.unwrap(),
                record.country.as_deref().unwrap(),
                record.egress_ip.as_deref().unwrap_or("unknown")
            );
            let existing = self
                .store()
                .list_human_items(false)
                .await
                .unwrap_or_default()
                .into_iter()
                .rev()
                .find(|i| {
                    i.text == text
                        && i.kind == HumanItemKind::Question
                        && previous_country_record.is_some_and(|r| i.created_at > r.at)
                });
            let approved = existing.as_ref().is_some_and(|i| {
                i.status == HumanItemStatus::Answered && i.answer.as_deref() == Some("允许")
            });
            if !approved {
                if existing
                    .as_ref()
                    .is_none_or(|i| i.status != HumanItemStatus::Open)
                {
                    let item = fingerprint_item(agent_id, text.clone(), true);
                    if self.store().put_human_item(&item).await.is_ok() {
                        let _ = self.bus.publish(EventKind::HumanAsked { item }).await;
                    }
                }
                self.egress_blocks
                    .lock()
                    .unwrap()
                    .insert(account.clone(), text);
                return Err(CoreError::Agent(
                    "出口国家已变化，请先在通知中确认，再重试启动".into(),
                ));
            }
        }
        let cutoff =
            Utc::now() - chrono::Duration::days(i64::from(self.fingerprint_settings.history_days));
        let new_ip = record.egress_ip.as_ref().is_some_and(|ip| {
            !history.iter().any(|r| {
                r.egress_ip.as_ref() == Some(ip)
                    && (self.fingerprint_settings.history_days == 0 || r.at >= cutoff)
            })
        });
        if new_ip {
            let item = fingerprint_item(
                agent_id,
                format!(
                    "账号 {account} 使用了新出口 IP {}。",
                    record.egress_ip.as_deref().unwrap()
                ),
                false,
            );
            if self.store().put_human_item(&item).await.is_ok() {
                let _ = self.bus.publish(EventKind::HumanAsked { item }).await;
            }
        }
        let _ = self.store().insert_egress_record(&record).await;
        self.egress_blocks.lock().unwrap().remove(account);
        Ok(())
    }

    /// Checks real exit IP before opening a session or running self-check, blocking `CN`
    /// direct connections for protected providers (`claude`, `codex`, `antigravity`, etc.).
    pub(crate) async fn verify_session_exit(&self, agent: &Agent) -> Result<(), CoreError> {
        let account = match self.account_for(agent).await {
            Some(id) => self.store().get_account(&id).await.ok(),
            None => None,
        };
        let agent_proxy = agent
            .config
            .get("proxy")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(acc) = &account {
            self.ensure_usable_proxy(acc, agent_proxy)?;
        }
        let explicit_allow_direct = account
            .as_ref()
            .is_some_and(|a| a.egress == Some(EgressPolicy::AllowDirect));
        let choice = if let Some(raw) = agent_proxy {
            Some(raw.to_owned())
        } else if let Some(acc) = &account {
            self.effective_proxy_for(acc)
        } else {
            self.network.default_proxy()
        };
        let label = account
            .as_ref()
            .map(|a| {
                if a.label.trim().is_empty() {
                    a.id.clone()
                } else {
                    a.label.clone()
                }
            })
            .unwrap_or_else(|| agent.plugin.clone());
        if let Some(probe) = self
            .network
            .enforce_cn_guard(
                &agent.plugin,
                &label,
                self.echo_url(),
                choice.as_deref(),
                explicit_allow_direct,
            )
            .await?
            && let Some(acc) = &account
        {
            self.record_exit_probe(&acc.id, &probe).await;
        }
        Ok(())
    }

    /// Probes one account's live exit IP, records the observation, and notifies listeners.
    pub(crate) async fn probe_account_exit(
        &self,
        id: &str,
        force: bool,
    ) -> Result<ExitProbeInfo, CoreError> {
        let account = self.store().get_account(id).await?;
        self.ensure_usable_proxy(&account, None)?;
        let choice = self.effective_proxy_for(&account);
        let info = self
            .network
            .probe_exit_cached(self.echo_url(), choice.as_deref(), force)
            .await;
        self.record_exit_probe(&account.id, &info).await;
        let _ = self
            .bus
            .publish(EventKind::AccountQuotaUpdated {
                id: account.id.clone(),
            })
            .await;
        Ok(info)
    }

    pub(super) async fn record_exit_probe(&self, account_id: &str, info: &ExitProbeInfo) {
        self.fingerprint_proxy
            .lock()
            .unwrap()
            .insert(account_id.to_owned(), info.via_proxy);
        if info.ip.is_some() {
            let record = crossagents_core::EgressRecord {
                account: account_id.to_owned(),
                egress_ip: info.ip.clone(),
                asn: info.asn.clone(),
                country: info.country.clone(),
                at: Utc::now(),
            };
            let _ = self.store().insert_egress_record(&record).await;
        }
    }

    /// Adds the `[accounts]` egress overrides from `config.toml`.
    pub(crate) fn with_egress(
        mut self,
        default: Option<EgressPolicy>,
        by_provider: BTreeMap<String, EgressPolicy>,
        by_account: BTreeMap<String, EgressPolicy>,
    ) -> Self {
        self.egress = std::sync::RwLock::new(EgressSettings {
            default,
            by_provider,
            by_account,
        });
        self
    }

    /// The egress policy for an account: a per-account override, then what the account
    /// itself stores, then a per-provider override, then `[accounts] egress_default`, then
    /// the provider default.
    pub(super) fn egress_for(&self, account: &Account) -> EgressPolicy {
        let settings = self
            .egress
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        settings
            .by_account
            .get(&account.id)
            .copied()
            .or(account.egress)
            .or_else(|| settings.by_provider.get(&account.provider).copied())
            .or(settings.default)
            .unwrap_or_else(|| EgressPolicy::default_for_provider(&account.provider))
    }
}

pub(super) async fn lookup_fingerprint(
    url: &str,
    proxy: &str,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let body = crossagents_drivers::process::proxy_echo(url, proxy).await?;
    crate::network::egress::parse_echo_body(&body)
}

fn fingerprint_item(from: AgentId, text: String, question: bool) -> HumanItem {
    HumanItem {
        id: format!("egress-{}", uuid::Uuid::new_v4()),
        kind: if question {
            HumanItemKind::Question
        } else {
            HumanItemKind::Notice
        },
        from,
        run_id: None,
        task_id: None,
        text,
        detail: None,
        options: if question {
            vec!["允许".into(), "拒绝".into()]
        } else {
            Vec::new()
        },
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: Utc::now(),
    }
}
