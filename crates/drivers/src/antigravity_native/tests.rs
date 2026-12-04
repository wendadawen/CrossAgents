use crossagents_core::driver::{DriverToolEvent, DriverTurnRef};
use crossagents_core::tool_lifecycle::{ToolLifecycle, ToolOutcome};

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crossagents_core::{
    Agent, AgentId, AgentStatus, Driver, PermissionPolicy, Prompt, SessionEvent, SessionEventKind,
    SessionSpec, StopReason,
};
use serde_json::json;
use tokio::sync::mpsc;

use super::usage::{UsageTracker, tool_detail, tool_title};
use super::*;
use crate::locate::Cli;

fn spec(cwd: &Path) -> (SessionSpec, mpsc::UnboundedReceiver<SessionEvent>) {
    let (events, rx) = mpsc::unbounded_channel();
    (
        SessionSpec {
            agent: Agent {
                id: AgentId::new(),
                name: "Antigravity".into(),
                name_source: Default::default(),
                plugin: "antigravity".into(),
                driver: None,
                model: Some("gemini-3.1-pro".into()),
                home: cwd.into(),
                cwd: cwd.into(),
                config: json!({}),
                status: AgentStatus::Stopped,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
                topic: None,
                archived_at: None,
            },
            mcp_servers: vec![],
            permission: PermissionPolicy::Bypass,
            permissions: None,
            command: None,
            instructions: None,
            env: vec![(crossagents_core::EGRESS_ENV.into(), "allow_direct".into())],
            events,
            context_windows: Default::default(),
        },
        rx,
    )
}

/// A mock CLI: logs its argv and every message it is given, then answers each with one
/// stream. It stays up until its stdin closes, as the real one does.
fn mock_cli(root: &Path, windows: &str, unix: &str) -> Vec<String> {
    let path = root.join(if cfg!(windows) { "mock.ps1" } else { "mock.sh" });
    std::fs::write(&path, if cfg!(windows) { windows } else { unix }).unwrap();
    if cfg!(windows) {
        vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            path.display().to_string(),
        ]
    } else {
        vec!["sh".into(), path.display().to_string()]
    }
}

const STREAM: &str = r#"
{"event":"init","conversation_id":"conv-1","init":{"cwd":".","permission_mode":"request-review"}}
{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"hello "}}
{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"world","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}}}
{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"echo hi"}}}}
{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"echo hi"},"output":"hi\r\n"}}}
{"event":"result","result":{"conversation_id":"conv-1","status":"SUCCESS","response":"hello world","num_turns":1,"usage":{"input_tokens":10,"output_tokens":5,"thinking_tokens":1,"cache_read_tokens":2,"total_tokens":15}}}
"#;

/// The mock's script: logs its argv and every message, then answers each with [`STREAM`]
/// and waits for the next one. It stays up until its stdin closes, as the real CLI does.
fn stream_for(windows: bool) -> String {
    let lines: Vec<&str> = STREAM.lines().filter(|l| !l.trim().is_empty()).collect();
    if windows {
        let mut script = String::from(
            "$ErrorActionPreference = 'Stop'\n\
             $log = $env:CROSSAGENTS_AGY_TEST_LOG\n\
             foreach ($a in $args) { Add-Content -Path $log -Value (\"ARG`t\" + $a) }\n\
             while ($true) {\n\
             \x20 $line = [Console]::In.ReadLine()\n\
             \x20 if ($null -eq $line) { break }\n\
             \x20 Add-Content -Path $log -Value (\"IN`t\" + $line)\n",
        );
        for line in lines {
            script.push_str(&format!("  [Console]::Out.WriteLine('{line}')\n"));
        }
        script.push_str("  [Console]::Out.Flush()\n}\n");
        script
    } else {
        let mut script = String::from(
            "log=\"$CROSSAGENTS_AGY_TEST_LOG\"\n\
             for a in \"$@\"; do printf 'ARG\\t%s\\n' \"$a\" >> \"$log\"; done\n\
             while IFS= read -r line; do\n\
             \x20 printf 'IN\\t%s\\n' \"$line\" >> \"$log\"\n",
        );
        for line in lines {
            script.push_str(&format!(
                "  printf '%s\\n' '{}'\n",
                line.replace('\'', "'\\''")
            ));
        }
        script.push_str("done\n");
        script
    }
}

fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The argv the mock was started with, one entry per line it logged.
fn logged_args(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.strip_prefix("ARG\t").map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn an_image_turn_resumes_via_acp_and_text_returns_to_headless() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let (mut spec, _) = spec(dir.path());
    spec.agent.model = None;
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true},"sessionCapabilities":{"resume":{},"close":{}}}}}"#;
    let resume = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
    let prompt_result = r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#;
    let close = r#"{"jsonrpc":"2.0","id":4,"result":{}}"#;
    let windows = format!(
        r#"
if ($args[0] -eq 'acp') {{
foreach ($response in @('{init}', '{resume}', '{prompt_result}', '{close}')) {{
    $line = [Console]::In.ReadLine()
    Add-Content -Path $env:CROSSAGENTS_AGY_TEST_LOG -Value $line
    [Console]::Out.WriteLine($response)
    [Console]::Out.Flush()
}}
exit
}}
{}"#,
        stream_for(true),
    );
    let unix = format!(
        r#"
if [ "$1" = acp ]; then
for response in '{init}' '{resume}' '{prompt_result}' '{close}'; do
    IFS= read -r line || exit 1
    printf '%s\n' "$line" >> "$CROSSAGENTS_AGY_TEST_LOG"
    printf '%s\n' "$response"
done
exit
fi
{}"#,
        stream_for(false),
    );
    let command = mock_cli(dir.path(), &windows, &unix);
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    assert!(driver.capabilities().attachments.unwrap().image);
    assert!(driver.capabilities().mcp);
    let session = driver.open(spec).await.unwrap();
    session.prompt("before").await.unwrap();

    let path = dir.path().join("shot.png");
    let bytes = b"\x89PNG\r\n\x1a\n";
    std::fs::write(&path, bytes).unwrap();
    let image = crossagents_core::Attachment {
        id: "shot".into(),
        name: "shot.png".into(),
        mime: "image/png".into(),
        size: bytes.len() as u64,
        path,
    };
    let outcome = session
        .prompt_with(&Prompt {
            text: "look".into(),
            attachments: vec![image],
        })
        .await
        .unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    session.prompt("after").await.unwrap();
    session.shutdown().await;

    let log = read_log(&log);
    let requests: Vec<serde_json::Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    assert_eq!(requests[1]["method"], "session/resume");
    assert_eq!(requests[1]["params"]["sessionId"], "conv-1");
    assert_eq!(requests[2]["method"], "session/prompt");
    assert_eq!(requests[2]["params"]["sessionId"], "conv-1");
    assert_eq!(
        requests[2]["params"]["prompt"],
        json!([
            { "type": "text", "text": "look" },
            { "type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo=" }
        ])
    );
    assert_eq!(requests[3]["method"], "session/close");
    assert!(
        logged_args(&log)
            .windows(2)
            .any(|pair| pair == ["--conversation", "conv-1"])
    );
}

