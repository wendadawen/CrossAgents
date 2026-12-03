use super::files::parse_model_windows;
use super::*;
use crate::locate::{Install, Locator};
use crossagents_core::{Agent, AgentId, AgentStatus, McpServerSpec};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn model_list_names_that_state_a_window_give_it() {
    let w = parse_model_windows(
        "Available models\n\nauto - Auto (default)\nclaude-opus-5-thinking-high - Claude Opus 5 1M Thinking\ngpt-5.6-sol-high - GPT-5.6 Sol 1M High\ngrok-4.7-high - Grok 4.7  High\ncomposer-2.5 - Composer 2.5\nx-200 - Some 200K Model\nbad-inf - Some infM Model\nbad-nan - Some NaNM Model\n",
    );
    assert_eq!(w.get("claude-opus-5-thinking-high"), Some(&1_000_000));
    assert_eq!(w.get("gpt-5.6-sol-high"), Some(&1_000_000));
    assert_eq!(w.get("x-200"), Some(&200_000));
    assert_eq!(w.get("grok-4.7-high"), None);
    assert_eq!(w.get("composer-2.5"), None);
    assert_eq!(w.get("auto"), None);
    assert_eq!(w.get("bad-inf"), None);
    assert_eq!(w.get("bad-nan"), None);
}

#[tokio::test]
async fn cli_command_withholds_internal_and_inherited_env() {
    let env = vec![
        (crossagents_core::EGRESS_ENV.to_owned(), "direct".to_owned()),
        ("HTTPS_PROXY".to_owned(), String::new()),
        ("CURSOR_API_KEY".to_owned(), "account-key".to_owned()),
    ];
    let cmd = files::cli_command(
        Path::new("cursor-agent"),
        &["--list-models".to_owned()],
        Path::new("."),
        &env,
    )
    .await
    .unwrap();
    let envs: BTreeMap<String, Option<String>> = cmd
        .as_std()
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(!envs.contains_key(crossagents_core::EGRESS_ENV));
    assert_eq!(envs.get("HTTPS_PROXY"), Some(&None), "empty proxy removes");
    assert!(!crossagents_core::is_inherited_account_env_key(
        "CURSOR_API_KEY"
    ));
    assert_eq!(
        envs.get("CURSOR_API_KEY"),
        Some(&Some("account-key".to_owned())),
        "the account's own value wins"
    );
    for key in crossagents_core::inherited_account_env_keys() {
        assert_eq!(envs.get(&key), Some(&None), "{key} must not be inherited");
    }
}

#[test]
fn platform_permission_validation() {
    for permission in [PermissionPolicy::Guard, PermissionPolicy::Deny] {
        let error = validate_platform_permission(true, permission)
            .unwrap_err()
            .to_string();
        assert!(error.contains("only on macOS and Linux"));
        assert!(error.contains("enable bypass"));
        assert!(error.contains("without a sandbox or per-action confirmation"));
        assert!(error.contains("commands run as your user"));
        assert!(validate_platform_permission(false, permission).is_ok());
    }
    assert!(validate_platform_permission(true, PermissionPolicy::Bypass).is_ok());
    assert!(validate_platform_permission(false, PermissionPolicy::Bypass).is_ok());
}

