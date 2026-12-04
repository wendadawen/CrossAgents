//! The runtime host itself: `crossagents runtime-host --dir <dir> --id <id>`.
//!
//! Reads its spec, puts itself in a kill-on-close job, starts the agent, writes its record
//! and relays the agent's stdio to whichever hub is connected. Ends once the agent has
//! ended and a hub has read how (or nobody came for [`LINGER`]).

mod io;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crossagents_core::process::Job;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::{Notify, mpsc, watch};

use super::record_path;
use super::wire::{AckEvidence, FromHost, HostRecord, HostSpec, SourceGap, ToHost, encode};
use crate::process::hide_console;
use io::{INPUT_BUDGET, INPUT_FRAME_LIMIT, InputSender, State, input_channel, write_input};

/// How long an ended agent waits for a hub to read how it ended.
const LINGER: Duration = Duration::from_secs(30 * 60);
/// How long a connected hub gets to acknowledge the end.
const LINGER_CONNECTED: Duration = Duration::from_secs(30);
/// Output still in the pipes when the agent exits (its children may hold them open).
const DRAIN: Duration = Duration::from_secs(2);
// The outer host JSON quotes the driver's JSON line; escaping can double it.
const INPUT_WIRE_LIMIT: usize = 2 * INPUT_BUDGET + 1024;

fn write_record(dir: &Path, record: &HostRecord) -> std::io::Result<()> {
    let path = record_path(dir, &record.id);
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

/// Runs the host until the agent has ended and its end was read.
pub async fn serve(dir: PathBuf, id: String) -> Result<(), String> {
    let spec_path = dir.join(format!("{id}.spec.json"));
    let mut spec: HostSpec = std::fs::read(&spec_path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
        .map_err(|e| format!("cannot read {}: {e}", spec_path.display()))?;
    let _ = std::fs::remove_file(&spec_path);

    // In the job before the agent starts, so nothing it starts can be outside it.
    let (job, isolation) = match Job::new().and_then(|job| job.assign_current().map(|()| job)) {
        Ok(job) if cfg!(windows) => (Some(job), "windows_job_object".to_owned()),
        Ok(_) => (None, "direct:no job objects here".to_owned()),
        Err(err) => (None, format!("direct:{err}")),
    };
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("cannot listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let mut record = HostRecord {
        id: id.clone(),
        owner: spec.owner.clone(),
        label: spec.label.clone(),
        host_pid: std::process::id(),
        child_pid: None,
        port,
        token: format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ),
        started_at: chrono::Utc::now(),
        isolation,
        exited: false,
        error: None,
    };

    // Host-owned local egress gateway: survives Hub restarts and keeps upstream passwords in RAM.
    if let Err(err) = crate::socks5_bridge::rewrite_proxy_env(&mut spec.env).await {
        record.exited = true;
        record.error = Some(err.to_string());
        let _ = write_record(&dir, &record);
        return Err(err.to_string());
    }

    let (child_stdin, child_stdout, child_stderr, mut child) = match spawn_child(&spec) {
        Ok(spawned) => spawned,
        Err(err) => {
            record.exited = true;
            record.error = Some(format!("cannot start {}: {err}", spec.program.display()));
            let _ = write_record(&dir, &record);
            return Err(record.error.unwrap_or_default());
        }
    };
    record.child_pid = child.pid();
    write_record(&dir, &record).map_err(|e| format!("cannot write the record: {e}"))?;

    let state = Arc::new(State::default());
    let kill = Arc::new(Notify::new());
    let killed = Arc::new(AtomicBool::new(false));
    let (input, input_rx) = input_channel(INPUT_BUDGET);
    let (close_input, close_rx) = watch::channel(false);
    let hub_kill = Arc::new(AtomicBool::new(false));
    let writer = tokio::spawn(write_input(
        child_stdin,
        input_rx,
        close_rx,
        kill.clone(),
        state.clone(),
        super::STDIN_STALL,
    ));

    let mut out = tokio::spawn({
        let state = state.clone();
        async move {
            let mut lines = BufReader::new(child_stdout).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        state.push(|seq| FromHost::Out { seq, line });
                    }
                    Ok(None) => break,
                    Err(_) => {
                        state.push(|seq| FromHost::Gap {
                            seq,
                            reason: SourceGap::ReadFault,
                        });
                        break;
                    }
                }
            }
        }
    });
    let mut err = tokio::spawn({
        let state = state.clone();
        async move {
            let mut lines = BufReader::new(child_stderr).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        state.push(|seq| FromHost::Err { seq, line });
                    }
                    Ok(None) => break,
                    Err(_) => {
                        state.push(|seq| FromHost::Gap {
                            seq,
                            reason: SourceGap::ReadFault,
                        });
                        break;
                    }
                }
            }
        }
    });

    let accept = tokio::spawn({
        let state = state.clone();
        let input = input.clone();
        let close_input = close_input.clone();
        let kill = kill.clone();
        let hub_kill = hub_kill.clone();
        let (id, token, pid) = (record.id.clone(), record.token.clone(), record.child_pid);
        async move {
            let next = AtomicU64::new(0);
            while let Ok((stream, _)) = listener.accept().await {
                let conn = next.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(handle(
                    stream,
                    conn,
                    state.clone(),
                    (id.clone(), token.clone(), pid),
                    input.clone(),
                    close_input.clone(),
                    (kill.clone(), hub_kill.clone()),
                ));
            }
        }
    });

    let pid = record.child_pid;
    let code = tokio::select! {
        code = child.wait_code() => code,
        _ = kill.notified() => {
            killed.store(true, Ordering::SeqCst);
            child.kill_tree(pid);
            child.wait_code().await
        }
    };
    writer.abort();
    if tokio::time::timeout(DRAIN, async {
        let _ = (&mut out).await;
        let _ = (&mut err).await;
    })
    .await
    .is_err()
    {
        // A descendant can keep the pipes open. Stop readers before recording Exit so
        // later output cannot evict its unacknowledged diagnostic or Exit from replay.
        if !out.is_finished() {
            out.abort();
            let _ = out.await;
        }
        if !err.is_finished() {
            err.abort();
            let _ = err.await;
        }
        state.push(|seq| FromHost::Gap {
            seq,
            reason: SourceGap::DrainIncomplete,
        });
    }
    // Child stderr may continue after a kill. Keep the diagnostic last in the client's
    // bounded stderr tail while still publishing it before the kill as well.
    state.repeat_diagnostic();
    state.push(|seq| FromHost::Exit {
        seq,
        code,
        killed: killed.load(Ordering::SeqCst),
    });
    record.exited = true;
    let _ = write_record(&dir, &record);

    // Wait for a hub to read the end: up to LINGER for one to come, LINGER_CONNECTED for a
    // connected one to acknowledge. A hub that asked for the kill knows how it ended: no
    // need to wait for another once it is gone.
    let asked = hub_kill.load(Ordering::SeqCst) && !state.internal_fault.load(Ordering::SeqCst);
    let since = tokio::time::Instant::now();
    let mut connected_since = None;
    while !state.end_acknowledged() && since.elapsed() < LINGER {
        if state.connected() {
            let at = *connected_since.get_or_insert_with(tokio::time::Instant::now);
            if at.elapsed() > LINGER_CONNECTED {
                break;
            }
        } else if asked {
            break;
        } else {
            connected_since = None;
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), state.changed.notified()).await;
    }
    accept.abort();
    let _ = std::fs::remove_file(record_path(&dir, &record.id));
    // Closing the job ends whatever the agent left behind.
    drop(job);
    Ok(())
}

