//! Child-process helpers shared by the drivers.

mod env;
mod net_probe;
mod proxy_url;
mod spawn;

use std::collections::VecDeque;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex;

pub use env::{
    apply_cli_path, apply_cli_path_with_env, apply_proxy_env, common_tool_dirs,
    effective_proxy_url, explicit_proxy_env, is_explicit_proxy_url, is_proxy_env_key,
    is_socks_proxy_url, normalize_proxy_url, path_with_program_dir, proxy_env_for,
    redact_proxy_url, strip_inherited_account_env, system_proxy_env, system_proxy_url,
    without_internal_env,
};
pub(crate) use env::{
    ProxyUrl, apply_env_with_proxy_overrides, augmented_path_for, ensure_cli_path_in_env,
    normalize_direct_proxy_env, resolve_egress, system_proxy_env_for,
};
pub use net_probe::{candidate_echo, proxy_echo};
pub(crate) use net_probe::{check_proxy, proxy_auth_header, socks5_connect};
pub(crate) use proxy_url::parse_host_port;
pub use spawn::{
    TimedOutputError, hide_console, output_with_timeout, resolve_program,
    stop_inheriting_std_handles,
};
pub(crate) use spawn::{find_in_path_in, kill_and_reap};

const STDERR_TAIL: usize = 40;

/// The last lines an agent wrote to stderr, for error reports.
#[derive(Clone, Default)]
pub struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    /// Collects `stderr` in the background.
    pub(crate) fn spawn(stderr: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Self {
        let tail = Self::default();
        let this = tail.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                this.push(line).await;
            }
        });
        tail
    }

    /// Records one line the agent wrote to stderr.
    pub(crate) async fn push(&self, line: String) {
        tracing::debug!(target: "crossagents::agent_stderr", "{line}");
        let mut lines = self.0.lock().await;
        if lines.len() == STDERR_TAIL {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// Joined lines captured so far.
    pub(crate) async fn text(&self) -> String {
        let lines: Vec<String> = self.0.lock().await.iter().cloned().collect();
        lines.join("\n")
    }

    /// `"<what>"`, or `"<what>:\n<tail>"` when stderr said something.
    pub(crate) async fn describe(&self, what: &str) -> String {
        let lines: Vec<String> = self.0.lock().await.iter().cloned().collect();
        if lines.is_empty() {
            what.to_owned()
        } else {
            format!("{what}:\n{}", lines.join("\n"))
        }
    }
}

#[cfg(test)]
mod tests;