fn spec(cwd: &Path) -> (SessionSpec, mpsc::UnboundedReceiver<SessionEvent>) {
    let (events, rx) = mpsc::unbounded_channel();
    (
        SessionSpec {
            agent: Agent {
                id: AgentId::new(),
                name: "Cursor".into(),
                name_source: Default::default(),
                plugin: "cursor".into(),
                driver: None,
                model: Some("gpt-5".into()),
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
            env: vec![],
            events,
            context_windows: Default::default(),
        },
        rx,
    )
}

fn server() -> McpServerSpec {
    McpServerSpec {
        name: "crossagents".into(),
        command: "hub executable".into(),
        args: vec!["mcp".into()],
        env: BTreeMap::from([("TOKEN".into(), "literal ${HOME} %USERPROFILE% 中文".into())]),
    }
}

// Exercise the real launcher without requiring Cursor or a signed-in account.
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

#[tokio::test]
async fn open_creates_chat_and_each_turn_resumes_it() {
    let root = tempfile::tempdir().unwrap();
    let command = mock_cli(
        root.path(),
        r#"
if ($args[0] -eq 'create-chat') { Write-Output 'created-chat'; exit 0 }
if (-not ($args -contains '--resume=created-chat')) { exit 2 }
$args | Add-Content -LiteralPath $env:CROSSAGENTS_CURSOR_TEST_LOG
Write-Output '{"type":"assistant","timestamp_ms":1,"message":{"content":[{"text":"hello"}]}}'
Write-Output '{"type":"result","subtype":"success","is_error":false,"result":"hello","session_id":"created-chat"}'
"#,
        r#"
if [ "$1" = create-chat ]; then printf 'created-chat\n'; exit 0; fi
case " $* " in *' --resume=created-chat '*) ;; *) exit 2;; esac
printf '%s\n' "$@" >> "$CROSSAGENTS_CURSOR_TEST_LOG"
printf '%s\n' '{"type":"assistant","timestamp_ms":1,"message":{"content":[{"text":"hello"}]}}' '{"type":"result","subtype":"success","is_error":false,"result":"hello","session_id":"created-chat"}'
"#,
    );
    let driver = CursorNativeDriver::new("cursor", Cli::at(command), vec![]);
    let (mut spec, mut rx) = spec(root.path());
    let log = root.path().join("argv.txt");
    spec.env.push((
        "CROSSAGENTS_CURSOR_TEST_LOG".into(),
        log.display().to_string(),
    ));
    spec.instructions = Some("opening instructions".into());
    let session = driver.open(spec).await.unwrap();
    assert_eq!(session.session_id(), "created-chat");
    assert_eq!(
        session
            .prompt("--prompt starts with dash")
            .await
            .unwrap()
            .stop_reason,
        StopReason::EndTurn
    );
    session.set_model(Some("next-model"), None).await.unwrap();
    assert_eq!(
        session.prompt("second").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    let argv = std::fs::read_to_string(log).unwrap();
    assert_eq!(argv.matches("--resume=created-chat").count(), 2);
    assert_eq!(argv.matches("opening instructions").count(), 1);
    assert_eq!(argv.matches("--model=gpt-5").count(), 1);
    assert_eq!(argv.matches("--model=next-model").count(), 1);
    let mut text = String::new();
    while let Ok(event) = rx.try_recv() {
        if let SessionEventKind::Output { text: part, .. } = event.kind {
            text.push_str(&part);
        }
    }
    assert_eq!(text, "hellohello");
    session.shutdown().await;
}

#[tokio::test]
async fn failed_or_empty_create_chat_returns_agent_error() {
    for (windows, unix) in [
        (
            "[Console]::Error.WriteLine('create failed'); exit 7",
            "echo 'create failed' >&2; exit 7",
        ),
        ("exit 0", "exit 0"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let command = mock_cli(root.path(), windows, unix);
        let driver = CursorNativeDriver::new("cursor", Cli::at(command), vec![]);
        assert!(matches!(
            driver.open(spec(root.path()).0).await,
            Err(CoreError::Agent(_))
        ));
    }
}

fn alive(pid: &str) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    } else {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }
}

// The real CLI prints the id but keeps running while stdout is a pipe.
#[tokio::test]
async fn create_chat_that_keeps_running_is_killed_after_the_id() {
    let root = tempfile::tempdir().unwrap();
    let pid_file = root.path().join("pid.txt");
    let command = mock_cli(
        root.path(),
        r#"
Set-Content -LiteralPath $env:CROSSAGENTS_CURSOR_TEST_PID -Value $PID
Write-Output 'lingering-chat'
Start-Sleep -Seconds 60
"#,
        r#"
echo $$ > "$CROSSAGENTS_CURSOR_TEST_PID"
printf 'lingering-chat\n'
sleep 60
"#,
    );
    let driver = CursorNativeDriver::new("cursor", Cli::at(command), vec![]);
    let (mut spec, _rx) = spec(root.path());
    spec.env.push((
        "CROSSAGENTS_CURSOR_TEST_PID".into(),
        pid_file.display().to_string(),
    ));
    let started = std::time::Instant::now();
    let session = tokio::time::timeout(Duration::from_secs(20), driver.open(spec))
        .await
        .expect("open must not wait for create-chat to exit")
        .unwrap();
    assert!(started.elapsed() < PROCESS_TIMEOUT / 2);
    assert_eq!(session.session_id(), "lingering-chat");
    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    assert!(!pid.is_empty());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while alive(&pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "create-chat process {pid} is still alive"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    session.shutdown().await;
}

#[tokio::test]
async fn interrupt_kills_the_turn_and_reports_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let command = mock_cli(root.path(), "Start-Sleep -Seconds 60", "exec sleep 60");
    let (spec, _rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), command, spec).unwrap();
    let prompt = session.prompt("wait");
    let interrupt = async {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if session.running.lock().unwrap().is_some() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(session.suspend().await.is_err());
        session.interrupt().await.unwrap();
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(prompt, interrupt)
    })
    .await
    .unwrap();
    assert_eq!(outcome.unwrap().stop_reason, StopReason::Cancelled);
    session.shutdown().await;
}

