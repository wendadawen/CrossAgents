use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossagents_core::{CoreError, EgressPolicy, RELAY_BASE_URL_ENV, RELAY_KEY_ENV, SessionEventKind};
use serde_json::Value;

use super::router::{Router, ServerHandler};
use super::wire::{self, method};
use super::{INIT_TIMEOUT, ProcessKey, REQUEST_TIMEOUT};
use crate::jsonrpc::RpcPeer;
use crate::launch::{self, LaunchSpec, Launched, ProcessHandle};
use crate::process::{check_proxy, system_proxy_env_for};

/// One running `codex app-server`.
pub(super) struct AppServer {
    pub(super) peer: RpcPeer,
    pub(super) process: ProcessHandle,
    pub(super) router: Arc<Router>,
}

/// The arguments `codex app-server` is started with: the configured ones, no update check,
/// and for a relay account the custom model provider that points Codex at its endpoint. The
/// environment's key is never part of them.
pub(super) fn app_server_args(args: &[String], env: &[(String, String)]) -> Vec<String> {
    let mut launch_args = args.to_vec();
    if launch_args.first().map(String::as_str) == Some("app-server") {
        if !launch_args
            .iter()
            .any(|a| a.contains("check_for_update_on_startup"))
        {
            launch_args.push("-c".into());
            launch_args.push("check_for_update_on_startup=false".into());
        }
        if let Some(base_url) = session_env(env, RELAY_BASE_URL_ENV) {
            launch_args.extend(relay_overrides(base_url));
        }
    }
    launch_args
}

/// The name of the model provider a relay account defines for Codex.
const RELAY_PROVIDER: &str = "crossagents_relay";

/// A value of the session's own environment (the last one set wins, as for the process).
fn session_env<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

