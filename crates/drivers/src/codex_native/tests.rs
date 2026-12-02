use std::sync::Mutex;
use std::time::Duration;

use crossagents_core::{
    CoreError, MessageId, PermissionPolicy, RELAY_BASE_URL_ENV, RELAY_KEY_ENV, SessionEvent,
    SessionEventKind, TokenUsage,
};
use serde_json::Value;
use tokio::sync::mpsc;

use super::router::{SteerWriteFailure, ThreadSink, TurnState, steer_write};
use super::server::{app_server_args, codex_api_host, toml_string};
use super::wire::{self, method};
use super::{ProcessKey, cached_model_efforts, cached_models, parse_model_speeds};
use crate::jsonrpc::RpcError;

#[test]
fn a_relay_account_becomes_a_custom_model_provider_and_its_key_never_an_argument() {
    let key = "sk-relay-test-0123456789abcdef";
    let env = vec![
        ("CODEX_HOME".to_owned(), "/accounts/relay".to_owned()),
        (RELAY_BASE_URL_ENV.to_owned(), "https://relay.example.com/v1".to_owned()),
        (RELAY_KEY_ENV.to_owned(), key.to_owned()),
    ];
    let args = app_server_args(&["app-server".to_owned()], &env);
    let joined = args.join(" ");
    assert!(!joined.contains(key), "the key is in argv: {joined}");
    assert!(!joined.contains("0123456789"), "{joined}");
    assert!(args.contains(&"model_provider=\"crossagents_relay\"".to_owned()), "{args:?}");
    assert!(
        args.contains(
            &"model_providers.crossagents_relay.base_url=\"https://relay.example.com/v1\"".to_owned()
        ),
        "{args:?}"
    );
    // Codex is told which variable holds the key, not the key.
    assert!(
        args.contains(&format!("model_providers.crossagents_relay.env_key=\"{RELAY_KEY_ENV}\"")),
        "{args:?}"
    );
    // The proxy check goes to the relay's host.
    assert_eq!(codex_api_host(&env), "relay.example.com");
    // Without a relay nothing is added, and the hub's own OPENAI_* is not looked at.
    let plain = app_server_args(&["app-server".to_owned()], &[]);
    assert_eq!(plain, ["app-server", "-c", "check_for_update_on_startup=false"]);
    assert_eq!(codex_api_host(&[]), "chatgpt.com");
    // A quote in the endpoint cannot break out of its TOML string.
    assert_eq!(toml_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
}

#[test]
fn a_process_key_never_prints_its_environment_values() {
    let key = ProcessKey {
        command: vec!["codex".into(), "app-server".into()],
        env: vec![(RELAY_KEY_ENV.to_owned(), "sk-secret-value".to_owned())],
        resolved_proxy: None,
    };
    let shown = format!("{key:?}");
    assert!(!shown.contains("sk-secret-value"), "{shown}");
    assert!(shown.contains(RELAY_KEY_ENV), "{shown}");
}

fn sink() -> (ThreadSink, mpsc::UnboundedReceiver<SessionEvent>) {
    let (events, rx) = mpsc::unbounded_channel();
    let sink = ThreadSink {
        events,
        permission: PermissionPolicy::default(),
        permissions: None,
        turn: Mutex::new(TurnState::default()),
        requests: Mutex::new(Some(0)),
        usage_base: Mutex::new(None),
    };
    (sink, rx)
}

/// One `thread/tokenUsage/updated` notification, as Codex sends it: `[input, cached, output,
/// total]` for the thread's `total` and for the latest model call's `last`.
fn usage_note(total: [u64; 4], last: [u64; 4]) -> Value {
    let counts = |c: [u64; 4]| {
        serde_json::json!({
            "inputTokens": c[0],
            "cachedInputTokens": c[1],
            "outputTokens": c[2],
            "totalTokens": c[3],
        })
    };
    serde_json::json!({"tokenUsage": {"total": counts(total), "last": counts(last)}})
}

/// What the session reports for one notification, and the event's own `requests`.
fn report(
    sink: &ThreadSink,
    rx: &mut mpsc::UnboundedReceiver<SessionEvent>,
    raw: &Value,
) -> TokenUsage {
    let event = wire::translate(method::TOKEN_USAGE, raw).pop().unwrap();
    sink.emit(event, Some(raw));
    let SessionEventKind::Usage {
        tokens: Some(tokens),
        ..
    } = rx.try_recv().unwrap().kind
    else {
        panic!("a usage event")
    };
    tokens
}

fn counts_of(t: &TokenUsage) -> [u64; 4] {
    [t.input, t.cached_input, t.output, t.total]
}

#[test]
fn a_resumed_thread_reports_the_session_from_zero() {
    // The thread already used 15,000 tokens before this session; its latest call used 120.
    let (sink, mut rx) = sink();
    let first = usage_note([10_000, 8_000, 5_000, 15_000], [100, 80, 20, 120]);
    let t = report(&sink, &mut rx, &first);
    assert_eq!(
        counts_of(&t),
        [100, 80, 20, 120],
        "the first call, not the history"
    );
    assert_eq!(t.requests, Some(1));
    // The next call adds its own counts: the sum of the two calls.
    let second = usage_note([10_050, 8_040, 5_010, 15_060], [50, 40, 10, 60]);
    let t = report(&sink, &mut rx, &second);
    assert_eq!(counts_of(&t), [150, 120, 30, 180]);
    assert_eq!(t.requests, Some(2));
}

#[test]
fn a_new_thread_counts_from_its_first_call_as_before() {
    // A new thread's total is its calls so far: the baseline is zero.
    let (sink, mut rx) = sink();
    let t = report(
        &sink,
        &mut rx,
        &usage_note([100, 80, 20, 120], [100, 80, 20, 120]),
    );
    assert_eq!(counts_of(&t), [100, 80, 20, 120]);
    assert_eq!(t.requests, Some(1));
    let t = report(
        &sink,
        &mut rx,
        &usage_note([150, 120, 30, 180], [50, 40, 10, 60]),
    );
    assert_eq!(counts_of(&t), [150, 120, 30, 180]);
    assert_eq!(t.requests, Some(2));
}

#[test]
fn requests_count_each_notification_once() {
    let (sink, mut rx) = sink();
    let raw = usage_note([10, 0, 5, 15], [10, 0, 5, 15]);
    for expected in 1..=3 {
        let t = report(&sink, &mut rx, &raw);
        assert_eq!(t.requests, Some(expected));
    }
}

/// A `turn/steer` that times out says the outcome is unknown, not that it failed: the
/// message must not be sent again (it may already be in), unlike a refusal from Codex.
#[tokio::test]
async fn a_steer_without_an_answer_is_an_unknown_outcome() {
    let silent = steer_write(Duration::from_millis(5), std::future::pending()).await;
    let silent = silent.expect_err("no answer");
    assert!(
        matches!(silent.into_error(), CoreError::OutcomeUnknown(_)),
        "a timed-out steer is not a plain failure"
    );

    let refused = steer_write(Duration::from_secs(5), async {
        Err(RpcError::new(-32603, "no active turn"))
    })
    .await;
    let refused = refused.expect_err("Codex refused it");
    assert!(
        matches!(refused.into_error(), CoreError::Agent(_)),
        "an answer from Codex is a plain failure"
    );
}

/// The steer stays claimed after a timeout (a later read proves it arrived) but is
/// forgotten when Codex says it refused it.
#[test]
fn a_timed_out_steer_is_kept_for_a_later_read() {
    let (events, _rx) = mpsc::unbounded_channel();
    let message_id = MessageId::new();
    let sink = ThreadSink {
        events,
        permission: PermissionPolicy::default(),
        permissions: None,
        requests: Mutex::new(Some(0)),
        usage_base: Mutex::new(None),
        turn: Mutex::new(TurnState {
            steers: vec![message_id],
            ..TurnState::default()
        }),
    };

    sink.steer_failed(
        message_id,
        &SteerWriteFailure::NoAnswer("turn/steer: no answer".into()),
    );
    assert_eq!(
        sink.turn().steers,
        vec![message_id],
        "it may have arrived; a read must still be reported"
    );

    sink.steer_failed(
        message_id,
        &SteerWriteFailure::Refused("turn/steer: no active turn".into()),
    );
    assert!(
        sink.turn().steers.is_empty(),
        "a refusal from Codex proves it is not in"
    );
}

#[test]
fn lists_picker_models_from_the_cache() {
    let home = tempfile::tempdir().unwrap();
    assert!(cached_models(home.path()).is_empty());
    let cache = serde_json::json!({ "models": [
        { "slug": "later", "visibility": "list", "priority": 9,
          "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "medium" }, { "effort": "high" }, { "effort": "xhigh" }, { "effort": "max" }] },
        { "slug": "hidden", "visibility": "hide", "priority": 1 },
        { "slug": "first", "visibility": "list", "priority": 5,
          "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "medium" }, { "effort": "high" }, { "effort": "xhigh" }, { "effort": "max" }, { "effort": "ultra" }] },
        { "slug": "fixed", "visibility": "list", "priority": 10, "supported_reasoning_levels": [] },
        { "slug": "legacy", "visibility": "list", "priority": 11 }
    ]});
    std::fs::write(home.path().join("models_cache.json"), cache.to_string()).unwrap();
    assert_eq!(cached_models(home.path()), ["first", "later", "fixed", "legacy"]);
    assert_eq!(
        cached_model_efforts(home.path(), "first"),
        Some(vec![
            "low".into(),
            "medium".into(),
            "high".into(),
            "xhigh".into(),
            "max".into(),
            "ultra".into(),
        ])
    );
    assert_eq!(
        cached_model_efforts(home.path(), "later"),
        Some(vec![
            "low".into(),
            "medium".into(),
            "high".into(),
            "xhigh".into(),
            "max".into(),
        ])
    );
    assert_eq!(cached_model_efforts(home.path(), "fixed"), Some(Vec::new()));
    assert_eq!(cached_model_efforts(home.path(), "legacy"), None);
    assert_eq!(cached_model_efforts(home.path(), "missing"), None);
}

#[test]
fn model_speeds_come_from_service_tiers() {
    let both = serde_json::json!({
        "slug": "gpt-6.2-sol",
        "service_tiers": [
            { "id": "priority", "name": "Fast", "description": "2x speed" },
            { "id": "ultrafast", "name": "Ultrafast", "description": "" },
            { "id": "priority", "name": "Again" },
            { "name": "no id" },
        ],
    });
    let speeds = parse_model_speeds(&both);
    let pairs: Vec<(&str, &str)> = speeds
        .iter()
        .map(|s| (s.id.as_str(), s.name.as_str()))
        .collect();
    assert_eq!(pairs, [("priority", "Fast"), ("ultrafast", "Ultrafast")]);
    // A tier without a name is shown by its id; a model without tiers has none.
    let bare = serde_json::json!({ "service_tiers": [{ "id": "priority" }] });
    assert_eq!(parse_model_speeds(&bare)[0].name, "priority");
    assert!(parse_model_speeds(&serde_json::json!({ "slug": "x" })).is_empty());
}

fn mock_app_server_command(
    dir: &std::path::Path,
    name: &str,
    delay_ms: u64,
    log_path: Option<&std::path::Path>,
) -> Vec<String> {
    let init_reply = r#"{"jsonrpc":"2.0","id":1,"result":{"userAgent":"mock","codexHome":"."}}"#;
    if cfg!(windows) {
        let path = dir.join(format!("{name}.ps1"));
        let log_stmt = log_path
            .map(|p| format!("Add-Content -Path '{}' -Value 'start'\n", p.display()))
            .unwrap_or_default();
        let sleep_stmt = if delay_ms > 0 {
            format!("Start-Sleep -Milliseconds {delay_ms}\n")
        } else {
            String::new()
        };
        let script = format!(
            "{log_stmt}\
             $line = [Console]::In.ReadLine()\n\
             {sleep_stmt}\
             [Console]::Out.WriteLine('{init_reply}')\n\
             [Console]::Out.Flush()\n\
             while ($null -ne [Console]::In.ReadLine()) {{}}\n"
        );
        std::fs::write(&path, script).unwrap();
        vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            path.display().to_string(),
        ]
    } else {
        let path = dir.join(format!("{name}.sh"));
        let log_stmt = log_path
            .map(|p| format!("printf 'start\\n' >> '{}'\n", p.display()))
            .unwrap_or_default();
        let sleep_stmt = if delay_ms > 0 {
            format!("sleep {:.3}\n", delay_ms as f64 / 1000.0)
        } else {
            String::new()
        };
        let script = format!(
            "#!/bin/sh\n\
             {log_stmt}\
             IFS= read -r _line || exit 1\n\
             {sleep_stmt}\
             printf '%s\\n' '{init_reply}'\n\
             while IFS= read -r _rest; do :; done\n"
        );
        std::fs::write(&path, script).unwrap();
        vec!["sh".into(), path.display().to_string()]
    }
}

fn driver_spec(cwd: &std::path::Path, command: Vec<String>) -> crossagents_core::SessionSpec {
    let (events, _rx) = mpsc::unbounded_channel();
    crossagents_core::SessionSpec {
        agent: crossagents_core::Agent {
            id: crossagents_core::AgentId::new(),
            name: "Codex".into(),
            name_source: Default::default(),
            plugin: "codex".into(),
            driver: None,
            model: None,
            home: cwd.to_path_buf(),
            cwd: cwd.to_path_buf(),
            config: serde_json::json!({}),
            status: crossagents_core::AgentStatus::Stopped,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            topic: None,
            archived_at: None,
        },
        mcp_servers: vec![],
        permission: PermissionPolicy::Bypass,
        permissions: None,
        command: Some(command),
        instructions: None,
        env: vec![(crossagents_core::EGRESS_ENV.into(), "allow_direct".into())],
        events,
        context_windows: Default::default(),
    }
}

#[tokio::test]
async fn server_for_does_not_block_other_keys_and_singleflights_same_key() {
    let dir = tempfile::tempdir().unwrap();
    let driver = std::sync::Arc::new(super::CodexNativeDriver::new(
        "codex",
        crate::locate::Cli::at(vec![]),
        vec![],
    ));

    let slow_cmd = mock_app_server_command(dir.path(), "slow", 1200, None);
    let fast_cmd = mock_app_server_command(dir.path(), "fast", 0, None);
    let slow_spec = driver_spec(dir.path(), slow_cmd);
    let fast_spec = driver_spec(dir.path(), fast_cmd);

    let slow_task = tokio::spawn({
        let driver = driver.clone();
        async move { driver.server_for(&slow_spec).await }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;

    // A different key and `process_count` must not wait for `slow_spec`'s handshake.
    let (fast_server, count) = tokio::time::timeout(Duration::from_millis(700), async {
        let server = driver.server_for(&fast_spec).await.unwrap();
        let count = driver.process_count().await;
        (server, count)
    })
    .await
    .expect("fast key and process_count must not block behind slow key handshake");
    assert_eq!(count, 1);

    let slow_server = slow_task.await.unwrap().unwrap();
    assert_eq!(driver.process_count().await, 2);

    // Same key coalesces onto a single spawned process (singleflight).
    let log = dir.path().join("singleflight.log");
    let sf_cmd = mock_app_server_command(dir.path(), "sf", 200, Some(&log));
    let sf_a = driver_spec(dir.path(), sf_cmd.clone());
    let sf_b = driver_spec(dir.path(), sf_cmd);
    let (res_a, res_b) = tokio::join!(driver.server_for(&sf_a), driver.server_for(&sf_b));
    let (srv_a, srv_b) = (res_a.unwrap(), res_b.unwrap());
    assert!(std::sync::Arc::ptr_eq(&srv_a, &srv_b));
    let starts = std::fs::read_to_string(&log).unwrap();
    assert_eq!(starts.lines().count(), 1, "expected 1 spawn, got: {starts:?}");

    fast_server.process.start_kill();
    slow_server.process.start_kill();
    srv_a.process.start_kill();
    let _ = fast_server.process.exit_within(Duration::from_secs(2)).await;
    let _ = slow_server.process.exit_within(Duration::from_secs(2)).await;
    let _ = srv_a.process.exit_within(Duration::from_secs(2)).await;
}