#[test]
fn argv_preserves_values_and_a_prompt_starting_with_dash() {
    let args = wire::chat_args(&ChatArgs {
        session_id: "chat",
        cwd: Path::new("workspace with spaces"),
        prompt: "--model=evil\nmessage",
        model: Some("gpt-5"),
        bypass: true,
        plugin: Some(Path::new("plugin dir")),
    });
    assert_eq!(
        args,
        [
            "-p",
            "--output-format=stream-json",
            "--stream-partial-output",
            "--resume=chat",
            "--model=gpt-5",
            "--force",
            "--workspace=workspace with spaces",
            "--plugin-dir=plugin dir",
            "--approve-mcps",
            "--",
            "--model=evil\nmessage"
        ]
    );
    let args = wire::chat_args(&ChatArgs {
        session_id: "chat",
        cwd: Path::new("w"),
        prompt: "hi",
        model: None,
        bypass: false,
        plugin: None,
    });
    assert_eq!(
        args,
        [
            "-p",
            "--output-format=stream-json",
            "--stream-partial-output",
            "--resume=chat",
            "--trust",
            "--sandbox=enabled",
            "--workspace=w",
            "--",
            "hi"
        ]
    );
}

#[tokio::test]
async fn plugin_is_private_and_shutdown_removes_it() {
    let root = tempfile::tempdir().unwrap();
    let (mut spec, _rx) = spec(root.path());
    spec.mcp_servers = vec![server()];
    let session = CursorSession::new("chat".into(), vec!["unused-cli".into()], spec).unwrap();
    let dir = session.files.dir.clone();
    assert!(dir.starts_with(std::env::temp_dir()));
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("crossagents-cursor-")
    );
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("plugin.json")).unwrap()).unwrap();
    assert_eq!(
        manifest,
        json!({
            "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
            "name": "crossagents",
            "displayName": "crossagents"
        })
    );
    let mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(
            dir.join("mcp.json")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let server = server();
    assert_eq!(
        mcp,
        json!({"mcpServers":{"crossagents":{"command":server.command,"args":server.args,"env":server.env}}})
    );
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    session.shutdown().await;
    assert!(!dir.exists());
}

#[test]
fn no_servers_make_no_directory_and_long_messages_use_utf16_length() {
    let files = SessionFiles::new(&[]).unwrap();
    assert!(!files.dir.exists());
    assert!(files.plugin().is_none());
    let root = tempfile::tempdir().unwrap();
    let (mut spec, _rx) = spec(root.path());
    spec.instructions = Some("instructions".into());
    let session = CursorSession::new("chat".into(), vec!["unused-cli".into()], spec).unwrap();
    assert_eq!(
        session.prompt_text(&Prompt::text("first")).unwrap(),
        "instructions\n\nfirst"
    );
    assert_eq!(
        session.prompt_text(&Prompt::text("second")).unwrap(),
        "second"
    );
    let long = "😀".repeat(12_001);
    assert!(long.chars().count() < crate::argv::PROMPT_ARG_LIMIT);
    let text = session.prompt_text(&Prompt::text(&long)).unwrap();
    assert!(text.contains("treat it as the message itself"));
    let paths: Vec<_> = std::fs::read_dir(&session.files.dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(paths.len(), 1);
    assert!(
        paths[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("message-")
    );
    assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), long);
    assert!(session.files.plugin().is_none());
    let dir = session.files.dir.clone();
    drop(session);
    assert!(!dir.exists());
}