/// The host of a base URL: no scheme, credentials, port or path.
fn url_host(raw: &str) -> Option<String> {
    let rest = raw.split_once("://").map_or(raw, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = match authority.strip_prefix('[') {
        Some(r) => r.split_once(']').map_or(r, |(h, _)| h),
        None => authority.split(':').next().unwrap_or(authority),
    };
    (!host.is_empty()).then(|| host.to_owned())
}

/// The host Codex reaches, which [`check_proxy`] checks first. Only the session's own
/// environment counts: the CLI does not inherit the hub's `OPENAI_*`.
pub(super) fn codex_api_host(env: &[(String, String)]) -> String {
    if let Some(host) = session_env(env, RELAY_BASE_URL_ENV)
        .or_else(|| session_env(env, "OPENAI_BASE_URL"))
        .and_then(url_host)
    {
        return host;
    }
    if session_env(env, "OPENAI_API_KEY").is_some() {
        "api.openai.com".to_owned()
    } else {
        "chatgpt.com".to_owned()
    }
}

/// A TOML basic string, for a `-c key=value` override.
pub(super) fn toml_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The `-c` overrides that make a relay account's custom model provider the one Codex uses:
/// its endpoint is in the argument, its key is not: Codex reads the key from the environment
/// variable named by `env_key`, which the account's environment sets.
pub fn relay_overrides(base_url: &str) -> Vec<String> {
    let provider = |field: &str, value: String| {
        ["-c".to_owned(), format!("model_providers.{RELAY_PROVIDER}.{field}={value}")]
    };
    let mut args = vec!["-c".to_owned(), format!("model_provider={}", toml_string(RELAY_PROVIDER))];
    args.extend(provider("name", toml_string("Relay")));
    args.extend(provider("base_url", toml_string(base_url)));
    args.extend(provider("env_key", toml_string(RELAY_KEY_ENV)));
    args.extend(provider("wire_api", toml_string("responses")));
    args
}

impl AppServer {
    pub(super) async fn spawn(
        key: &ProcessKey,
        command: Vec<String>,
        owner: String,
    ) -> Result<Arc<Self>, CoreError> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| CoreError::Agent("empty codex launch command".into()))?;
        let egress = EgressPolicy::from_env(&key.env).unwrap_or_else(|| {
            if crate::process::effective_proxy_url(&key.env).is_some() {
                EgressPolicy::default_for_provider("codex")
            } else {
                EgressPolicy::AllowDirect
            }
        });
        let reach_host = codex_api_host(&key.env);
        let extra = check_proxy(&key.env, Some(&reach_host), egress).await?;
        let mut launch_env = system_proxy_env_for(&key.env);
        // The endpoint is the driver's own marker and goes in an argument below; the key stays
        // in the environment, where Codex reads it by name.
        launch_env.extend(
            key.env
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case(RELAY_BASE_URL_ENV))
                .cloned(),
        );
        launch_env.extend(extra);
        let launch_args = app_server_args(args, &key.env);
        let launched = launch::launch(LaunchSpec {
            program: PathBuf::from(program),
            args: launch_args,
            env: launch_env,
            // Not a session directory: on Windows a process's working directory cannot be
            // deleted, and worker directories come and go. Threads carry their own cwd.
            cwd: std::env::temp_dir(),
            owner: Some(owner),
            label: "codex app-server".into(),
            ..LaunchSpec::default()
        })
        .await?;
        let tail = launched.stderr.clone();
        let server = Self::start(launched, false);
        let init = tokio::time::timeout(
            INIT_TIMEOUT,
            server
                .peer
                .request::<_, Value>(method::INITIALIZE, wire::initialize_params()),
        )
        .await;
        match init {
            Ok(Ok(info)) => {
                tracing::debug!(
                    user_agent = info["userAgent"].as_str().unwrap_or_default(),
                    codex_home = info["codexHome"].as_str().unwrap_or_default(),
                    "codex app-server ready"
                );
            }
            Ok(Err(err)) => {
                return Err(CoreError::Agent(
                    tail.describe(&format!("codex app-server handshake failed: {err}"))
                        .await,
                ));
            }
            Err(_) => {
                return Err(CoreError::Agent(
                    "codex app-server handshake timed out".into(),
                ));
            }
        }
        server
            .peer
            .notify_without_params(method::INITIALIZED)
            .map_err(|e| CoreError::Agent(e.to_string()))?;
        Ok(server)
    }

    /// Talks to a started process. An `adopted` one is past its handshake, and what it
    /// sent the previous hub (answers to that hub's requests among it) arrives first.
    pub(super) fn start(launched: Launched, adopted: bool) -> Arc<Self> {
        let Launched {
            stdin,
            stdout,
            stderr: tail,
            process,
        } = launched;
        let router = Arc::new(Router {
            adopted,
            ..Router::default()
        });
        let handler = Arc::new(ServerHandler {
            router: router.clone(),
        });
        // Request ids no previous hub used.
        let first_id = if adopted {
            chrono::Utc::now().timestamp_millis() * 100
        } else {
            1
        };
        let (peer, reader) = RpcPeer::spawn_from(stdout, stdin, handler, first_id);
        tokio::spawn({
            let router = router.clone();
            let exit = process.watch();
            async move {
                let _ = reader.await;
                router.exited.store(true, Ordering::SeqCst);
                if router.closing.load(Ordering::SeqCst) {
                    return;
                }
                let info = exit.within(Duration::from_secs(2)).await;
                let what = match info {
                    Some(info) => info.describe("codex app-server"),
                    None => "codex app-server exited".to_owned(),
                };
                let message = tail.describe(&what).await;
                for sink in router.drain() {
                    sink.end_turn();
                    sink.emit(
                        SessionEventKind::Exited {
                            message: message.clone(),
                            cause: info.map(|i| i.cause),
                            code: info.and_then(|i| i.code),
                        },
                        None,
                    );
                }
            }
        });
        Arc::new(Self {
            peer,
            process,
            router,
        })
    }

    pub(super) async fn request(&self, method: &str, params: Value) -> Result<Value, CoreError> {
        match tokio::time::timeout(
            REQUEST_TIMEOUT,
            self.peer.request::<_, Value>(method, params),
        )
        .await
        {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(CoreError::Agent(format!("{method}: {err}"))),
            Err(_) => Err(CoreError::Agent(format!("{method}: no answer"))),
        }
    }
}

impl Drop for AppServer {
    fn drop(&mut self) {
        // Its exit is ours, not a failure; dropping `process` stops it (unless the hub is
        // leaving it running for the next one).
        self.router.closing.store(true, Ordering::SeqCst);
    }
}
