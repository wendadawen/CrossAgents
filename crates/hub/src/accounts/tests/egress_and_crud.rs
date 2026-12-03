use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use crossagents_api_types::{
    CreateAccountApi, CreateAccountRequest, UpdateAccountApi, UpdateAccountRequest,
};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, Agent, AgentId, AgentStatus, CoreError, EgressPolicy,
    EgressRecord, EventBus, EventKind, HumanItemKind, HumanItemStatus, LoginCommand,
    MACHINE_LOGIN_LABEL, ModelInfo, SessionUsage, Store,
};
use crossagents_store_sqlite::SqliteStore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::wait_for;
use crate::accounts::egress::lookup_fingerprint;
use crate::accounts::status::paused_status;
use crate::accounts::{Accounts, proxy_only_refusal, proxy_usable};

fn observed(ip: Option<&str>, country: Option<&str>) -> EgressRecord {
    EgressRecord {
        account: "test".into(),
        egress_ip: ip.map(str::to_owned),
        asn: ip.map(|_| "AS1".to_owned()),
        country: country.map(str::to_owned),
        at: Utc::now(),
    }
}

fn egress_account(provider: &str, id: &str, egress: Option<EgressPolicy>) -> Account {
    Account {
        api: None,
        egress,
        proxy: None,
        id: id.into(),
        provider: provider.into(),
        label: String::new(),
        home: PathBuf::from("/accounts").join(id),
        created_at: Utc::now(),
    }
}

async fn accounts_with_egress(
    default: Option<EgressPolicy>,
    by_provider: &[(&str, EgressPolicy)],
    by_account: &[(&str, EgressPolicy)],
) -> Accounts {
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
    let bus = Arc::new(EventBus::new(store));
    let map = |pairs: &[(&str, EgressPolicy)]| {
        pairs
            .iter()
            .map(|(key, policy)| ((*key).to_owned(), *policy))
            .collect()
    };
    Accounts::new(bus, Vec::new(), PathBuf::from("/accounts")).with_egress(
        default,
        map(by_provider),
        map(by_account),
    )
}