#[tokio::test]
async fn a_turn_streams_the_answer_the_tool_and_the_totals() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let (mut spec, mut events) = spec(dir.path());
    spec.instructions = Some("be brief".into());
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    let command = mock_cli(dir.path(), &stream_for(true), &stream_for(false));
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    let session = driver.open(spec).await.unwrap();
    assert_eq!(
        session.prompt("hi").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    assert_eq!(
        session.prompt("again").await.unwrap().stop_reason,
        StopReason::EndTurn
    );

    let mut text = String::new();
    let mut usage = None;
    let mut started = Vec::new();
    let mut tools = 0;
    let mut unknown_ends = 0;
    while let Ok(event) = events.try_recv() {
        match event.kind {
            SessionEventKind::Started { session_id } => started.push(session_id),
            SessionEventKind::Output { text: t, .. } => text.push_str(&t),
            SessionEventKind::ToolObserved { observation } => {
                assert_eq!(observation.identity.session_id.as_deref(), Some("conv-1"));
                assert_eq!(observation.identity.turn, DriverTurnRef::SerialPrompt);
                assert_eq!(observation.identity.call_id.as_deref(), Some("2"));
                match observation.event {
                    DriverToolEvent::Started {
                        lifecycle: ToolLifecycle::Running,
                        ..
                    } => tools += 1,
                    DriverToolEvent::Updated {
                        lifecycle:
                            Some(ToolLifecycle::Terminal {
                                outcome: ToolOutcome::Unknown { .. },
                            }),
                        ..
                    } => unknown_ends += 1,
                    _ => {}
                }
            }
            SessionEventKind::Usage { tokens, .. } => usage = tokens,
            _ => {}
        }
    }
    // The CLI's conversation id, reported once, not the provisional one.
    assert_eq!(started, vec!["conv-1".to_owned()]);
    assert_eq!(text, "hello worldhello world");
    assert_eq!(tools, 2);
    assert_eq!(unknown_ends, 2);
    let usage = usage.expect("usage");
    // Two turns ran on the mock STREAM (step: 10 in / 5 out; result: 10 uncached + 2 cached = 12 in, 5 out, 1 thinking).
    assert_eq!(usage.input, 22);
    assert_eq!(usage.cached_input, 2);
    assert_eq!(usage.output, 10);
    assert_eq!(usage.reasoning_output, 1);
    assert_eq!(usage.total, 32);
    assert_eq!(usage.requests, Some(2));

    let log = read_log(&log);
    // One process for both turns: the flags are logged once.
    assert_eq!(log.matches("ARG\t--input-format").count(), 1, "{log}");
    assert!(log.contains("ARG\tstream-json"), "{log}");
    assert!(log.contains("ARG\t--model"), "{log}");
    assert!(log.contains("ARG\tgemini-3.1-pro"), "{log}");
    assert!(log.contains("ARG\t--dangerously-skip-permissions"), "{log}");
    assert!(!log.contains("ARG\t--conversation"), "{log}");
    assert_eq!(log.matches("be brief").count(), 1, "{log}");
    assert_eq!(log.matches("IN\t").count(), 2, "{log}");
    session.shutdown().await;
}

#[tokio::test]
async fn a_denying_session_keeps_the_default_mode() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let (mut spec, _events) = spec(dir.path());
    spec.permission = PermissionPolicy::Deny;
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    let command = mock_cli(dir.path(), &stream_for(true), &stream_for(false));
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    let session = driver.open(spec).await.unwrap();
    session.prompt("hi").await.unwrap();
    let args = logged_args(&read_log(&log));
    assert!(!args.contains(&"--dangerously-skip-permissions".to_owned()));
    assert!(!args.contains(&"--mode".to_owned()));
    session.shutdown().await;
}

#[tokio::test]
async fn a_guarding_session_accepts_edits_only() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let (mut spec, _events) = spec(dir.path());
    spec.permission = PermissionPolicy::Guard;
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    let command = mock_cli(dir.path(), &stream_for(true), &stream_for(false));
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    let session = driver.open(spec).await.unwrap();
    session.prompt("hi").await.unwrap();
    let log = read_log(&log);
    assert!(log.contains("ARG\t--mode"), "{log}");
    assert!(log.contains("ARG\taccept-edits"), "{log}");
    assert!(!log.contains("--dangerously-skip-permissions"), "{log}");
    session.shutdown().await;
}

#[tokio::test]
async fn resuming_names_the_conversation_before_the_first_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let (mut spec, mut events) = spec(dir.path());
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    let command = mock_cli(dir.path(), &stream_for(true), &stream_for(false));
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    let session = driver.resume("conv-9", spec).await.unwrap();
    assert_eq!(session.session_id(), "conv-9");
    let started = match events.try_recv().map(|e| e.kind) {
        Ok(SessionEventKind::Started { session_id }) => session_id,
        other => panic!("expected Started, got {other:?}"),
    };
    assert_eq!(started, "conv-9");
    session.prompt("hi").await.unwrap();
    let log = read_log(&log);
    assert!(log.contains("ARG\t--conversation"), "{log}");
    assert!(log.contains("ARG\tconv-9"), "{log}");
    session.shutdown().await;
}

#[tokio::test]
async fn an_error_result_ends_the_turn_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let windows = r#"
[Console]::Out.WriteLine('{"event":"result","result":{"conversation_id":"conv-1","status":"ERROR","response":"","error":"invalid model selection","num_turns":0}}')
[Console]::Out.Flush()
$null = [Console]::In.ReadToEnd()
"#;
    let unix = r#"printf '%s\n' '{"event":"result","result":{"conversation_id":"conv-1","status":"ERROR","response":"","error":"invalid model selection","num_turns":0}}'
