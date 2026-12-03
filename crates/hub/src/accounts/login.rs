use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossagents_api_types::LoginStarted;
use crossagents_core::process::{NoWindow, Tree, spawn_tree};
use crossagents_core::{Account, AccountProvider, CoreError, EgressPolicy, EventKind};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{Mutex, mpsc};

use super::status::record_status;
use super::{Accounts, LOGIN_LIMIT, LOGIN_URL_WAIT, SERVE_LOGIN_POLL, SERVE_READY_WAIT};

/// A running login tool with everything it started. On Windows a tool found as a `.cmd`
/// runs under `cmd.exe`, so killing the child alone would leave the real tool (`node`)
/// running; the [`Tree`] ends them all, and does when the hub exits too.
pub(super) struct LoginProcess {
    pub(super) child: tokio::process::Child,
    pub(super) tree: Tree,
}

impl LoginProcess {
    pub(super) fn kill(&mut self) {
        self.tree.end();
        let _ = self.child.start_kill();
    }
}

/// Ensures a reserved `self.logins` slot is removed and its child killed if the login setup
/// fails or is cancelled before the background watcher takes ownership.
struct LoginSlotGuard {
    logins: Arc<Mutex<HashMap<String, LoginProcess>>>,
    id: String,
    pid: Option<u32>,
    disarmed: bool,
}

impl LoginSlotGuard {
    fn new(
        logins: Arc<Mutex<HashMap<String, LoginProcess>>>,
        id: String,
        pid: Option<u32>,
    ) -> Self {
        Self {
            logins,
            id,
            pid,
            disarmed: false,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for LoginSlotGuard {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }
        let logins = Arc::clone(&self.logins);
        let id = std::mem::take(&mut self.id);
        let pid = self.pid;
        if let Ok(mut map) = logins.try_lock() {
            if map.get(&id).is_some_and(|l| l.child.id() == pid)
                && let Some(mut login) = map.remove(&id)
            {
                login.kill();
            }
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut map = logins.lock().await;
                if map.get(&id).is_some_and(|l| l.child.id() == pid)
                    && let Some(mut login) = map.remove(&id)
                {
                    login.kill();
                }
            });
        }
    }
}

struct ServeLogin {
    account: Account,
    provider: Arc<dyn AccountProvider>,
    pid: Option<u32>,
    guard: LoginSlotGuard,
    lines: mpsc::UnboundedReceiver<String>,
    page: Option<String>,
    display: String,
}