enum ChildProcess {
    Standard(tokio::process::Child),
    #[cfg(windows)]
    ConPty(crate::launch::ProcessHandle),
}

impl ChildProcess {
    fn pid(&self) -> Option<u32> {
        match self {
            Self::Standard(child) => child.id(),
            #[cfg(windows)]
            Self::ConPty(handle) => handle.pid(),
        }
    }

    async fn wait_code(&mut self) -> Option<i32> {
        match self {
            Self::Standard(child) => child.wait().await.ok().and_then(|s| s.code()),
            #[cfg(windows)]
            Self::ConPty(handle) => handle.wait().await.and_then(|info| info.code),
        }
    }

    fn kill_tree(&mut self, pid: Option<u32>) {
        match self {
            Self::Standard(child) => kill_tree(child, pid),
            #[cfg(windows)]
            Self::ConPty(handle) => handle.start_kill(),
        }
    }
}

type ChildStdio = (
    Box<dyn AsyncWrite + Unpin + Send>,
    Box<dyn AsyncRead + Unpin + Send>,
    Box<dyn AsyncRead + Unpin + Send>,
    ChildProcess,
);

fn spawn_child(spec: &HostSpec) -> std::io::Result<ChildStdio> {
    let mut spec = spec.clone();
    crate::process::ensure_cli_path_in_env(&mut spec.env, &spec.program);
    #[cfg(windows)]
    {
        let launch_spec = crate::launch::LaunchSpec {
            owner: None,
            label: spec.label.clone(),
            program: spec.program.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
            env_remove: spec.env_remove.clone(),
        };
        match crate::conpty::spawn_piped(&launch_spec, false) {
            Ok(piped) => {
                return Ok((
                    Box::new(piped.stdin),
                    Box::new(piped.stdout),
                    Box::new(piped.stderr),
                    ChildProcess::ConPty(piped.process),
                ));
            }
            Err(err) => {
                tracing::debug!(
                    %err,
                    program = %spec.program.display(),
                    "runtime-host hidden ConPTY unavailable; falling back to CREATE_NO_WINDOW"
                );
            }
        }
    }

    let mut command = Command::new(&spec.program);
    command.args(&spec.args).current_dir(&spec.cwd);
    // The host may have been started with another environment than the hub that asks: what
    // it inherited from the person's own tools does not reach the CLI either.
    crate::process::strip_inherited_account_env(&mut command);
    for key in &spec.env_remove {
        command.env_remove(key);
    }
    crate::process::apply_env_with_proxy_overrides(&mut command, &spec.env);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut command);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.start_kill();
        return Err(std::io::Error::other("child stdio was not piped"));
    };
    Ok((
        Box::new(stdin),
        Box::new(stdout),
        Box::new(stderr),
        ChildProcess::Standard(child),
    ))
}

