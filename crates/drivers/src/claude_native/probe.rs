use std::path::Path;
use std::process::Stdio;

use crossagents_core::{CoreError, EgressPolicy};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use super::CLEANUP_TIMEOUT;
use super::dialect::INIT_TIMEOUT;
use super::wire::{self, Flavor};
use crate::process::{
    check_proxy, hide_console, system_proxy_env_for, without_internal_env,
};

pub async fn auth_status(program: &Path, env: &[(String, String)]) -> Option<Value> {
    let mut process_env = system_proxy_env_for(env);
    process_env.extend(without_internal_env(env));
    if crate::socks5_bridge::rewrite_proxy_env(&mut process_env)
        .await
        .is_err()
    {
        return None;
    }
    let mut command = Command::new(program);
    crate::process::strip_inherited_account_env(&mut command);
    command
        .args(["auth", "status"])
        .env("DISABLE_AUTOUPDATER", "1");
    crate::process::apply_env_with_proxy_overrides(&mut command, &process_env);
    crate::process::apply_cli_path_with_env(&mut command, program, &process_env);
    command
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    hide_console(&mut command);
    let output = crate::process::output_with_timeout(&mut command, CLEANUP_TIMEOUT)
        .await
        .ok()?;
    serde_json::from_slice(&output.stdout).ok()
}

/// Asks Claude Code about an account without starting a session: the `initialize` answer
/// (account, models) and `get_usage` (plan and limits).
pub async fn probe_account(
    program: &Path,
    env: &[(String, String)],
) -> Result<(Value, Value), CoreError> {
    let api_host = Flavor::Claude.api_host(env);
    let egress = EgressPolicy::from_env(env).unwrap_or_else(|| {
        if crate::process::effective_proxy_url(env).is_some() {
            EgressPolicy::default_for_provider("claude")
        } else {
            EgressPolicy::AllowDirect
        }
    });
    let direct = check_proxy(env, Some(&api_host), egress).await?;
    let mut process_env = system_proxy_env_for(env);
    process_env.extend(without_internal_env(env));
    process_env.extend(direct);
    crate::socks5_bridge::rewrite_proxy_env(&mut process_env).await?;
    let mut command = Command::new(program);
    crate::process::strip_inherited_account_env(&mut command);
    command
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--strict-mcp-config",
            "--setting-sources",
            wire::DEFAULT_SETTING_SOURCES,
        ])
        .env("DISABLE_AUTOUPDATER", "1");
    crate::process::apply_env_with_proxy_overrides(&mut command, &process_env);
    crate::process::apply_cli_path_with_env(&mut command, program, &process_env);
    command
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    hide_console(&mut command);
    let (mut child, mut tree) = crossagents_core::process::spawn_tree(&mut command)
        .map_err(|e| CoreError::Agent(format!("cannot start {}: {e}", program.display())))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let ask = async {
        for (id, request) in [
            ("init", json!({ "subtype": "initialize" })),
            (
                "usage",
                json!({ "subtype": "get_usage", "skip_behaviors": true }),
            ),
        ] {
            let mut line = wire::control_request(id, request).to_string();
            line.push('\n');
            stdin.write_all(line.as_bytes()).await?;
        }
        stdin.flush().await?;
        let mut lines = BufReader::new(stdout).lines();
        let (mut init, mut usage) = (None, None);
        while let Some(line) = lines.next_line().await? {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match wire::control_answer(&message) {
                Some((id, answer)) if id == "init" => init = Some(answer),
                Some((id, answer)) if id == "usage" => usage = Some(answer),
                _ => {}
            }
            if let (Some(init), Some(usage)) = (&init, &usage) {
                return Ok::<_, std::io::Error>((init.clone(), usage.clone()));
            }
        }
        Err(std::io::Error::other("claude exited before answering"))
    };
    let answers = tokio::time::timeout(INIT_TIMEOUT, ask).await;
    drop(stdin);
    crate::process::kill_and_reap(&mut child, &mut tree).await;
    match answers {
        Ok(Ok((Ok(init), Ok(usage)))) => Ok((init, usage)),
        Ok(Ok((Err(e), _) | (_, Err(e)))) => Err(CoreError::Agent(e)),
        Ok(Err(e)) => Err(CoreError::Agent(e.to_string())),
        Err(_) => Err(CoreError::Agent("claude did not answer".into())),
    }
}