impl Accounts {
    /// Starts the provider's login tool for this account and returns the page to open.
    /// The outcome arrives later as `account.login_finished`.
    pub(crate) async fn login(&self, id: &str) -> Result<LoginStarted, CoreError> {
        let raw_account = self.store().get_account(id).await?;
        if raw_account.api.is_some() {
            return Err(CoreError::Conflict(
                "中转账号不用登录：在账号设置里填写或更换密钥".into(),
            ));
        }
        let account = self.with_effective_proxy(&raw_account);
        let provider = self.provider(&account.provider)?;
        if let Some(steps) = provider.manual_login(&account) {
            return Ok(LoginStarted {
                url: None,
                command: steps.join(" → "),
                manual: Some(steps),
            });
        }
        self.ensure_usable_proxy(&raw_account, None)?;
        let label = if account.label.trim().is_empty() {
            account.id.as_str()
        } else {
            account.label.as_str()
        };
        if let Some(probe) = self
            .network
            .enforce_cn_guard(
                &account.provider,
                label,
                self.echo_url(),
                account.proxy.as_deref(),
                account.egress == Some(EgressPolicy::AllowDirect),
            )
            .await?
        {
            self.record_exit_probe(&account.id, &probe).await;
        }
        let mut login = provider.login_command(&account);
        for (key, value) in &mut login.env {
            if crossagents_drivers::process::is_proxy_env_key(key) && !value.trim().is_empty() {
                *value = crossagents_drivers::socks5_bridge::resolve_cli_proxy(value).await?;
            }
        }
        let resolved_proxy = match account.proxy.as_deref() {
            Some(p) => Some(crossagents_drivers::socks5_bridge::resolve_cli_proxy(p).await?),
            None => match crossagents_drivers::process::effective_proxy_url(&[]) {
                Some(sys) => {
                    Some(crossagents_drivers::socks5_bridge::resolve_cli_proxy(&sys).await?)
                }
                None => None,
            },
        };
        let (program, args) = login
            .command
            .split_first()
            .ok_or_else(|| CoreError::Agent("empty login command".into()))?;
        let display = login.command.join(" ");
        if let Some(mut old) = self.logins.lock().await.remove(id) {
            old.kill();
        }
        let program_path = resolve_program(program);
        let mut command = tokio::process::Command::new(&program_path);
        command.args(args).no_window();
        // Nothing of the person's own routing, credentials or config directories (cc switch, a
        // shell profile) reaches the login tool; what the account needs is set after.
        crossagents_drivers::process::strip_inherited_account_env(&mut command);
        for key in &login.env_remove {
            command.env_remove(key);
        }
        command.envs(&login.env);
        let login_env: Vec<(String, String)> = login
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        crossagents_drivers::process::apply_cli_path_with_env(
            &mut command,
            &program_path,
            &login_env,
        );
        crossagents_drivers::process::apply_proxy_env(&mut command, resolved_proxy.as_deref());
        command
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .env("DISABLE_AUTOUPDATER", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let (mut child, tree) = spawn_tree(&mut command)
            .map_err(|e| CoreError::Agent(format!("cannot start `{display}`: {e}")))?;
        let mut lines_rx = output_lines(&mut child);
        let process = LoginProcess { child, tree };
        let pid = process.child.id();
        {
            let mut logins = self.logins.lock().await;
            if let Some(mut old) = logins.insert(id.to_owned(), process) {
                old.kill();
            }
        }
        let mut guard = LoginSlotGuard::new(self.logins.clone(), id.to_owned(), pid);
        if let Some(page) = login.serves.clone() {
            return self
                .serve_login(ServeLogin {
                    account,
                    provider: provider.clone(),
                    pid,
                    guard,
                    lines: lines_rx,
                    page: Some(page),
                    display,
                })
                .await;
        }
        // The tool opened the browser itself: there is no page to hand out, only the
        // account to watch.
        if login.opens_browser {
            return self
                .serve_login(ServeLogin {
                    account,
                    provider: provider.clone(),
                    pid,
                    guard,
                    lines: lines_rx,
                    page: None,
                    display,
                })
                .await;
        }

        let mut url = None;
        let mut tail = Vec::new();
        let deadline = tokio::time::Instant::now() + LOGIN_URL_WAIT;
        while url.is_none() {
            match tokio::time::timeout_at(deadline, lines_rx.recv()).await {
                Ok(Some(line)) => {
                    url = find_url(&line);
                    tail.push(line);
                }
                _ => break,
            }
        }
        self.bus
            .publish(EventKind::AccountLoginPending {
                id: id.to_owned(),
                url: url.clone(),
            })
            .await?;

        // Wait for the login to finish in the background.
        let bus = self.bus.clone();
        let id_owned = id.to_owned();
        let provider = self.provider(&account.provider)?.clone();
        let logins = self.logins.clone();
        let statuses = self.statuses.clone();
        guard.disarm();
        tokio::spawn(async move {
            let mut rest = Vec::new();
            let limit = tokio::time::sleep(LOGIN_LIMIT);
            tokio::pin!(limit);
            let timed_out = loop {
                tokio::select! {
                    line = lines_rx.recv() => match line {
                        Some(line) => rest.push(line),
                        None => break false,
                    },
                    () = &mut limit => break true,
                }
            };
            let login = {
                let mut logins = logins.lock().await;
                match logins.get(&id_owned) {
                    Some(login) if login.child.id() == pid => logins.remove(&id_owned),
                    _ => None, // replaced or cancelled
                }
            };
            let Some(mut login) = login else { return };
            if timed_out {
                login.kill();
                rest.push(format!(
                    "not logged in after {} minutes; the login was stopped",
                    LOGIN_LIMIT.as_secs() / 60
                ));
            }
            let exit = login.child.wait().await.ok();
            provider.forget_status(&account);
            let status = provider.status(&account).await;
            record_status(&statuses, &id_owned, status.clone());
            let ok = exit.is_some_and(|e| e.success()) && status.logged_in;
            let message = if ok {
                None
            } else {
                let all: Vec<&str> = tail.iter().chain(rest.iter()).map(String::as_str).collect();
                Some(all[all.len().saturating_sub(5)..].join("\n"))
            };
            let _ = bus
                .publish(EventKind::AccountLoginFinished {
                    id: id_owned,
                    ok,
                    message,
                })
                .await;
        });
        Ok(LoginStarted {
            url,
            command: display,
            manual: None,
        })
    }

    /// A login whose tool serves its page locally (`LoginCommand::serves`): waits until
    /// the page answers and returns it, then watches the account in the background and
    /// stops the server once it reports the login, the server stops, or
    /// [`LOGIN_LIMIT`] passes. Logging in again an account that already is logged in
    /// counts as done once a read sees it logged out and then in, else at the limit.
    ///
    /// `page` is `None` for a tool that opens the browser itself
    /// (`LoginCommand::opens_browser`): nothing to wait for and nothing to show, so the
    /// watching starts at once.
    async fn serve_login(&self, req: ServeLogin) -> Result<LoginStarted, CoreError> {
        let ServeLogin {
            account,
            provider,
            pid,
            mut guard,
            lines,
            page,
            display,
        } = req;
        let id = account.id.clone();
        let tail = keep_tail(lines);
        let address = page.as_deref().and_then(page_address);
        let deadline = Instant::now() + SERVE_READY_WAIT;
        loop {
            match &address {
                Some(at) if tokio::net::TcpStream::connect(at.as_str()).await.is_ok() => break,
                None => break,
                Some(_) => {}
            }
            let exit_status = {
                let mut logins = self.logins.lock().await;
                let Some(login) = logins.get_mut(&id).filter(|l| l.child.id() == pid) else {
                    return Err(CoreError::Conflict(
                        "登录已被取消或被新的登录请求替换".into(),
                    ));
                };
                login.child.try_wait().ok().flatten()
            };
            if let Some(exit) = exit_status {
                tokio::time::sleep(Duration::from_millis(200)).await;
                return Err(CoreError::Agent(format!(
                    "`{display}` stopped ({exit}) before serving its login page{}",
                    tail_text(&tail)
                )));
            }
            if Instant::now() >= deadline {
                return Err(CoreError::Agent(format!(
                    "`{display}` did not serve its login page within {} s{}",
                    SERVE_READY_WAIT.as_secs(),
                    tail_text(&tail)
                )));
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        if !self
            .logins
            .lock()
            .await
            .get(&id)
            .is_some_and(|l| l.child.id() == pid)
        {
            return Err(CoreError::Conflict(
                "登录已被取消或被新的登录请求替换".into(),
            ));
        }
        let was_logged_in = crate::lock_unpoisoned(&self.statuses)
            .get(&id)
            .is_some_and(|(_, status)| status.logged_in);
        self.bus
            .publish(EventKind::AccountLoginPending {
                id: id.clone(),
                url: page.clone(),
            })
            .await?;

        let bus = self.bus.clone();
        let logins = self.logins.clone();
        let statuses = self.statuses.clone();
        let shown = display.clone();
        guard.disarm();
        tokio::spawn(async move {
            let started = Instant::now();
            let mut seen_logged_out = !was_logged_in;
            let (status, stopped) = loop {
                tokio::time::sleep(SERVE_LOGIN_POLL).await;
                let stopped = {
                    let mut logins = logins.lock().await;
                    let Some(login) = logins.get_mut(&id).filter(|l| l.child.id() == pid) else {
                        return; // replaced or cancelled
                    };
                    let stopped = login.child.try_wait().ok().flatten();
                    if stopped.is_some() {
                        logins.remove(&id);
                    }
                    stopped
                };
                provider.forget_status(&account);
                let status = provider.status(&account).await;
                seen_logged_out |= !status.logged_in;
                let done = status.logged_in && seen_logged_out;
                if done || stopped.is_some() || started.elapsed() >= LOGIN_LIMIT {
                    break (status, stopped);
                }
            };
            {
                let mut logins = logins.lock().await;
                if logins.get(&id).is_some_and(|l| l.child.id() == pid)
                    && let Some(mut login) = logins.remove(&id)
                {
                    login.kill();
                }
            }
            record_status(&statuses, &id, status.clone());
            let ok = status.logged_in;
            let message = (!ok).then(|| match stopped {
                Some(exit) => format!("`{shown}` stopped ({exit}){}", tail_text(&tail)),
                None => format!(
                    "not logged in after {} minutes; the sign-in was stopped",
                    LOGIN_LIMIT.as_secs() / 60
                ),
            });
            let _ = bus
                .publish(EventKind::AccountLoginFinished { id, ok, message })
                .await;
        });
        Ok(LoginStarted {
            url: page,
            command: display,
            manual: None,
        })
    }
}

/// The lines a login tool writes to either stream, in arrival order.
fn output_lines(child: &mut tokio::process::Child) -> mpsc::UnboundedReceiver<String> {
    let (lines_tx, lines_rx) = mpsc::unbounded_channel::<String>();
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = lines_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    lines_rx
}

type Tail = Arc<std::sync::Mutex<VecDeque<String>>>;

/// Reads `lines` to the end in the background (so the tool never blocks on a full pipe),
/// keeping the last few for error reports.
fn keep_tail(mut lines: mpsc::UnboundedReceiver<String>) -> Tail {
    let tail = Tail::default();
    let kept = tail.clone();
    tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            let mut kept = crate::lock_unpoisoned(&kept);
            if kept.len() == 5 {
                kept.pop_front();
            }
            kept.push_back(line);
        }
    });
    tail
}