fn kill_tree(child: &mut tokio::process::Child, pid: Option<u32>) {
    let _ = child.start_kill();
    #[cfg(unix)]
    if let Some(pid) = pid {
        // The agent leads its own process group; take the group along.
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

async fn handle(
    stream: TcpStream,
    conn: u64,
    state: Arc<State>,
    (id, token, pid): (String, String, Option<u32>),
    input: InputSender,
    close_input: watch::Sender<bool>,
    (kill, hub_kill): (Arc<Notify>, Arc<AtomicBool>),
) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read);
    let mut hello_line = Vec::new();
    let hello = tokio::time::timeout(
        Duration::from_secs(5),
        (&mut lines).take(8193).read_until(b'\n', &mut hello_line),
    )
    .await;
    let accepted = match hello {
        Ok(Ok(n)) if n > 0 && n <= 8192 => match serde_json::from_slice::<ToHost>(&hello_line) {
            Ok(ToHost::Hello { id: i, token: t }) => i == id && t == token,
            _ => false,
        },
        _ => false,
    };
    if !accepted {
        let refused = FromHost::Refused {
            reason: "wrong id or token".into(),
        };
        let _ = write.write_all(encode(&refused).as_bytes()).await;
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if write.write_all(line.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    state.attach(conn, pid, tx);
    loop {
        let mut line = Vec::new();
        let read = (&mut lines)
            .take((INPUT_WIRE_LIMIT + 1) as u64)
            .read_until(b'\n', &mut line)
            .await;
        if !matches!(read, Ok(n) if n > 0) {
            break;
        }
        if line.len() > INPUT_WIRE_LIMIT {
            state.input_fault(format!(
                "runtime host stdin input rejected: encoded frame exceeds {INPUT_WIRE_LIMIT} bytes"
            ));
            kill.notify_one();
            break;
        }
        let Ok(frame) = serde_json::from_slice::<ToHost>(&line) else {
            continue;
        };
        match frame {
            ToHost::In { line } => {
                let mut bytes = line.into_bytes();
                bytes.push(b'\n');
                let size = bytes.len();
                if *close_input.borrow() || input.send(bytes).is_err() {
                    let queued = input.bytes.load(Ordering::Acquire);
                    state.input_fault(format!("runtime host stdin input rejected: byte budget {} or frame budget {INPUT_FRAME_LIMIT} exceeded, or pipe closed; frame bytes={size}, queued bytes={queued}", input.limit));
                    kill.notify_one();
                }
            }
            ToHost::Ack { seq, evidence } => {
                if evidence != Some(AckEvidence::DurableUnknown) || !state.ack(conn, seq) {
                    break;
                }
            }
            ToHost::CloseStdin => {
                let _ = close_input.send(true);
            }
            ToHost::Kill => {
                hub_kill.store(true, Ordering::SeqCst);
                kill.notify_one();
            }
            ToHost::Hello { .. } => {}
        }
    }
    state.detach(conn);
}

#[cfg(test)]
mod tests;