cat >/dev/null
"#;
    let (spec, mut events) = spec(dir.path());
    let command = mock_cli(dir.path(), windows, unix);
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    let session = driver.open(spec).await.unwrap();
    let outcome = session.prompt("hi").await.unwrap();
    assert_eq!(outcome.stop_reason, StopReason::Error);
    let mut error = None;
    while let Ok(event) = events.try_recv() {
        if let SessionEventKind::Error { message } = event.kind {
            error = Some(message);
        }
    }
    assert_eq!(error.as_deref(), Some("invalid model selection"));
    session.shutdown().await;
}

#[tokio::test]
async fn an_interrupt_stops_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, _events) = spec(dir.path());
    let command = mock_cli(dir.path(), "Start-Sleep -Seconds 60\n", "sleep 60\n");
    let session = Arc::new(AntigravitySession::new(
        "id-1".into(),
        command,
        spec,
        None,
        Arc::default(),
    ));
    let prompt = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("hi").await }
    });
    for _ in 0..100 {
        if session.running.lock().expect("running").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    session.interrupt().await.unwrap();
    let outcome = prompt.await.unwrap().unwrap();
    assert_eq!(outcome.stop_reason, StopReason::Cancelled);
}

#[test]
fn model_efforts_suppresses_suffixed_and_unsupported_models_and_derives_base_levels() {
    let driver = AntigravityDriver::new(
        "antigravity",
        Cli::at(vec!["agy".into()]),
        vec!["gemini-3.8-flash".into()],
    );
    // Before `agy models` answers, suffixed slugs and `auto`/orchestrator still take no
    // separate `--effort`, while bare fallback slugs defer to the plugin's defaults (`None`).
    assert_eq!(driver.model_efforts("gemini-4-neon-xhigh"), Some(vec![]));
    assert_eq!(driver.model_efforts("gpt-oss-120b-medium"), Some(vec![]));
    assert_eq!(driver.model_efforts("auto"), Some(vec![]));
    assert_eq!(
        driver.model_efforts("gemini-pro-orchestrator-neon"),
        Some(vec![])
    );
    assert_eq!(driver.model_efforts("gemini-3.8-flash"), None);

    *driver.listed.lock().unwrap() = vec![
        "gemini-4-neon-high".into(),
        "gemini-4-neon-xhigh".into(),
        "gemini-4-neon-medium".into(),
        "gemini-4-neon-low".into(),
        "claude-opus-5-5-high".into(),
        "claude-opus-5-5-low".into(),
        "claude-opus-5-5-medium".into(),
        "gpt-oss-120b-medium".into(),
    ];
    assert_eq!(driver.model_efforts("gemini-4-neon-xhigh"), Some(vec![]));
    assert_eq!(
        driver.model_efforts("gemini-4-neon"),
        Some(vec![
            "low".into(),
            "medium".into(),
            "high".into(),
            "xhigh".into()
        ])
    );
    assert_eq!(
        driver.model_efforts("claude-opus-5-5"),
        Some(vec!["low".into(), "medium".into(), "high".into()])
    );
    assert_eq!(
        driver.model_efforts("gpt-oss-120b"),
        Some(vec!["medium".into()])
    );
}