/// A fake Cursor install: `agent.cmd` plus the `versions\<date>\` layout
/// `cursor-agent.ps1` selects. The files are empty; nothing is executed.
fn cursor_install(root: &Path, version: &str) -> PathBuf {
    let cmd = root.join("agent.cmd");
    std::fs::write(&cmd, b"@echo off\r\n").unwrap();
    let dir = root.join("versions").join(version);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("node.exe"), b"").unwrap();
    std::fs::write(dir.join("index.js"), b"").unwrap();
    cmd
}

#[test]
fn a_resolved_shim_keeps_a_newline_and_a_long_prompt_still_goes_in_a_file() {
    let root = tempfile::tempdir().unwrap();
    let cmd = cursor_install(root.path(), "2026.11.05-86047df");
    let (spec, _rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), vec![cmd.display().to_string()], spec).unwrap();
    assert_eq!(
        session.prompt_text(&Prompt::text("one\ntwo")).unwrap(),
        "one\ntwo"
    );
    assert!(
        std::fs::read_dir(&session.files.dir).is_err(),
        "a newline must not be written out to a file"
    );
    let long = "😀".repeat(12_001);
    let text = session.prompt_text(&Prompt::text(&long)).unwrap();
    assert!(text.contains("treat it as the message itself"));
    let written = std::fs::read_dir(&session.files.dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(written.len(), 1);
    assert_eq!(std::fs::read_to_string(&written[0]).unwrap(), long);
}

#[test]
fn an_unresolved_batch_file_still_puts_a_newline_in_a_file() {
    let root = tempfile::tempdir().unwrap();
    let cmd = root.path().join("agent.cmd");
    std::fs::write(&cmd, b"@echo off\r\n").unwrap();
    let (spec, _rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), vec![cmd.display().to_string()], spec).unwrap();
    let text = session.prompt_text(&Prompt::text("one\r\ntwo")).unwrap();
    assert!(text.contains("treat it as the message itself"));
    let written = std::fs::read_dir(&session.files.dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(written.path()).unwrap(),
        "one\r\ntwo"
    );
}

#[tokio::test]
async fn absent_cli_is_not_installed_and_open_returns_agent_error() {
    let locator: Locator = toml::from_str(
        r#"
        commands = ["crossagents-definitely-no-such-cli"]
        paths = ["~/crossagents-definitely-no-such-directory/crossagents-definitely-no-such-cli"]
    "#,
    )
    .unwrap();
    let driver = CursorNativeDriver::new(
        "cursor",
        Cli::new(vec![], locator, Install::default()),
        vec![],
    );
    assert!(!driver.installed());
    let root = tempfile::tempdir().unwrap();
    assert!(matches!(
        driver.open(spec(root.path()).0).await,
        Err(CoreError::Agent(_))
    ));
}

#[tokio::test]
async fn resume_uses_supplied_id_and_model_changes_apply_to_future_turns() {
    let driver = CursorNativeDriver::new(
        "cursor",
        Cli::at(vec!["unused-cli".into()]),
        vec!["a".into()],
    );
    assert_eq!(driver.kind(), DriverKind::CursorNative);
    assert_eq!(driver.models(), ["a"]);
    assert_eq!(
        driver.capabilities(),
        Capabilities {
            streaming: true,
            interrupt: true,
            mcp: true,
            resume: true,
            set_model: true,
            usage: true,
            attachments: Some(AttachmentSupport::ALL),
            ..Capabilities::default()
        }
    );
    let root = tempfile::tempdir().unwrap();
    let (spec, _rx) = spec(root.path());
    let session = driver.resume("existing-chat", spec).await.unwrap();
    assert_eq!(session.session_id(), "existing-chat");
    session.shutdown().await;
    let (spec, _rx) = self::spec(root.path());
    let session = CursorSession::new("chat".into(), vec!["unused-cli".into()], spec).unwrap();
    session.set_model(Some("new-model"), None).await.unwrap();
    assert_eq!(session.model.lock().unwrap().as_deref(), Some("new-model"));
    session.set_model(None, None).await.unwrap();
    assert_eq!(session.model.lock().unwrap().as_deref(), Some("new-model"));
}