/// `:\n<last lines>`, or nothing when the tool said nothing.
fn tail_text(tail: &Tail) -> String {
    let tail = crate::lock_unpoisoned(tail);
    if tail.is_empty() {
        String::new()
    } else {
        format!(":\n{}", tail.iter().cloned().collect::<Vec<_>>().join("\n"))
    }
}

/// `host:port` of an `http://` page, to see whether it answers yet.
pub(super) fn page_address(page: &str) -> Option<String> {
    let rest = page.strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    authority.contains(':').then(|| authority.to_owned())
}

/// The first https URL in a line of tool output. Plain http links are local callback
/// servers (e.g. `http://localhost:1455`), not the page to open.
pub(super) fn find_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let url: String = line[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\x27' | '<' | '>' | ')'))
        .collect();
    Some(url.trim_end_matches(['.', ',', ';']).to_owned())
}

/// On Windows a bare program name does not find `npx.cmd`; search `PATH`.
fn resolve_program(program: &str) -> PathBuf {
    crossagents_drivers::process::resolve_program(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn login_slot_guard_cleans_up_un_disarmed_process_on_drop() {
        let logins = Arc::new(Mutex::new(HashMap::new()));
        let mut cmd = if cfg!(windows) {
            let mut c = tokio::process::Command::new("cmd.exe");
            c.args(["/c", "ping -n 6 127.0.0.1 > nul"]);
            c
        } else {
            let mut c = tokio::process::Command::new("sleep");
            c.arg("5");
            c
        };
        let (child, tree) = spawn_tree(&mut cmd).unwrap();
        let pid = child.id();
        logins
            .lock()
            .await
            .insert("acct-1".into(), LoginProcess { child, tree });
        {
            let _guard = LoginSlotGuard::new(logins.clone(), "acct-1".into(), pid);
        }
        assert!(
            !logins.lock().await.contains_key("acct-1"),
            "dropping LoginSlotGuard must remove the reserved slot"
        );
    }
}