#[test]
fn resolve_model_effort_never_emits_conflicting_or_unsupported_effort() {
    let listed = vec![
        "gemini-4-neon-low".to_owned(),
        "gemini-4-neon-medium".to_owned(),
        "gemini-4-neon-high".to_owned(),
        "gemini-4-neon-xhigh".to_owned(),
        "claude-opus-5-5-low".to_owned(),
        "claude-opus-5-5-medium".to_owned(),
        "claude-opus-5-5-high".to_owned(),
    ];
    // Effort-suffixed model + conflicting effort: keep the slug and drop `--effort`.
    assert_eq!(
        resolve_model_effort(Some("gemini-4-neon-xhigh"), Some("medium"), &listed),
        (Some("gemini-4-neon-xhigh".into()), None)
    );
    assert_eq!(
        resolve_model_effort(Some("gemini-4-neon-xhigh"), Some("xhigh"), &listed),
        (Some("gemini-4-neon-xhigh".into()), None)
    );
    // Models `agy` refuses `--effort` for.
    assert_eq!(
        resolve_model_effort(Some("auto"), Some("medium"), &listed),
        (Some("auto".into()), None)
    );
    assert_eq!(
        resolve_model_effort(
            Some("gemini-pro-orchestrator-neon"),
            Some("medium"),
            &listed
        ),
        (Some("gemini-pro-orchestrator-neon".into()), None)
    );
    // Bare base model + supported effort passes both; unsupported effort (`max`/`xhigh`) drops `--effort`.
    assert_eq!(
        resolve_model_effort(Some("gemini-4-neon"), Some("medium"), &listed),
        (Some("gemini-4-neon".into()), Some("medium".into()))
    );
    assert_eq!(
        resolve_model_effort(Some("gemini-4-neon"), Some("max"), &listed),
        (Some("gemini-4-neon".into()), None)
    );
    assert_eq!(
        resolve_model_effort(Some("claude-opus-5-5"), Some("xhigh"), &listed),
        (Some("claude-opus-5-5".into()), None)
    );
    // Bare fallback when `listed` is empty still forwards `--effort`.
    assert_eq!(
        resolve_model_effort(Some("gemini-3.8-flash"), Some("high"), &[]),
        (Some("gemini-3.8-flash".into()), Some("high".into()))
    );
    // Effort without an explicit model still passes `--effort`.
    assert_eq!(
        resolve_model_effort(None, Some("medium"), &listed),
        (None, Some("medium".into()))
    );
}

#[tokio::test]
async fn suffixed_model_drops_conflicting_effort_and_clearing_effort_works_on_bare_model() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let (mut spec, _events) = spec(dir.path());
    spec.agent.model = Some("gemini-4-neon-xhigh".into());
    spec.agent.config = json!({ "effort": "medium" });
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    let command = mock_cli(dir.path(), &stream_for(true), &stream_for(false));
    let driver = AntigravityDriver::new("antigravity", Cli::at(command), vec![]);
    let session = driver.open(spec).await.unwrap();

    // Turn 1: `gemini-4-neon-xhigh` with stale `config.effort = "medium"` must not pass `--effort`.
    session.prompt("turn 1").await.unwrap();
    let args1 = logged_args(&read_log(&log));
    assert!(
        args1
            .windows(2)
            .any(|w| w == ["--model", "gemini-4-neon-xhigh"]),
        "{args1:?}"
    );
    assert!(!args1.contains(&"--effort".to_owned()), "{args1:?}");

    // Turn 2: switching to a bare model with explicit effort passes both flags.
    std::fs::write(&log, "").unwrap();
    session
        .set_model(Some("gemini-3.8-flash"), Some("high"))
        .await
        .unwrap();
    session.prompt("turn 2").await.unwrap();
    let args2 = logged_args(&read_log(&log));
    assert!(
        args2
            .windows(2)
            .any(|w| w == ["--model", "gemini-3.8-flash"]),
        "{args2:?}"
    );
    assert!(
        args2.windows(2).any(|w| w == ["--effort", "high"]),
        "{args2:?}"
    );

    // Turn 3: clearing effort with `Some("")` drops `--effort` on the restarted process.
    std::fs::write(&log, "").unwrap();
    session
        .set_model(Some("gemini-3.8-flash"), Some(""))
        .await
        .unwrap();
    session.prompt("turn 3").await.unwrap();
    let args3 = logged_args(&read_log(&log));
    assert!(
        args3
            .windows(2)
            .any(|w| w == ["--model", "gemini-3.8-flash"]),
        "{args3:?}"
    );
    assert!(!args3.contains(&"--effort".to_owned()), "{args3:?}");

    session.shutdown().await;
}

#[test]
fn run_command_extracts_title_command_output_exit_code_and_duration() {
    let step = wire::Step {
        state: "DONE".into(),
        step_type: "tool".into(),
        tool_name: Some("run_command".into()),
        duration_seconds: Some(1.25),
        tool_info: Some(wire::ToolInfo {
            name: Some("run_command".into()),
            parameters: Some(serde_json::json!({
                "CommandLine": "cargo test -p crossagents-core",
                "toolSummary": "Run core tests"
            })),
            output: Some(
                "Created At: 2026-11-22\nCommand exited with code 1.\n\nCommand output:\nfailed\n"
                    .into(),
            ),
            error: None,
            error_type: None,
            exit_code: Some(1),
        }),
        ..wire::Step::default()
    };
    assert_eq!(
        tool_title("run_command", step.tool_info.as_ref()),
        "cargo test -p crossagents-core"
    );
    let detail = tool_detail("run_command", &step);
    assert_eq!(
        detail.command.as_deref(),
        Some("cargo test -p crossagents-core")
    );
    assert_eq!(detail.exit_code, Some(1));
    assert_eq!(detail.duration_ms, Some(1250));
    assert!(detail.output.as_deref().unwrap().contains("failed"));
    assert!(detail.arguments.is_none());
    assert!(detail.result.is_none());
}