#[tokio::test]
async fn acp_resume_requires_explicit_unrestricted_permission() {
    let driver = CursorNativeDriver::new("cursor", Cli::at(vec!["unused-cli".into()]), vec![]);
    let root = tempfile::tempdir().unwrap();
    for permission in [
        PermissionPolicy::Bypass,
        PermissionPolicy::Guard,
        PermissionPolicy::Deny,
    ] {
        let (mut spec, _rx) = spec(root.path());
        spec.permission = permission;
        if permission != PermissionPolicy::Bypass {
            spec.agent.config = json!({"permission":"bypass"});
        }
        let result = driver.resume("cursor-acp:existing-chat", spec).await;
        assert!(matches!(result, Err(CoreError::Agent(message)) if message.contains("explicit")));
    }
}

#[tokio::test]
async fn default_permission_with_mcp_keeps_the_headless_protocol() {
    let root = tempfile::tempdir().unwrap();
    let command = mock_cli(
        root.path(),
        "if ($args[0] -eq 'create-chat') { Write-Output 'headless-chat' } else { exit 1 }",
        "[ \"$1\" = create-chat ] || exit 1; printf 'headless-chat\\n'",
    );
    let driver = CursorNativeDriver::new("cursor", Cli::at(command), vec![]);
    let (mut spec, mut rx) = spec(root.path());
    spec.mcp_servers = vec![server()];
    let session = driver.open(spec).await.unwrap();
    assert_eq!(session.session_id(), "headless-chat");
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::Warning { message } if message.contains("explicit unrestricted permission setting"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn duplicate_session_mcp_names_fail_before_cli_launch() {
    let root = tempfile::tempdir().unwrap();
    let driver = CursorNativeDriver::new("cursor", Cli::at(vec!["unused-cli".into()]), vec![]);
    let (mut spec, _rx) = spec(root.path());
    spec.mcp_servers = vec![server(), server()];
    assert!(
        matches!(driver.open(spec).await, Err(CoreError::Agent(message)) if message.contains("duplicate Cursor session MCP server"))
    );
}

#[tokio::test]
async fn explicit_mcp_session_uses_acp_and_reloads_with_only_current_servers() {
    let root = tempfile::tempdir().unwrap();
    let log = root.path().join("rpc.jsonl");
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}"#;
    let created = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture-chat","configOptions":[{"id":"model","category":"model","type":"select","currentValue":"gpt-5","options":[{"value":"gpt-5","name":"GPT-5"},{"value":"next","name":"Next"}]}]}}"#;
    let configured = r#"{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"model","category":"model","type":"select","currentValue":"next","options":[{"value":"gpt-5","name":"GPT-5"},{"value":"next","name":"Next"}]}]}}"#;
    let replay = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-chat","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old history"}}}}"#;
    let approval = r#"{"jsonrpc":"2.0","id":42,"method":"session/request_permission","params":{"sessionId":"fixture-chat","toolCall":{"toolCallId":"tool-1","title":"probe: ping","kind":"other"},"options":[{"optionId":"allow-once","kind":"allow_once"},{"optionId":"allow-always","kind":"allow_always"},{"optionId":"reject-once","kind":"reject_once"}]}}"#;
    let result = r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#;
    let windows = format!(
        r#"
if ($args[0] -ne 'acp') {{ exit 1 }}
foreach ($r in @('{init}', '{created}', '{configured}', '{approval}', '{result}')) {{
  $line = [Console]::In.ReadLine()
  Add-Content -Path $env:ACP_TEST_LOG -Value $line
  if ($line.Contains('session/load')) {{ [Console]::Out.WriteLine('{replay}') }}
  [Console]::Out.WriteLine($r)
  [Console]::Out.Flush()
}}
"#
    );
    let unix = format!(
        r#"
[ "$1" = acp ] || exit 1
for r in '{init}' '{created}' '{configured}' '{approval}' '{result}'; do
  IFS= read -r line || exit 2
  printf '%s\n' "$line" >> "$ACP_TEST_LOG"
  case "$line" in *'session/load'*) printf '%s\n' '{replay}';; esac
  printf '%s\n' "$r"
done
"#
    );
    let driver = CursorNativeDriver::new(
        "cursor",
        Cli::at(mock_cli(root.path(), &windows, &unix)),
        vec![],
    );
    let make_spec = |name: &str, value: &str| {
        let (mut spec, rx) = spec(root.path());
        spec.agent.config = json!({"permission":"bypass"});
        spec.mcp_servers = vec![McpServerSpec {
            name: name.into(),
            env: BTreeMap::from([("TOKEN".into(), value.into())]),
            ..server()
        }];
        spec.env
            .push(("ACP_TEST_LOG".into(), log.display().to_string()));
        (spec, rx)
    };
    let (mut first, mut rx) = make_spec("first-server", "first-token");
    first.agent.model = Some("next".into());
    let session = driver.open(first).await.unwrap();
    let id = session.session_id().to_owned();
    assert_eq!(id, "cursor-acp:fixture-chat");
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::Started { session_id } if session_id == id)
    );
    assert_eq!(
        session.prompt("first").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    session.suspend().await.unwrap();

    let (second, mut rx) = make_spec("second-server", "rotated-token");
    let session = driver.resume(&id, second).await.unwrap();
    assert_eq!(session.session_id(), id);
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::Started { session_id } if session_id == id)
    );
    session.set_model(Some("next"), None).await.unwrap();
    assert_eq!(
        session.prompt("second").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    session.shutdown().await;

    let messages: Vec<Value> = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).unwrap())
        .collect();
    let new = messages
        .iter()
        .find(|m| m["method"] == "session/new")
        .unwrap();
    let load = messages
        .iter()
        .find(|m| m["method"] == "session/load")
        .unwrap();
    assert_eq!(new["params"]["mcpServers"][0]["name"], "first-server");
    assert_eq!(
        new["params"]["mcpServers"][0]["env"][0]["value"],
        "first-token"
    );
    assert_eq!(load["params"]["sessionId"], "fixture-chat");
    assert_eq!(load["params"]["mcpServers"][0]["name"], "second-server");
    assert_eq!(
        load["params"]["mcpServers"][0]["env"][0]["value"],
        "rotated-token"
    );
    assert_eq!(load["params"]["mcpServers"].as_array().unwrap().len(), 1);
    assert_eq!(messages.iter().filter(|m| m["method"] == "session/set_config_option" && m["params"]["value"] == "next").count(), 2);
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["id"] == 42 && m["result"]["outcome"]["optionId"] == "allow-once")
            .count(),
        2
    );
}

