//! The hub's side of a runtime host: starting one and talking to it.

mod receipts;
use receipts::Receipts;

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

use super::wire::{
    AckEvidence, FromHost, HostRecord, HostSpec, ReplayWindow, SourceGap, ToHost, encode,
};
use super::{Settings, generation, left, record_path, until_left};
use crate::launch::{ExitInfo, Killer, Launched, ProcessHandle};
use crate::process::StderrTail;
use crossagents_core::ExitCause;
#[cfg(test)]
use crossagents_core::driver::host_delivery::{
    HostCommit, HostCursor, HostReceipt, HostUnknownBoundary,
};
use crossagents_core::driver::host_delivery::{
    HostCommitJournal, HostReceiptKind, HostSource, HostUnknownBoundaryKind,
};

const START_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Room for agent output the driver has not read yet.
const PIPE: usize = 1 << 20;

/// Starts a host for `spec` and connects to it.
pub(crate) async fn spawn(settings: &Settings, spec: HostSpec) -> Result<Launched, String> {
    spawn_with_timeout(settings, spec, START_TIMEOUT).await
}

async fn spawn_with_timeout(
    settings: &Settings,
    spec: HostSpec,
    start_timeout: Duration,
) -> Result<Launched, String> {
    let dir = &settings.dir;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let spec_path = dir.join(format!("{}.spec.json", spec.id));
    let spec_bytes = serde_json::to_vec(&spec)
        .map_err(|e| format!("cannot serialize {}: {e}", spec_path.display()))?;
    write_private(&spec_path, &spec_bytes)
        .map_err(|e| format!("cannot write {}: {e}", spec_path.display()))?;
    let (program, args) = settings
        .command
        .split_first()
        .ok_or("empty runtime host command")?;
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .arg("--dir")
        .arg(dir)
        .arg("--id")
        .arg(&spec.id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = spawn_detached(&mut command).map_err(|e| {
        let _ = std::fs::remove_file(&spec_path);
        format!("cannot start the runtime host: {e}")
    })?;
    let path = record_path(dir, &spec.id);
    let deadline = Instant::now() + start_timeout;
    let record = loop {
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(record) = serde_json::from_slice::<HostRecord>(&bytes)
        {
            break record;
        }
        if let Ok(Some(status)) = child.try_wait() {
            let _ = std::fs::remove_file(&spec_path);
            return Err(format!("the runtime host exited at start ({status})"));
        }
        if Instant::now() > deadline {
            let _ = tokio::time::timeout(
                Duration::from_secs(5),
                tokio::task::spawn_blocking(move || kill_std_tree_and_reap(child)),
            )
            .await;
            let _ = std::fs::remove_file(&spec_path);
            return Err("the runtime host did not start".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    // The host lives on its own; dropping this handle leaves it running.
    drop(child);
    if let Some(error) = &record.error {
        let _ = std::fs::remove_file(&path);
        return Err(error.clone());
    }
    connect(&record).await
}

fn kill_std_tree_and_reap(mut child: std::process::Child) {
    let pid = child.id();
    #[cfg(unix)]
    crossagents_core::process::kill_group(pid);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
fn spawn_detached(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // The host outlives the hub: it must not hold the hub's stdout and stderr open.
    crate::process::stop_inheriting_std_handles();
    // Out of the hub's own job if it is in one (a terminal's, say), so closing that does
    // not take the agents along. A job that forbids leaving refuses; then stay in it.
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    match command.spawn() {
        Ok(child) => Ok(child),
        Err(err) if err.raw_os_error() == Some(5) => {
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
            command.spawn()
        }
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
fn spawn_detached(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    command.spawn()
}

#[cfg(unix)]
fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?
        .write_all(contents)
}

#[cfg(not(unix))]
fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, contents)
}

async fn hello(
    record: &HostRecord,
) -> Result<(TcpStream, Option<u32>, Option<ReplayWindow>), String> {
    let mut stream = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect(("127.0.0.1", record.port)),
    )
    .await
    .map_err(|_| "the runtime host does not answer".to_owned())?
    .map_err(|e| format!("cannot reach the runtime host: {e}"))?;
    let hello = ToHost::Hello {
        id: record.id.clone(),
        token: record.token.clone(),
    };
    stream
        .write_all(encode(&hello).as_bytes())
        .await
        .map_err(|e| format!("cannot reach the runtime host: {e}"))?;
    // Read the answer byte by byte: what follows it belongs to the connection's reader.
    let mut line = Vec::new();
    let read = async {
        let mut byte = [0u8; 1];
        loop {
            use tokio::io::AsyncReadExt;
            if stream.read(&mut byte).await? == 0 {
                return Err(std::io::Error::other("closed"));
            }
            if byte[0] == b'\n' {
                return Ok(());
            }
            line.push(byte[0]);
        }
    };
    tokio::time::timeout(CONNECT_TIMEOUT, read)
        .await
        .map_err(|_| "the runtime host does not answer".to_owned())?
        .map_err(|e| format!("the runtime host hung up: {e}"))?;
    match serde_json::from_slice::<FromHost>(&line) {
        Ok(FromHost::Hello { child_pid, replay }) => Ok((stream, child_pid, replay)),
        Ok(FromHost::Refused { reason }) => Err(format!("the runtime host refused: {reason}")),
        _ => Err("the runtime host answered something else".into()),
    }
}

/// Whether the host behind `record` answers as itself.
pub(crate) async fn probe(record: &HostRecord) -> bool {
    hello(record).await.is_ok()
}

struct HostKiller {
    out: mpsc::UnboundedSender<String>,
    requested: Arc<AtomicBool>,
}

impl Killer for HostKiller {
    fn kill(&self) {
        self.requested.store(true, Ordering::SeqCst);
        let _ = self.out.send(encode(&ToHost::Kill));
    }
}

#[derive(Clone)]
enum LeaveSignal {
    Global {
        generation: u64,
    },
    #[cfg(test)]
    Local(watch::Receiver<bool>),
}

impl LeaveSignal {
    async fn until_left(&mut self) {
        match self {
            Self::Global { generation } => until_left(*generation).await,
            #[cfg(test)]
            Self::Local(rx) => {
                if rx.wait_for(|&left| left).await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        }
    }

    fn is_left(&self) -> bool {
        match self {
            Self::Global { generation } => left(*generation),
            #[cfg(test)]
            Self::Local(rx) => *rx.borrow(),
        }
    }
}

/// Connects to a running host: what it kept comes first, then the live stream.
pub(crate) async fn connect(record: &HostRecord) -> Result<Launched, String> {
    let owner = generation();
    let (launched, _tasks) = connect_with(
        record,
        owner,
        LeaveSignal::Global { generation: owner },
        super::commit_journal(),
    )
    .await?;
    Ok(launched)
}

async fn connect_with(
    record: &HostRecord,
    owner: u64,
    leave: LeaveSignal,
    journal: Option<Arc<dyn HostCommitJournal>>,
) -> Result<(Launched, [tokio::task::JoinHandle<()>; 3]), String> {
    let (stream, child_pid, replay) = hello(record).await?;
    let source = HostSource {
        id: record.id.clone(),
        started_at: record.started_at,
    };
    let mut receipt = Receipts::open(source, journal, replay).await?;
    let (read, mut write) = stream.into_split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let writer_task = tokio::spawn({
        let mut leave = leave.clone();
        async move {
            loop {
                let line = tokio::select! {
                    line = out_rx.recv() => line,
                    () = leave.until_left() => None,
                };
                let Some(line) = line else { return };
                if write.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
    });

    // The driver's ends: it reads stdout and writes stdin as if the host were its child.
    let (stdout, mut feed) = tokio::io::duplex(PIPE);
    let (drain, stdin) = tokio::io::duplex(PIPE);
    let stdin_task = tokio::spawn({
        let out = out_tx.clone();
        let mut leave = leave.clone();
        async move {
            let mut lines = BufReader::new(drain).lines();
            loop {
                let next = tokio::select! {
                    line = lines.next_line() => line,
                    () = leave.until_left() => return,
                };
                match next {
                    Ok(Some(line)) => {
                        if out.send(encode(&ToHost::In { line })).is_err() {
                            return;
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            // The driver closed its input. A hub that leaves just lets go.
            if !leave.is_left() {
                let _ = out.send(encode(&ToHost::CloseStdin));
            }
        }
    });

    let tail = StderrTail::default();
    let (exit_tx, exit_rx) = watch::channel(None);
    let requested = Arc::new(AtomicBool::new(false));
    let (feed_tx, feed_rx) = tokio::sync::oneshot::channel();
    let reader_task = tokio::spawn({
        let tail = tail.clone();
        let out = out_tx.clone();
        let requested = requested.clone();
        let mut leave = leave.clone();
        async move {
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            let mut exited = None;
            loop {
                line.clear();
                let read = tokio::select! {
                    read = reader.read_line(&mut line) => read,
                    () = leave.until_left() => {
                        // Stop here: what the agent says next is for the next hub. Transfer
                        // `feed` to `ProcessHandle` so the driver's stdout stays open until
                        // the session drops, while this task and TCP half exit cleanly.
                        let _ = feed_tx.send(feed);
                        return;
                    }
                };
                match read {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let Ok(frame) = serde_json::from_str::<FromHost>(line.trim_end()) else {
                    tracing::warn!("invalid runtime host output frame; delivery unknown");
                    break;
                };
                let Some(seq) = frame.seq() else {
                    tracing::warn!("unexpected runtime host control frame; delivery unknown");
                    break;
                };
                let kind = match &frame {
                    FromHost::Gap {
                        reason: SourceGap::ReadFault,
                        ..
                    } => HostReceiptKind::SourceReadUnknown,
                    FromHost::Gap {
                        reason: SourceGap::DrainIncomplete,
                        ..
                    } => HostReceiptKind::DrainUnknown,
                    _ => HostReceiptKind::DeliveryUnknown,
                };
                let delivery = match receipt.claim(seq, kind).await {
                    Ok(delivery) => delivery,
                    Err(err) => {
                        tracing::warn!(error = %err, "cannot commit runtime host receipt; no ACK");
                        break;
                    }
                };
                match frame {
                    FromHost::Out { line, .. } if delivery.deliver => {
                        let mut bytes = line.into_bytes();
                        bytes.push(b'\n');
                        let result = tokio::select! {
                            result = feed.write_all(&bytes) => result,
                            () = leave.until_left() => {
                                let _ = feed_tx.send(feed);
                                return;
                            }
                        };
                        if result.is_err() {
                            tracing::warn!(host = %receipt.host_id(), seq, "driver closed before receipt delivery; no ACK; EventBus outcome unknown");
                            break;
                        }
                    }
                    FromHost::Out { .. } => {
                        if let Err(err) = receipt.suppress_replay(&delivery).await {
                            tracing::warn!(error = %err, "cannot persist suppressed runtime host replay; no ACK");
                            break;
                        }
                        // Replaying an attempted opaque source line could apply its delta
                        // or permission request twice. Its journal receipt remains unknown.
                        tracing::warn!(host = %receipt.host_id(), seq, "runtime host replay suppressed; EventBus outcome unknown");
                    }
                    FromHost::Err { line, .. } => tail.push(line).await,
                    FromHost::Gap { reason, .. } => {
                        tracing::warn!(host = %receipt.host_id(), seq, ?reason, "runtime host output observation incomplete");
                    }
                    FromHost::Exit { code, killed, .. } => {
                        let killed = killed || requested.load(Ordering::SeqCst);
                        exited = Some(ExitInfo::from_code(code, killed));
                    }
                    FromHost::Hello { .. } | FromHost::Refused { .. } => unreachable!(),
                }
                if let Some(cursor) = delivery.receipt_cursor
                    && (reader.buffer().is_empty() || exited.is_some())
                {
                    let _ = out.send(encode(&ToHost::Ack {
                        seq: cursor.seq,
                        evidence: Some(AckEvidence::DurableUnknown),
                    }));
                }
                if exited.is_some() {
                    break;
                }
            }
            if leave.is_left() && exited.is_none() {
                // The hub let go; the next one picks the host up.
                let _ = feed_tx.send(feed);
                return;
            }
            if exited.is_none()
                && let Err(err) = receipt
                    .unknown_boundary(HostUnknownBoundaryKind::ConnectionLost)
                    .await
            {
                tracing::warn!(error = %err, "cannot persist unknown runtime host disconnect boundary");
            }
            let exit = exited.unwrap_or_else(|| {
                // The host went away without a word: killed from outside, or by our Kill
                // (which takes the host down with the tree).
                // A disconnect is not proof the host died. Keep its record for discovery
                // and the next adoption attempt; discovery removes confirmed stale hosts.
                ExitInfo {
                    cause: if requested.load(Ordering::SeqCst) {
                        ExitCause::Killed
                    } else {
                        ExitCause::Lost
                    },
                    code: None,
                }
            });
            let _ = exit_tx.send(Some(exit));
            drop(feed);
        }
    });

    let launched = Launched {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: tail,
        process: ProcessHandle::new(
            child_pid,
            Some(owner),
            exit_rx,
            Arc::new(HostKiller {
                out: out_tx,
                requested,
            }),
        )
        .with_detach_feed(feed_rx),
    };
    Ok((launched, [writer_task, stdin_task, reader_task]))
}

/// Existing transport tests use a real file receipt rather than depending on a Hub.
#[cfg(test)]
pub(super) async fn connect_for_test(record: &HostRecord) -> Result<Launched, String> {
    use crossagents_core::CoreError;
    use std::io::Write;

    struct TestJournal(std::sync::Mutex<(std::fs::File, u64)>);

    #[async_trait::async_trait]
    impl HostCommitJournal for TestJournal {
        async fn frontier(&self, _: &HostSource) -> Result<u64, CoreError> {
            Ok(self.0.lock().unwrap().1)
        }

        async fn commit(&self, receipt: &HostReceipt) -> Result<HostCommit, CoreError> {
            let mut journal = self.0.lock().unwrap();
            if receipt.last <= journal.1 {
                return Ok(HostCommit::PreviouslyRecorded);
            }
            assert_eq!(receipt.first, journal.1 + 1);
            writeln!(journal.0, "{}", serde_json::to_string(receipt).unwrap())
                .and_then(|()| journal.0.sync_all())
                .map_err(|err| CoreError::Storage(err.to_string()))?;
            journal.1 = receipt.last;
            Ok(HostCommit::Recorded)
        }
        async fn record_suppressed_replay(&self, cursor: &HostCursor) -> Result<(), CoreError> {
            let mut journal = self.0.lock().unwrap();
            writeln!(journal.0, "suppressed {}", cursor.seq)
                .and_then(|()| journal.0.sync_all())
                .map_err(|err| CoreError::Storage(err.to_string()))
        }
        async fn record_unknown_boundary(
            &self,
            boundary: &HostUnknownBoundary,
        ) -> Result<(), CoreError> {
            let mut journal = self.0.lock().unwrap();
            writeln!(journal.0, "{}", serde_json::to_string(boundary).unwrap())
                .and_then(|()| journal.0.sync_all())
                .map_err(|err| CoreError::Storage(err.to_string()))
        }
    }

    let journal = Arc::new(TestJournal(std::sync::Mutex::new((
        tempfile::tempfile().unwrap(),
        0,
    ))));
    let owner = generation();
    let (launched, _) = connect_with(
        record,
        owner,
        LeaveSignal::Global { generation: owner },
        Some(journal),
    )
    .await?;
    Ok(launched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn spawn_timeout_kills_process_tree_and_reaps_child() {
        let dir = tempfile::tempdir().unwrap();
        let pids_path = dir.path().join("pids.txt");
        let (program, args) = if cfg!(windows) {
            let script = dir.path().join("hang.ps1");
            std::fs::write(
                &script,
                format!(
                    "$child = Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 30' -PassThru -WindowStyle Hidden\n\
                     Set-Content -Path '{}' -Value \"$PID $($child.Id)\"\n\
                     Start-Sleep -Seconds 30\n",
                    pids_path.display()
                ),
            )
            .unwrap();
            (
                "powershell".to_owned(),
                vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-File".to_owned(),
                    script.display().to_string(),
                ],
            )
        } else {
            let script = dir.path().join("hang.sh");
            std::fs::write(
                &script,
                format!(
                    "sleep 30 &\nchild=$!\nprintf '%s %s\\n' \"$$\" \"$child\" > '{}'\nwait\n",
                    pids_path.display()
                ),
            )
            .unwrap();
            ("sh".to_owned(), vec![script.display().to_string()])
        };

        let settings = Settings {
            command: std::iter::once(program).chain(args).collect(),
            dir: dir.path().to_path_buf(),
        };
        let spec = HostSpec {
            id: "timeout-test".into(),
            owner: "test".into(),
            label: "timeout-test".into(),
            program: std::path::PathBuf::from("unused"),
            args: vec![],
            cwd: dir.path().to_path_buf(),
            env: vec![],
            env_remove: vec![],
        };

        let err = spawn_with_timeout(&settings, spec, Duration::from_millis(500))
            .await
            .err()
            .expect("spawn must time out");
        assert_eq!(err, "the runtime host did not start");

        let pids_text = std::fs::read_to_string(&pids_path).unwrap_or_default();
        let pids: Vec<&str> = pids_text.split_whitespace().collect();
        assert_eq!(
            pids.len(),
            2,
            "expected parent and child pids, got: {pids_text:?}"
        );

        #[cfg(unix)]
        for pid in pids {
            let alive = std::process::Command::new("kill")
                .args(["-0", pid])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            assert!(!alive, "pid {pid} must be killed and reaped");
        }
    }

    #[tokio::test]
    async fn storage_failure_never_acknowledges_a_source_frame() {
        use crossagents_core::CoreError;

        struct FailingJournal;
        #[async_trait::async_trait]
        impl HostCommitJournal for FailingJournal {
            async fn frontier(&self, _: &HostSource) -> Result<u64, CoreError> {
                Ok(0)
            }
            async fn commit(&self, _: &HostReceipt) -> Result<HostCommit, CoreError> {
                Err(CoreError::Storage("fixture commit failed".into()))
            }
            async fn record_suppressed_replay(&self, _: &HostCursor) -> Result<(), CoreError> {
                unreachable!()
            }
            async fn record_unknown_boundary(
                &self,
                _: &HostUnknownBoundary,
            ) -> Result<(), CoreError> {
                Err(CoreError::Storage("fixture commit failed".into()))
            }
        }

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read).lines();
            assert!(reader.next_line().await.unwrap().is_some());
            write
                .write_all(
                    encode(&FromHost::Hello {
                        child_pid: None,
                        replay: Some(ReplayWindow {
                            acknowledged: 0,
                            first_retained: 1,
                            last: 1,
                        }),
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
            write
                .write_all(
                    encode(&FromHost::Out {
                        seq: 1,
                        line: "delta".into(),
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
            while let Some(line) = reader.next_line().await.unwrap() {
                assert!(!matches!(
                    serde_json::from_str::<ToHost>(&line).unwrap(),
                    ToHost::Ack { .. }
                ));
            }
        });
        let record = HostRecord {
            id: "commit-failure".into(),
            owner: "test".into(),
            label: "test".into(),
            host_pid: 0,
            child_pid: None,
            port: addr.port(),
            token: "tok".into(),
            started_at: chrono::Utc::now(),
            isolation: "test".into(),
            exited: false,
            error: None,
        };
        let (leave_tx, leave_rx) = watch::channel(false);
        let (mut launched, tasks) = connect_with(
            &record,
            1,
            LeaveSignal::Local(leave_rx),
            Some(Arc::new(FailingJournal)),
        )
        .await
        .unwrap();
        let exit = launched
            .process
            .exit_within(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(exit.cause, ExitCause::Lost);
        let mut bytes = Vec::new();
        launched.stdout.read_to_end(&mut bytes).await.unwrap();
        assert!(
            bytes.is_empty(),
            "failed claim must not deliver an untracked frame"
        );
        leave_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            for task in tasks {
                task.await.unwrap();
            }
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn leave_signal_exits_tasks_and_closes_tcp_and_pipe_cleanly() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            let mut hello = String::new();
            reader.read_line(&mut hello).await.unwrap();
            write
                .write_all(
                    encode(&FromHost::Hello {
                        child_pid: None,
                        replay: None,
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
            // Wait until the client closes its TCP write half.
            let mut buf = [0u8; 16];
            let n = reader.get_mut().read(&mut buf).await.unwrap();
            assert_eq!(n, 0, "expected client TCP half to close cleanly");
            drop(write);
        });

        let record = HostRecord {
            id: "leave-test".into(),
            owner: "test".into(),
            label: "leave-test".into(),
            host_pid: 0,
            child_pid: None,
            port: addr.port(),
            token: "tok".into(),
            started_at: chrono::Utc::now(),
            isolation: "test".into(),
            exited: false,
            error: None,
        };
        let (leave_tx, leave_rx) = watch::channel(false);
        let (
            Launched {
                mut stdout,
                process,
                ..
            },
            tasks,
        ) = connect_with(&record, 1, LeaveSignal::Local(leave_rx), None)
            .await
            .unwrap();

        leave_tx.send(true).unwrap();

        // All three client tasks exit immediately without leaking.
        tokio::time::timeout(Duration::from_secs(1), async move {
            for task in tasks {
                task.await.unwrap();
            }
        })
        .await
        .expect("all host client tasks must exit on leave");

        // Server sees TCP EOF immediately.
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .expect("server must see TCP close")
            .unwrap();

        // Dropping ProcessHandle drops the transferred duplex feed, closing stdout cleanly.
        drop(process);
        let mut buf = [0u8; 8];
        let n = tokio::time::timeout(Duration::from_secs(1), stdout.read(&mut buf))
            .await
            .expect("stdout must close once ProcessHandle is dropped")
            .unwrap();
        assert_eq!(n, 0);
    }
}