#[test]
fn usage_tracker_includes_cache_read_in_context_and_rebases_on_resume() {
    // Fresh session with two steps in a turn (matches real agy 1.5.14 output):
    // step 1: 8752 uncached, 0 cached, 36 out
    // step 2: 2164 uncached, 6711 cached, 1 out -> actual context is 2164 + 6711 + 1 = 8876
    // result: 10916 uncached, 6711 cached, 37 out
    let mut fresh = UsageTracker::new(false);
    fresh.start_turn();
    let (used1, t1) = fresh
        .on_step(wire::Usage {
            input: 8752,
            output: 36,
            thinking: 0,
            cache_read: 0,
            total: 8788,
        })
        .unwrap();
    assert_eq!(used1, 8788);
    assert_eq!(t1.input, 8752);
    assert_eq!(t1.requests, Some(1));

    let (used2, t2) = fresh
        .on_step(wire::Usage {
            input: 2164,
            output: 1,
            thinking: 0,
            cache_read: 6711,
            total: 2165,
        })
        .unwrap();
    assert_eq!(used2, 8876);
    assert_eq!(t2.input, 8752 + 2164 + 6711);
    assert_eq!(t2.cached_input, 6711);
    assert_eq!(t2.total, 8752 + 2164 + 6711 + 37);
    assert_eq!(t2.requests, Some(2));

    let (used_end, t_end) = fresh.on_result(wire::Usage {
        input: 10916,
        output: 37,
        thinking: 12,
        cache_read: 6711,
        total: 10953,
    });
    assert_eq!(used_end, 8876);
    assert_eq!(t_end.input, 17627);
    assert_eq!(t_end.cached_input, 6711);
    assert_eq!(t_end.output, 37);
    assert_eq!(t_end.reasoning_output, 12);
    assert_eq!(t_end.total, 17664);

    // Resumed session: prior turns totaled (11905 uncached, 7744 cached, 2 out).
    // Turn 3 step: 2241 uncached, 7824 cached, 1 out.
    // Turn 3 result: 14146 uncached, 15568 cached, 3 out (conversation cumulative).
    let mut resumed = UsageTracker::new(true);
    resumed.start_turn();
    let (r_used, r_step) = resumed
        .on_step(wire::Usage {
            input: 2241,
            output: 1,
            thinking: 0,
            cache_read: 7824,
            total: 2242,
        })
        .unwrap();
    assert_eq!(r_used, 10066);
    assert_eq!(r_step.input, 10065);
    assert_eq!(r_step.cached_input, 7824);

    let (r_end_used, r_end) = resumed.on_result(wire::Usage {
        input: 14146,
        output: 3,
        thinking: 0,
        cache_read: 15568,
        total: 14149,
    });
    assert_eq!(r_end_used, 10066);
    // Must count ONLY turn 3, never double-counting turns 1-2.
    assert_eq!(r_end.input, 10065);
    assert_eq!(r_end.cached_input, 7824);
    assert_eq!(r_end.output, 1);
    assert_eq!(r_end.total, 10066);
}