// A mock CLI that just emits one assistant delta and a successful result, so
// run() completes normally without touching a real Cursor install.
fn ndjson_cli(root: &Path) -> Vec<String> {
    mock_cli(
        root,
        r#"
Write-Output '{"type":"assistant","timestamp_ms":1,"message":{"content":[{"text":"ok"}]}}'
Write-Output '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"chat"}'
"#,
        r#"
printf '%s\n' '{"type":"assistant","timestamp_ms":1,"message":{"content":[{"text":"ok"}]}}' '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"chat"}'
"#,
    )
}

// What a real signed-in `agent -p ... --output-format stream-json` turn
// emits: the terminal `result` event carries a `usage` object. This is the
// cheap, local proof that the token channel works without a real CLI.
fn ndjson_cli_with_result_usage(
    root: &Path,
    input: u64,
    output: u64,
    reasoning: u64,
) -> Vec<String> {
    let assistant =
        r#"{"type":"assistant","timestamp_ms":1,"message":{"content":[{"text":"ok"}]}}"#;
    let result = json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "ok",
        "session_id": "chat",
        "usage": {
            "inputTokens": input,
            "outputTokens": output,
            "cacheReadTokens": 0,
            "cacheWriteTokens": 0,
            "reasoningTokens": reasoning
        }
    })
    .to_string();
    let windows = format!("\nWrite-Output '{assistant}'\nWrite-Output '{result}'\n");
    let unix = format!("\nprintf '%s\\n' '{assistant}' '{result}'\n");
    mock_cli(root, &windows, &unix)
}

fn drain_usage(
    rx: &mut mpsc::UnboundedReceiver<SessionEvent>,
) -> Vec<(u64, u64, Option<f64>, Option<TokenUsage>)> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let SessionEventKind::Usage {
            used,
            size,
            cost_usd,
            tokens,
        } = event.kind
        {
            out.push((used, size, cost_usd, tokens));
        }
    }
    out
}

