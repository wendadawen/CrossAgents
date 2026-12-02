use std::path::Path;
use std::process::Stdio;

use crossagents_core::CoreError;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::CLEANUP_TIMEOUT;
use super::dialect::{INIT_TIMEOUT, prepare_flavor_command};
use super::wire::{self, Flavor};

pub async fn auth_status(program: &Path, env: &[(String, String)]) -> Option<Value> {
    let command_vec = [program.to_string_lossy().into_owned()];
    let mut command = prepare_flavor_command(
        Flavor::Claude,
        &[],
        &command_vec,
        env,
        false,
        "empty claude command",
    )
    .await
    .ok()?;
    command.args(["auth", "status"]);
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
    let command_vec = [program.to_string_lossy().into_owned()];
    let mut command = prepare_flavor_command(
        Flavor::Claude,
        &[],
        &command_vec,
        env,
        true,
        "empty claude command",
    )
    .await?;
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
        .stdin(Stdio::piped());
    let (mut child, mut tree) = crossagents_core::process::spawn_tree(&mut command)
        .map_err(|e| CoreError::Agent(format!("cannot start {}: {e}", program.display())))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        crate::process::kill_and_reap(&mut child, &mut tree).await;
        return Err(CoreError::Agent("claude stdio was not piped".into()));
    };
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