#[tokio::test]
async fn solo_and_crossagents_emit_no_mcp_warning_while_other_servers_do() {
    let dir = tempfile::tempdir().unwrap();

    // Solo session with no per-session MCP servers: zero MCP warnings.
    let (solo_spec, mut solo_events) = spec(dir.path());
    assert!(solo_spec.mcp_servers.is_empty());
    let solo_session = AntigravitySession::new(
        "solo".into(),
        vec!["agy".into()],
        solo_spec,
        None,
        Arc::default(),
    );
    solo_session.shutdown().await;
    let mut solo_warnings = Vec::new();
    while let Ok(ev) = solo_events.try_recv() {
        if let SessionEventKind::Warning { message } = ev.kind {
            solo_warnings.push(message);
        }
    }
    assert!(solo_warnings.is_empty(), "{solo_warnings:?}");

    // The collaboration server is registered globally at launch, not warned about.
    let (mut team_spec, mut team_events) = spec(dir.path());
    team_spec.mcp_servers.push(crossagents_core::McpServerSpec {
        name: "crossagents".into(),
        command: PathBuf::from("crossagents"),
        args: vec!["mcp".into()],
        env: std::collections::BTreeMap::new(),
    });
    let team_session = AntigravitySession::new(
        "team".into(),
        vec!["agy".into()],
        team_spec,
        None,
        Arc::default(),
    );
    team_session.shutdown().await;
    let mut team_warnings = Vec::new();
    while let Ok(ev) = team_events.try_recv() {
        if let SessionEventKind::Warning { message } = ev.kind {
            team_warnings.push(message);
        }
    }
    assert!(team_warnings.is_empty(), "{team_warnings:?}");

    // A hub server other than crossagents still cannot be mounted per session.
    let (mut extra_spec, mut extra_events) = spec(dir.path());
    extra_spec
        .mcp_servers
        .push(crossagents_core::McpServerSpec {
            name: "custom".into(),
            command: PathBuf::from("custom-mcp"),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
        });
    let extra_session = AntigravitySession::new(
        "extra".into(),
        vec!["agy".into()],
        extra_spec,
        None,
        Arc::default(),
    );
    extra_session.shutdown().await;
    let mut extra_warnings = Vec::new();
    while let Ok(ev) = extra_events.try_recv() {
        if let SessionEventKind::Warning { message } = ev.kind {
            extra_warnings.push(message);
        }
    }
    assert_eq!(
        extra_warnings,
        [
            "Antigravity CLI（agy）不能按会话挂载 MCP「custom」（只读取全局 ~/.gemini/config/mcp_config.json）。本次未挂载这些服务器；你全局配置里的其他 MCP 会保留。"
        ]
    );
}

#[tokio::test]
async fn session_credentials_reach_headless_and_acp_and_stay_out_of_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.txt");
    let config = dir.path().join(".gemini/config/mcp_config.json");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        r#"{
  // kept
  "mcpServers": {
    "agent-hud": {
      "command": "/bin/echo",
      "args": ["--mcp"],
      "env": {"GITHUB_TOKEN": "ghp_user"}
    }
  }
}
"#,
    )
    .unwrap();
    let token = "ca-session-secret-not-on-disk";
    let url = "http://127.0.0.1:47211";
    let (mut spec, _) = spec(dir.path());
    spec.env
        .push(("CROSSAGENTS_AGY_TEST_LOG".into(), log.display().to_string()));
    spec.env
        .push(("HOME".into(), dir.path().display().to_string()));
    spec.env
        .push(("USERPROFILE".into(), dir.path().display().to_string()));
    spec.mcp_servers.push(crossagents_core::McpServerSpec {
        name: "crossagents".into(),
        command: PathBuf::from("/bin/crossagents"),
        args: vec!["mcp".into()],
        env: std::collections::BTreeMap::from([
            ("CROSSAGENTS_URL".into(), url.into()),
            ("CROSSAGENTS_AGENT_TOKEN".into(), token.into()),
        ]),
    });
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true},"sessionCapabilities":{"resume":{},"close":{}}}}}"#;
    let resume = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
    let prompt_result = r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#;
    let close = r#"{"jsonrpc":"2.0","id":4,"result":{}}"#;
    let result = r#"{"event":"result","result":{"conversation_id":"conv-1","status":"SUCCESS","response":"ok","num_turns":1}}"#;
    let windows = format!(
        r#"
$ErrorActionPreference = 'Stop'
$log = $env:CROSSAGENTS_AGY_TEST_LOG
Add-Content -Path $log -Value ("ENV`t" + $env:CROSSAGENTS_URL + "`t" + $env:CROSSAGENTS_AGENT_TOKEN)
if ($args[0] -eq 'acp') {{
  foreach ($response in @('{init}', '{resume}', '{prompt_result}', '{close}')) {{
    $null = [Console]::In.ReadLine()
    [Console]::Out.WriteLine($response)
    [Console]::Out.Flush()
  }}
  exit
}}
while ($true) {{
  $line = [Console]::In.ReadLine()
  if ($null -eq $line) {{ break }}
  [Console]::Out.WriteLine('{result}')
  [Console]::Out.Flush()
}}
"#
    );
    let unix = format!(
        r#"
log="$CROSSAGENTS_AGY_TEST_LOG"
printf 'ENV\t%s\t%s\n' "$CROSSAGENTS_URL" "$CROSSAGENTS_AGENT_TOKEN" >> "$log"
if [ "$1" = acp ]; then
  for response in '{init}' '{resume}' '{prompt_result}' '{close}'; do
    IFS= read -r line || exit 1
    printf '%s\n' "$response"
  done
  exit
fi
while IFS= read -r line; do
  printf '%s\n' '{result}'
done
"#
    );
    let command = mock_cli(dir.path(), &windows, &unix);
    let session = AntigravityDriver::new("antigravity", Cli::at(command), vec![])
        .open(spec)
        .await
        .unwrap();
    assert_eq!(
        session.prompt("hello").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    let shot = dir.path().join("shot.png");
    std::fs::write(&shot, b"\x89PNG\r\n\x1a\n").unwrap();
    let outcome = session
        .prompt_with(&Prompt {
            text: "look".into(),
            attachments: vec![crossagents_core::Attachment {
                id: "shot".into(),
                name: "shot.png".into(),
                mime: "image/png".into(),
                size: 8,
                path: shot,
            }],
        })
        .await
        .unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    session.shutdown().await;

    let log = read_log(&log);
    let envs: Vec<_> = log
        .lines()
        .filter(|line| line.starts_with("ENV\t"))
        .collect();
    assert_eq!(
        envs,
        [
            format!("ENV\t{url}\t{token}"),
            format!("ENV\t{url}\t{token}")
        ],
        "{log}"
    );
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(!text.contains(token), "{text}");
    assert!(!text.contains(url), "{text}");
    assert!(!text.contains("CROSSAGENTS_AGENT_TOKEN"), "{text}");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["mcpServers"]["agent-hud"]["env"]["GITHUB_TOKEN"],
        "ghp_user"
    );
    assert_eq!(
        value["mcpServers"]["crossagents"]["command"],
        "/bin/crossagents"
    );
    assert!(value["mcpServers"]["crossagents"].get("env").is_none());
}