#[test]
fn result_usage_parsing_is_tolerant_and_accepts_both_spellings() {
    // snake_case spellings (and the snake_case reasoning field).
    let snake = ResultUsage::from_value(&json!({
        "input_tokens": 100, "output_tokens": 20,
        "cache_read_tokens": 30, "cache_write_tokens": 5,
        "reasoning_output_tokens": 7
    }));
    assert_eq!(
        (
            snake.input_tokens,
            snake.output_tokens,
            snake.cache_read_tokens,
            snake.cache_write_tokens,
            snake.reasoning_tokens
        ),
        (100, 20, 30, 5, 7)
    );
    // camelCase, as emitted by both installed CLI versions.
    let camel = ResultUsage::from_value(&json!({
        "inputTokens": 7, "outputTokens": 8,
        "cacheReadTokens": 9, "cacheWriteTokens": 10,
        "reasoningTokens": 11
    }));
    assert_eq!(
        (
            camel.input_tokens,
            camel.output_tokens,
            camel.cache_read_tokens,
            camel.cache_write_tokens,
            camel.reasoning_tokens
        ),
        (7, 8, 9, 10, 11)
    );
    // missing / renamed / non-numeric / negative / fractional -> 0
    let bad = ResultUsage::from_value(&json!({
        "input_tokens": "nope", "output_tokens": -5,
        "cache_read_tokens": true, "cache_write_tokens": 12.5,
        "reasoningTokens": "not a number",
        "unrelated": 999
    }));
    assert_eq!(
        (
            bad.input_tokens,
            bad.output_tokens,
            bad.cache_read_tokens,
            bad.cache_write_tokens,
            bad.reasoning_tokens
        ),
        (0, 0, 0, 0, 0)
    );
    let empty = ResultUsage::from_value(&json!({}));
    assert_eq!(
        (
            empty.input_tokens,
            empty.output_tokens,
            empty.cache_read_tokens,
            empty.cache_write_tokens,
            empty.reasoning_tokens
        ),
        (0, 0, 0, 0, 0)
    );
}

#[tokio::test]
async fn no_result_usage_emits_no_usage_event() {
    let root = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), ndjson_cli(root.path()), spec).unwrap();
    let outcome = session.prompt("hi").await.unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(drain_usage(&mut rx).is_empty(), "no fabricated usage");
    session.shutdown().await;
}

// The window comes from the CLI's own model list, and nothing else is guessed; a model whose
// list entry states none stays 0 for the UI to handle.
#[test]
fn usage_size_takes_the_cli_list_else_zero() {
    let root = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), ndjson_cli(root.path()), spec).unwrap();
    let _ = session.windows.set(parse_model_windows(
        "claude-opus-5-thinking-high - Claude Opus 5 1M Thinking\ngrok-4.7-high - Grok 4.7 High\n",
    ));
    let usage = serde_json::json!({"inputTokens": 10, "outputTokens": 2});
    for (model, size) in [
        ("claude-opus-5-thinking-high", 1_000_000),
        ("gpt-5.2", 0),
        ("grok-4.7-high", 0),
    ] {
        *session.model.lock().unwrap() = Some(model.into());
        session.emit_usage(Some(&usage));
        assert_eq!(drain_usage(&mut rx).last().unwrap().1, size, "{model}");
    }
}

#[test]
fn result_usage_counts_cache_write_without_guessing_requests() {
    let root = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), ndjson_cli(root.path()), spec).unwrap();
    session.emit_usage(Some(&serde_json::json!({"inputTokens": 10, "cacheReadTokens": 3, "cacheWriteTokens": 5, "outputTokens": 2})));
    let usages = drain_usage(&mut rx);
    let tokens = usages[0].3.as_ref().unwrap();
    assert_eq!(
        (
            tokens.input,
            tokens.cached_input,
            tokens.cache_write_input,
            tokens.requests
        ),
        (18, 3, 5, None)
    );
}

