use std::{path::PathBuf, process::Stdio, time::Duration};

use reqwest::{Client, StatusCode, Url};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

use super::{
    store::{client_os, loopback},
    types::{HubInfoPayload, Link, LinkEventLine},
};

pub(super) enum Failure {
    Offline(String),
    Revoked,
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Offline(error)
    }
}

pub(super) fn describe_failure(failure: Failure) -> String {
    match failure {
        Failure::Offline(reason) => reason,
        Failure::Revoked => "设备凭据无效或已撤销".into(),
    }
}

pub(super) type LinkLines = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

pub(super) struct AbortOnDrop(pub Option<tauri::async_runtime::JoinHandle<()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

pub(super) fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
}

pub(super) fn link_program() -> Result<PathBuf, String> {
    let name = if cfg!(windows) {
        "crossagents-link.exe"
    } else {
        "crossagents-link"
    };
    let path = std::env::current_exe()
        .map_err(|err| err.to_string())?
        .with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err("此版本未随附 crossagents-link，请使用安装包".into())
    }
}

pub(super) async fn run_link_command(
    mut command: Command,
    input: Option<&str>,
) -> Result<String, String> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().map_err(|err| err.to_string())?;
    if let Some(input) = input {
        feed(&mut child, input).await?;
    }
    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| "连接命令等待超时".to_owned())?
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(stderr.trim().chars().take(1200).collect::<String>());
    }
    String::from_utf8(output.stdout).map_err(|err| err.to_string())
}

async fn feed(child: &mut Child, input: &str) -> Result<(), String> {
    let mut stdin = child.stdin.take().ok_or("连接工具没有输入通道")?;
    stdin
        .write_all(format!("{input}\n").as_bytes())
        .await
        .map_err(|err| err.to_string())
}

pub(super) fn link_path_label(direct: bool) -> &'static str {
    if direct { "direct" } else { "relay" }
}

pub(super) fn parse_link_path_event(line: &str) -> Option<&'static str> {
    let event: LinkEventLine = serde_json::from_str(line).ok()?;
    if matches!(event.event.as_str(), "connected" | "path") {
        event.direct.map(link_path_label)
    } else {
        None
    }
}

pub(super) async fn connect_link(
    link: &Link,
    token: &str,
) -> Result<(Child, u16, LinkLines), Failure> {
    let mut command = hidden(link_program()?);
    command.args([
        "connect",
        "--endpoint",
        &link.endpoint,
        "--listen",
        "127.0.0.1:0",
    ]);
    if let Some(relay) = &link.relay {
        command.args(["--relay", relay]);
        if link.custom_relay {
            command.arg("--custom-relay");
        }
    }
    for address in link.addrs.iter().take(16) {
        command.args(["--addr", &address.to_string()]);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| err.to_string())?;
    feed(&mut child, token).await?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "连接工具没有输出通道".to_owned())?;
    let mut lines = BufReader::new(stdout).lines();
    let port = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(line) = lines.next_line().await.map_err(|err| err.to_string())? {
            let event: LinkEventLine =
                serde_json::from_str(&line).map_err(|err| err.to_string())?;
            if event.event == "listening" {
                return event
                    .port
                    .and_then(|port| u16::try_from(port).ok())
                    .filter(|port| *port != 0)
                    .ok_or_else(|| "连接工具返回了无效的端口".to_owned());
            }
        }
        Err("连接工具未建立转发".to_owned())
    })
    .await
    .map_err(|_| "等待配对隧道超时".to_owned())??;
    Ok((child, port, lines))
}

pub(super) async fn probe_url(
    client: &Client,
    base: &Url,
    token: &str,
) -> Result<HubInfoPayload, Failure> {
    let url = base
        .join("/v1/info")
        .map_err(|err| Failure::Offline(err.to_string()))?;
    let response = client
        .get(url)
        .bearer_auth(token)
        .header("x-crossagents-client-os", client_os())
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|err| Failure::Offline(err.without_url().to_string()))?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(Failure::Revoked);
    }
    if !response.status().is_success() {
        return Err(Failure::Offline(format!("Hub 返回 HTTP {}", response.status())));
    }
    response
        .json::<HubInfoPayload>()
        .await
        .map_err(|err| Failure::Offline(err.to_string()))
}

pub(super) async fn probe_link(
    client: &Client,
    child: &mut Child,
    port: u16,
    token: &str,
) -> Result<HubInfoPayload, Failure> {
    let base = loopback(port).map_err(Failure::Offline)?;
    for _ in 0..20 {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            return Err(if status.code() == Some(3) {
                Failure::Revoked
            } else {
                Failure::Offline(format!("转发进程已退出：{status}"))
            });
        }
        match probe_url(client, &base, token).await {
            Ok(info) => return Ok(info),
            Err(Failure::Revoked) => return Err(Failure::Revoked),
            Err(Failure::Offline(_)) => {}
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Err(Failure::Offline("Hub 暂时没有回应".into()))
}

pub(super) fn spawn_link_event_watcher<F>(
    mut lines: LinkLines,
    on_path: Option<F>,
) -> tauri::async_runtime::JoinHandle<()>
where
    F: Fn(&'static str) -> bool + Send + 'static,
{
    tauri::async_runtime::spawn(async move {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(callback) = &on_path
                && let Some(path) = parse_link_path_event(&line)
                && !callback(path)
            {
                break;
            }
        }
    })
}