#[tokio::test]
async fn write_failure_resets_running_flag() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, _events) = spec(dir.path());
    let session = AntigravitySession::new(
        "broken-stdin".into(),
        vec!["agy".into()],
        spec,
        None,
        Arc::default(),
    );
    session.install_broken_stdin_for_test().await;

    let outcome = session.prompt("hello").await.unwrap();
    assert_eq!(outcome.stop_reason, StopReason::Error);
    assert!(
        session.running.lock().unwrap().is_none(),
        "running flag must be cleared when stdin.write_all fails"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn child_mutex_is_not_held_during_streaming_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, mut events) = spec(dir.path());
    let first_step = r#"{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"hello "}}"#;
    let result_line = r#"{"event":"result","result":{"conversation_id":"conv-1","status":"SUCCESS","response":"hello","num_turns":1}}"#;
    let windows = format!(
        "$null = [Console]::In.ReadLine()\n\
         [Console]::Out.WriteLine('{first_step}')\n\
         [Console]::Out.Flush()\n\
         Start-Sleep -Milliseconds 350\n\
         [Console]::Out.WriteLine('{result_line}')\n\
         [Console]::Out.Flush()\n\
         $null = [Console]::In.ReadToEnd()\n"
    );
    let unix = format!(
        "IFS= read -r _line || exit 1\n\
         printf '%s\\n' '{first_step}'\n\
         sleep 0.35\n\
         printf '%s\\n' '{result_line}'\n\
         cat >/dev/null\n"
    );
    let command = mock_cli(dir.path(), &windows, &unix);
    let session = Arc::new(AntigravitySession::new(
        "nonblocking".into(),
        command,
        spec,
        None,
        Arc::default(),
    ));
    let turn = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("hello").await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = events.recv().await {
            if matches!(ev.kind, SessionEventKind::Output { .. }) {
                break;
            }
        }
    })
    .await
    .expect("must receive streaming output");
    assert!(
        session.child.try_lock().is_ok(),
        "self.child mutex must not be held across the streaming turn loop"
    );
    let outcome = turn.await.unwrap().unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(session.running.lock().unwrap().is_none());
    session.shutdown().await;
}