// Two turns of `result.usage` produce one cumulative Usage event each, with
// tokens.total > 0 and reasoning_output accumulated as a subset of output —
// no extra files or configuration involved.
#[tokio::test]
async fn result_usage_emits_cumulative_usage_per_turn() {
    let root = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(root.path());
    let session = CursorSession::new(
        "chat".into(),
        ndjson_cli_with_result_usage(root.path(), 100, 20, 7),
        spec,
    )
    .unwrap();
    assert_eq!(
        session.prompt("one").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    let usages = drain_usage(&mut rx);
    assert_eq!(usages.len(), 1, "one Usage event per turn");
    let (used, size, cost_usd, tokens) = &usages[0];
    assert_eq!(*used, 120); // input + output
    assert_eq!(*size, 0, "the CLI says no window, so none is made up");
    assert!(cost_usd.is_none());
    assert_eq!(
        tokens.as_ref().unwrap(),
        &TokenUsage {
            input: 100,
            cached_input: 0,
            output: 20,
            reasoning_output: 7, // subset of output, not added to total
            total: 120,
            ..TokenUsage::default()
        }
    );
    assert!(tokens.as_ref().unwrap().total > 0);

    // A second turn on the same session keeps the cumulative counter.
    assert_eq!(
        session.prompt("two").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    let usages = drain_usage(&mut rx);
    assert_eq!(usages.len(), 1);
    assert_eq!(usages[0].0, 120);
    let tokens = usages[0].3.as_ref().unwrap();
    assert_eq!(tokens.total, 240);
    assert_eq!(tokens.reasoning_output, 14);
    assert_eq!(tokens.output, 40);

    // The CLI never says the window: a model named only in the table gets none.
    session
        .set_model(Some("claude-4.5-sonnet"), None)
        .await
        .unwrap();
    session.prompt("three").await.unwrap();
    assert_eq!(drain_usage(&mut rx)[0].1, 0);
    session.shutdown().await;
}

#[tokio::test]
async fn lingering_turn_and_grok_fallback_complete_promptly_without_hanging() {
    let root = tempfile::tempdir().unwrap();
    let pid_file = root.path().join("turn-pid.txt");
    let command = mock_cli(
        root.path(),
        r#"
Set-Content -LiteralPath $env:CROSSAGENTS_CURSOR_TEST_PID -Value $PID
Write-Output '{"type":"assistant","message":{"content":[{"text":"grok fallback reply"}]}}'
Write-Output '{"type":"result","subtype":"success","is_error":false,"result":"grok fallback reply","session_id":"chat"}'
Start-Sleep -Seconds 60
"#,
        r#"
echo $$ > "$CROSSAGENTS_CURSOR_TEST_PID"
printf '%s\n' '{"type":"assistant","message":{"content":[{"text":"grok fallback reply"}]}}' '{"type":"result","subtype":"success","is_error":false,"result":"grok fallback reply","session_id":"chat"}'
sleep 60
"#,
    );
    let (mut spec, mut rx) = spec(root.path());
    spec.env.push((
        "CROSSAGENTS_CURSOR_TEST_PID".into(),
        pid_file.display().to_string(),
    ));
    let session = CursorSession::new("chat".into(), command, spec).unwrap();
    let started = std::time::Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(5), session.prompt("hi"))
        .await
        .expect("turn must not wait for lingering stdout EOF")
        .unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(started.elapsed() < Duration::from_secs(3));

    let mut text = String::new();
    while let Ok(event) = rx.try_recv() {
        if let SessionEventKind::Output { text: part, .. } = event.kind {
            text.push_str(&part);
        }
    }
    assert_eq!(text, "grok fallback reply");

    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while alive(&pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "lingering turn process {pid} is still alive"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    session.shutdown().await;
}

#[tokio::test]
async fn slow_list_models_does_not_stall_turn_completed() {
    let root = tempfile::tempdir().unwrap();
    let command = mock_cli(
        root.path(),
        r#"
if ($args -contains '--list-models') { Start-Sleep -Seconds 60; exit 0 }
Write-Output '{"type":"result","subtype":"success","is_error":false,"result":"fast answer","session_id":"chat","usage":{"inputTokens":10,"outputTokens":5}}'
"#,
        r#"
case " $* " in *' --list-models '*) sleep 60; exit 0;; esac
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"fast answer","session_id":"chat","usage":{"inputTokens":10,"outputTokens":5}}'
"#,
    );
    let (spec, mut rx) = spec(root.path());
    let session = CursorSession::new("chat".into(), command, spec).unwrap();
    let started = std::time::Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(3), session.prompt("hi"))
        .await
        .expect("TurnCompleted must not block on --list-models")
        .unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(drain_usage(&mut rx).len(), 1);
    session.shutdown().await;
}