#[tokio::test]
async fn new_ip_notifies_without_blocking() {
    let accounts = accounts_with_egress(None, &[], &[]).await;
    accounts
        .apply_fingerprint(AgentId::new(), observed(Some("192.0.2.1"), Some("US")))
        .await
        .unwrap();
    let items = accounts.store().list_human_items(false).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, HumanItemKind::Notice);
    assert_eq!(
        accounts
            .store()
            .list_egress_records("test")
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn changed_country_waits_for_explicit_confirmation() {
    let accounts = accounts_with_egress(None, &[], &[]).await;
    let agent = AgentId::new();
    accounts
        .apply_fingerprint(agent, observed(Some("192.0.2.1"), Some("US")))
        .await
        .unwrap();
    assert!(
        accounts
            .apply_fingerprint(agent, observed(Some("192.0.2.2"), Some("GB")))
            .await
            .is_err()
    );
    // What the person sees on the card: held, and why. The hub says it, not the notice.
    let block = accounts
        .egress_block("test")
        .expect("the block is recorded");
    assert!(block.contains("US"), "{block}");
    assert!(block.contains("GB"), "{block}");
    let mut question = accounts
        .store()
        .list_human_items(false)
        .await
        .unwrap()
        .into_iter()
        .find(|i| i.kind == HumanItemKind::Question)
        .unwrap();
    question.status = HumanItemStatus::Answered;
    question.answer = Some("允许".into());
    accounts.store().put_human_item(&question).await.unwrap();
    accounts
        .apply_fingerprint(agent, observed(Some("192.0.2.2"), Some("GB")))
        .await
        .unwrap();
    // Approved: the next start goes through, so the card stops saying it is held.
    assert_eq!(accounts.egress_block("test"), None);
    assert_eq!(
        accounts
            .store()
            .list_egress_records("test")
            .await
            .unwrap()
            .last()
            .unwrap()
            .country
            .as_deref(),
        Some("GB")
    );
}

#[tokio::test]
async fn unavailable_fingerprint_does_not_block() {
    let accounts = accounts_with_egress(None, &[], &[]).await;
    accounts
        .apply_fingerprint(AgentId::new(), observed(None, None))
        .await
        .unwrap();
    assert!(
        accounts
            .store()
            .list_human_items(false)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        lookup_fingerprint("http://example.invalid", "http://127.0.0.1:1").await,
        None
    );
}

#[tokio::test]
async fn unavailable_fingerprint_preserves_last_known_observation() {
    let accounts = accounts_with_egress(None, &[], &[]).await;
    let agent = AgentId::new();
    accounts
        .apply_fingerprint(agent, observed(Some("192.0.2.1"), Some("US")))
        .await
        .unwrap();
    accounts
        .apply_fingerprint(agent, observed(None, None))
        .await
        .unwrap();

    let fingerprint = accounts.fingerprint("test").await.unwrap();
    assert_eq!(fingerprint.ip.as_deref(), Some("192.0.2.1"));
    assert_eq!(fingerprint.country.as_deref(), Some("US"));
    assert_eq!(
        accounts
            .store()
            .list_egress_records("test")
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn missing_asn_does_not_turn_a_country_lookup_into_a_block_or_baseline() {
    let accounts = accounts_with_egress(None, &[], &[]).await;
    let agent = AgentId::new();
    accounts
        .apply_fingerprint(agent, observed(Some("192.0.2.1"), Some("US")))
        .await
        .unwrap();
    let mut incomplete = observed(Some("192.0.2.2"), Some("GB"));
    incomplete.asn = None;
    accounts.apply_fingerprint(agent, incomplete).await.unwrap();
    assert!(
        accounts
            .apply_fingerprint(agent, observed(Some("192.0.2.2"), Some("GB")))
            .await
            .is_err()
    );
}

#[test]
fn a_proxy_only_account_with_no_usable_proxy_is_refused_in_chinese_without_an_address() {
    let mut pinned = egress_account("claude", "claude-work", Some(EgressPolicy::ProxyOnly));
    pinned.label = "工作账号".into();
    let err = proxy_only_refusal(&pinned, false).expect("refused");
    let CoreError::Conflict(message) = err else {
        panic!("expected a conflict");
    };
    assert!(message.contains("工作账号"), "{message}");
    assert!(message.contains("只走代理"), "{message}");
    assert!(message.contains("允许直连"), "{message}");
    assert!(!message.contains("127.0.0.1"), "{message}");
}

#[test]
fn a_proxy_only_account_with_a_usable_proxy_is_not_refused() {
    let pinned = egress_account("claude", "claude-work", Some(EgressPolicy::ProxyOnly));
    assert!(proxy_only_refusal(&pinned, true).is_none());
}

#[test]
fn an_account_without_its_own_proxy_only_setting_keeps_the_direct_fallback() {
    for egress in [None, Some(EgressPolicy::AllowDirect)] {
        let plain = egress_account("claude", "claude-plain", egress);
        assert!(proxy_only_refusal(&plain, false).is_none(), "{egress:?}");
    }
}

#[test]
fn only_an_explicit_proxy_url_or_the_system_proxy_is_usable() {
    assert!(proxy_usable(Some("http://127.0.0.1:1"), false));
    assert!(proxy_usable(Some("socks5://127.0.0.1:1"), false));
    assert!(!proxy_usable(Some("direct"), true), "direct is not a proxy");
    assert!(
        !proxy_usable(Some("not a proxy"), true),
        "invalid is not a proxy"
    );
    assert!(
        proxy_usable(None, true),
        "no explicit choice follows the system proxy"
    );
    assert!(!proxy_usable(None, false), "nothing to follow");
}

#[tokio::test]
async fn a_proxy_only_account_is_refused_before_any_probe_without_a_proxy() {
    let accounts = accounts_with_egress(None, &[], &[]).await;
    let mut direct = egress_account("claude", "claude-work", Some(EgressPolicy::ProxyOnly));
    direct.proxy = Some("direct".into());
    let err = accounts
        .ensure_usable_proxy(&direct, None)
        .expect_err("direct is refused for proxy_only");
    assert!(err.to_string().contains("claude-work"), "{err}");
    assert!(
        accounts
            .ensure_usable_proxy(&direct, Some("http://127.0.0.1:1"))
            .is_ok()
    );
}

#[tokio::test]
async fn the_account_then_the_config_then_the_provider_decides() {
    let plain = accounts_with_egress(None, &[], &[]).await;
    assert_eq!(
        plain.egress_for(&egress_account("claude", "claude-work", None)),
        EgressPolicy::ProxyOnly
    );
    assert_eq!(
        plain.egress_for(&egress_account("test-provider", "buddy", None)),
        EgressPolicy::AllowDirect
    );
    assert_eq!(
        plain.egress_for(&egress_account(
            "claude",
            "claude-work",
            Some(EgressPolicy::AllowDirect)
        )),
        EgressPolicy::AllowDirect
    );

    let overridden = accounts_with_egress(
        Some(EgressPolicy::ProxyOnly),
        &[("claude", EgressPolicy::AllowDirect)],
        &[("claude-work", EgressPolicy::ProxyOnly)],
    )
    .await;
    assert_eq!(
        overridden.egress_for(&egress_account("claude", "claude-work", None)),
        EgressPolicy::ProxyOnly
    );
    assert_eq!(
        overridden.egress_for(&egress_account(
            "claude",
            "claude-other",
            Some(EgressPolicy::ProxyOnly)
        )),
        EgressPolicy::ProxyOnly
    );
    assert_eq!(
        overridden.egress_for(&egress_account("claude", "claude-third", None)),
        EgressPolicy::AllowDirect
    );
    assert_eq!(
        overridden.egress_for(&egress_account("test-provider", "buddy", None)),
        EgressPolicy::ProxyOnly
    );
    assert_eq!(
        overridden
            .egress_for(&egress_account("test-provider", "buddy", None))
            .as_str(),
        "proxy_only"
    );
}

struct Fake {
    name: &'static str,
    own: Option<PathBuf>,
    multi: bool,
}

impl Fake {
    fn new(name: &'static str, own: Option<PathBuf>) -> Self {
        Self {
            name,
            own,
            multi: true,
        }
    }

    fn machine_login(name: &'static str, own: PathBuf) -> Self {
        Self {
            name,
            own: Some(own),
            multi: false,
        }
    }
}

#[async_trait::async_trait]
impl AccountProvider for Fake {
    fn name(&self) -> &str {
        self.name
    }
    fn default_home(&self) -> Option<PathBuf> {
        self.own.clone()
    }
    fn multi_account(&self) -> bool {
        self.multi
    }
    async fn status(&self, account: &Account) -> AccountStatus {
        let mut status = paused_status(String::new());
        status.logged_in = account.home.join("login").exists();
        status.note = None;
        status
    }
    async fn sessions(&self, _: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        Ok(Vec::new())
    }
    async fn models(&self, _: &Account) -> Vec<ModelInfo> {
        Vec::new()
    }
    fn login_command(&self, _: &Account) -> LoginCommand {
        LoginCommand {
            command: vec!["true".into()],
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            serves: None,
            opens_browser: false,
        }
    }
    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        vec![("OWN_HOME".into(), account.home.display().to_string())]
    }
}

fn account(id: &str, provider: &str, home: PathBuf) -> Account {
    Account {
        api: None,
        egress: None,
        proxy: None,
        id: id.into(),
        provider: provider.into(),
        label: format!("label of {id}"),
        home,
        created_at: Utc::now(),
    }
}

fn agent(plugin: &str, config: serde_json::Value) -> Agent {
    let id = AgentId::new();
    Agent {
        id,
        name: format!("worker-{id}"),
        name_source: Default::default(),
        plugin: plugin.into(),
        driver: None,
        model: None,
        home: PathBuf::from("/w"),
        cwd: PathBuf::from("/w"),
        config,
        status: AgentStatus::Stopped,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        topic: None,
        archived_at: None,
    }
}

async fn hub(
    providers: Vec<Arc<dyn AccountProvider>>,
    root: PathBuf,
) -> (Arc<Accounts>, Arc<EventBus>) {
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
    let bus = Arc::new(EventBus::new(store));
    (Arc::new(Accounts::new(bus.clone(), providers, root)), bus)
}

#[tokio::test]
async fn a_machine_login_vendor_has_one_account_and_refuses_a_second() {
    let dir = tempfile::tempdir().unwrap();
    let machine = dir.path().join("home").join(".cursor");
    std::fs::create_dir_all(&machine).unwrap();
    std::fs::write(machine.join("login"), "").unwrap();
    let signed_out = dir.path().join("home").join(".codex");
    std::fs::create_dir_all(&signed_out).unwrap();
    std::fs::write(signed_out.join("login"), "").unwrap();
    let (accounts, bus) = hub(
        vec![
            Arc::new(Fake::machine_login("cursor", machine.clone())),
            Arc::new(Fake::new("codex", Some(signed_out.clone()))),
        ],
        dir.path().join("accounts"),
    )
    .await;
    let store = bus.store();
    assert!(!accounts.multi_account("cursor"));
    assert!(accounts.multi_account("codex"));
    assert!(!accounts.multi_account("mock"));

    accounts.detect_defaults().await.unwrap();
    let listed = store.list_accounts().await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].provider, "cursor");
    assert_eq!(listed[0].label, MACHINE_LOGIN_LABEL);
    assert_eq!(listed[0].home, machine);

    for home in [None, Some(dir.path().join("second").display().to_string())] {
        let refused = accounts
            .create(CreateAccountRequest {
                id: "cursor-work".into(),
                provider: "cursor".into(),
                label: None,
                home,
                api: None,
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("Cursor 只能用本机登录，不支持多账号"),
            "{refused}"
        );
    }
    assert!(store.get_account("cursor-work").await.is_err());
    assert!(!dir.path().join("second").exists());

    store.delete_account("cursor").await.unwrap();
    assert!(
        accounts
            .agent_env(&agent("cursor", serde_json::json!({})))
            .await
            .is_ok()
    );
    let first = accounts
        .create(CreateAccountRequest {
            id: "cursor".into(),
            provider: "cursor".into(),
            label: None,
            home: None,
            api: None,
        })
        .await
        .unwrap();
    assert_eq!(first.home, machine);
    assert_eq!(first.label, MACHINE_LOGIN_LABEL);
}

#[tokio::test]
async fn an_agent_without_an_account_runs_on_the_preferred_one_and_refuses_with_none() {
    let dir = tempfile::tempdir().unwrap();
    let (accounts, bus) = hub(
        vec![Arc::new(Fake::new("codex", None))],
        dir.path().join("accounts"),
    )
    .await;
    let store = bus.store();
    let plain = agent("codex", serde_json::json!({}));

    let refusal = accounts.agent_env(&plain).await.unwrap_err().to_string();
    assert!(
        refusal.contains("先在 设置 → 账号 里登录一个 Codex 账号"),
        "{refusal}"
    );
    assert!(
        accounts
            .agent_env(&agent("mock", serde_json::json!({})))
            .await
            .is_ok()
    );

    let signed_out = dir.path().join("a");
    let signed_in = dir.path().join("b");
    std::fs::create_dir_all(&signed_in).unwrap();
    std::fs::write(signed_in.join("login"), "").unwrap();
    store
        .insert_account(&account("codex-a", "codex", signed_out.clone()))
        .await
        .unwrap();
    store
        .insert_account(&account("codex-b", "codex", signed_in.clone()))
        .await
        .unwrap();

    assert_eq!(accounts.account_for(&plain).await.as_deref(), Some("codex-b"));
    let env = accounts.agent_env(&plain).await.unwrap();
    assert!(
        env.contains(&("OWN_HOME".into(), signed_in.display().to_string())),
        "{env:?}"
    );
    let named = agent("codex", serde_json::json!({ "account": "codex-a" }));
    let env = accounts.agent_env(&named).await.unwrap();
    assert!(
        env.contains(&("OWN_HOME".into(), signed_out.display().to_string())),
        "{env:?}"
    );
}

#[tokio::test]
async fn a_relay_account_is_created_updated_and_removed_with_its_key_kept_on_this_machine() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("accounts");
    let (accounts, bus) = hub(
        vec![
            Arc::new(crossagents_plugins::claude_account::ClaudeAccounts::default()),
            Arc::new(crossagents_plugins::codex_account::CodexAccounts::default()),
            Arc::new(Fake::new("test-provider", None)),
        ],
        root.clone(),
    )
    .await;
    let key = "sk-relay-test-0123456789abcdef";
    let relay = |id: &str, provider: &str| CreateAccountRequest {
        id: id.into(),
        provider: provider.into(),
        label: None,
        home: None,
        api: Some(CreateAccountApi {
            base_url: " https://relay.example.com/anthropic/ ".into(),
            key: key.into(),
            models: vec![" m1 ".into(), "m2".into(), "m1".into(), String::new()],
        }),
    };

    let created = accounts
        .create(relay("claude-relay", "claude"))
        .await
        .unwrap();
    let api = created.api.clone().unwrap();
    assert_eq!(api.base_url, "https://relay.example.com/anthropic");
    assert_eq!(api.key_hint.as_deref(), Some("cdef"));
    assert_eq!(api.models, ["m1", "m2"]);
    assert_eq!(created.home, root.join("claude-relay"));
    assert_eq!(
        crossagents_core::read_api_key(&created.home).as_deref(),
        Some(key)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(created.home.join(crossagents_core::API_KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let shown = serde_json::to_string(&created).unwrap();
    assert!(
        !shown.contains(key) && !shown.contains("0123456789"),
        "{shown}"
    );
    let mut stored = String::new();
    for event in bus.store().events_since(0, 100).await.unwrap() {
        stored.push_str(&serde_json::to_string(&event).unwrap());
    }
    assert!(
        stored.contains("claude-relay") && !stored.contains(key),
        "{stored}"
    );

    let status = accounts.status("claude-relay").await.unwrap();
    assert!(status.logged_in);
    assert!(status.plan.is_none() && status.rate_limits.is_empty());
    assert!(status.note.unwrap().contains("没有套餐和额度"));
    let models: Vec<String> = accounts
        .models("claude-relay")
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(models, ["m1", "m2"]);
    let on_relay = agent("claude", serde_json::json!({ "account": "claude-relay" }));
    let env = accounts.agent_env(&on_relay).await.unwrap();
    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        get("ANTHROPIC_BASE_URL"),
        Some("https://relay.example.com/anthropic")
    );
    assert_eq!(get("ANTHROPIC_AUTH_TOKEN"), Some(key));
    assert_eq!(
        get("CLAUDE_CONFIG_DIR"),
        Some(created.home.display().to_string().as_str())
    );
    let err = accounts.login("claude-relay").await.unwrap_err().to_string();
    assert!(err.contains("中转账号不用登录"), "{err}");

    let codex = accounts
        .create(relay("codex-relay", "codex"))
        .await
        .unwrap();
    let env = accounts
        .agent_env(&agent("codex", serde_json::json!({ "account": "codex-relay" })))
        .await
        .unwrap();
    assert!(
        env.iter()
            .any(|(k, v)| k == crossagents_core::RELAY_KEY_ENV && v == key)
    );
    assert!(
        env.iter()
            .any(|(k, _)| k == crossagents_core::RELAY_BASE_URL_ENV)
    );
    assert!(!serde_json::to_string(&codex).unwrap().contains(key));

    assert!(
        accounts
            .create(relay("test-provider-relay", "test-provider"))
            .await
            .is_err()
    );
    let mut bad = relay("bad-url", "claude");
    bad.api.as_mut().unwrap().base_url = "relay.example.com".into();
    assert!(accounts.create(bad).await.is_err());
    let mut keyless = relay("no-key", "claude");
    keyless.api.as_mut().unwrap().key = "  ".into();
    assert!(accounts.create(keyless).await.is_err());
    assert!(bus.store().get_account("no-key").await.is_err());

    let own = dir.path().join("own");
    std::fs::create_dir_all(&own).unwrap();
    let (guarded, _) = hub(
        vec![Arc::new(Fake::new("codex", Some(own.clone())))],
        dir.path().join("other-root"),
    )
    .await;
    let refused = guarded
        .create(CreateAccountRequest {
            id: "on-own".into(),
            provider: "codex".into(),
            label: None,
            home: Some(own.display().to_string()),
            api: None,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("不能把"), "{refused}");

    let updated = accounts
        .update(
            "claude-relay",
            UpdateAccountRequest {
                label: Some("Relay".into()),
                api: Some(UpdateAccountApi {
                    base_url: Some("https://other.example.com".into()),
                    key: None,
                    models: Some(vec!["m3".into()]),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        updated.api.as_ref().unwrap().base_url,
        "https://other.example.com"
    );
    assert_eq!(updated.api.as_ref().unwrap().models, ["m3"]);
    assert_eq!(updated.api.as_ref().unwrap().key_hint.as_deref(), Some("cdef"));
    assert_eq!(
        crossagents_core::read_api_key(&updated.home).as_deref(),
        Some(key)
    );
    let new_key = "sk-relay-new-key-9876543210";
    let updated = accounts
        .update(
            "claude-relay",
            UpdateAccountRequest {
                api: Some(UpdateAccountApi {
                    key: Some(new_key.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.api.as_ref().unwrap().key_hint.as_deref(), Some("3210"));
    assert_eq!(
        crossagents_core::read_api_key(&updated.home).as_deref(),
        Some(new_key)
    );
    assert!(!serde_json::to_string(&updated).unwrap().contains(new_key));

    accounts
        .create(CreateAccountRequest {
            id: "claude-login".into(),
            provider: "claude".into(),
            label: None,
            home: None,
            api: None,
        })
        .await
        .unwrap();
    let err = accounts
        .update(
            "claude-login",
            UpdateAccountRequest {
                api: Some(UpdateAccountApi {
                    key: Some(new_key.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("不是中转账号"), "{err}");

    let renamed = accounts
        .update(
            "claude-relay",
            UpdateAccountRequest {
                id: Some("claude-relay-2".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed.home, root.join("claude-relay-2"));
    assert_eq!(
        crossagents_core::read_api_key(&renamed.home).as_deref(),
        Some(new_key)
    );
    accounts.remove("claude-relay-2").await.unwrap();
    assert_eq!(crossagents_core::read_api_key(&renamed.home), None);
}

async fn spawn_models_server(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn create_and_update_eagerly_discover_api_models_and_invalidate_cache() {
    let server_v1 =
        spawn_models_server(r#"{"object":"list","data":[{"id":"claude-sonnet-4-5"},{"id":"gpt-5.2"}]}"#)
            .await;
    let server_v2 =
        spawn_models_server(r#"{"object":"list","data":[{"id":"claude-opus-4-6"}]}"#).await;

    let dir = tempfile::tempdir().unwrap();
    let (accounts, bus) = hub(
        vec![Arc::new(
            crossagents_plugins::claude_account::ClaudeAccounts::default(),
        )],
        dir.path().join("accounts"),
    )
    .await;
    accounts.watch();
    let mut events = bus.subscribe();

    accounts
        .create(CreateAccountRequest {
            id: "relay-1".into(),
            provider: "claude".into(),
            label: None,
            home: None,
            api: Some(CreateAccountApi {
                base_url: server_v1,
                key: "test-placeholder-token".into(),
                models: Vec::new(),
            }),
        })
        .await
        .unwrap();

    // Wait for eager background discovery to populate cached_account_models & emit PluginChanged.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_plugin_changed = false;
    let mut saw_quota_updated = false;
    while !(saw_plugin_changed && saw_quota_updated) {
        let ev = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("discovery events should arrive")
            .unwrap();
        match ev.kind {
            EventKind::PluginChanged { name } if name == "claude" => saw_plugin_changed = true,
            EventKind::AccountQuotaUpdated { id } if id == "relay-1" => saw_quota_updated = true,
            _ => {}
        }
    }
    wait_for(|| {
        accounts
            .model_reads
            .lock()
            .unwrap()
            .entries
            .get("relay-1")
            .is_some_and(|r| !r.loading)
    })
    .await;

    assert_eq!(
        accounts.cached_account_models("claude", "relay-1").await,
        ["claude-sonnet-4-5", "gpt-5.2"]
    );
    assert_eq!(
        accounts.offered_models("claude").await,
        ["claude-sonnet-4-5", "gpt-5.2"]
    );
    assert!(accounts.cached_account_models("codex", "relay-1").await.is_empty());

    // Updating the relay URL must invalidate stale discovered models and re-probe server_v2.
    accounts
        .update(
            "relay-1",
            UpdateAccountRequest {
                api: Some(UpdateAccountApi {
                    base_url: Some(server_v2),
                    key: None,
                    models: Some(vec!["manual-fallback".into()]),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    wait_for(|| {
        accounts
            .model_reads
            .lock()
            .unwrap()
            .entries
            .get("relay-1")
            .is_some_and(|r| !r.loading && r.models.iter().any(|m| m == "claude-opus-4-6"))
    })
    .await;

    assert_eq!(
        accounts.cached_account_models("claude", "relay-1").await,
        ["manual-fallback", "claude-opus-4-6"]
    );
    assert_eq!(
        accounts.offered_models("claude").await,
        ["manual-fallback", "claude-opus-4-6"]
    );
}

#[tokio::test]
async fn failed_rename_does_not_overwrite_api_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let (accounts, _bus) = hub(
        vec![Arc::new(crossagents_plugins::claude_account::ClaudeAccounts::default())],
        dir.path().join("accounts"),
    )
    .await;
    let relay = |id: &str, key: &str| CreateAccountRequest {
        id: id.into(),
        provider: "claude".into(),
        label: None,
        home: None,
        api: Some(CreateAccountApi {
            base_url: "https://example.com".into(),
            key: key.into(),
            models: vec!["m1".into()],
        }),
    };
    let original_key = "sk-original-key-1111";
    let first = accounts.create(relay("relay-a", original_key)).await.unwrap();
    accounts.create(relay("relay-b", "sk-other-key-2222")).await.unwrap();
    let err = accounts
        .update(
            "relay-a",
            UpdateAccountRequest {
                id: Some("relay-b".into()),
                api: Some(UpdateAccountApi {
                    key: Some("sk-overwritten-should-fail".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)), "{err}");
    assert_eq!(crossagents_core::read_api_key(&first.home).as_deref(), Some(original_key));
}
