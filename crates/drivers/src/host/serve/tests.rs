use super::*;
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn input_byte_budget_releases_progress_and_rejects_overflow() {
    let (input, mut rx) = input_channel(100);
    input.send(vec![0; 80]).unwrap();
    assert!(input.send(vec![0; 21]).is_err());
    assert_eq!(input.bytes.load(Ordering::SeqCst), 80);
    let frame = rx.recv().await.unwrap();
    drop(frame);
    assert_eq!(input.bytes.load(Ordering::SeqCst), 0);
    input.send(vec![0; 100]).unwrap();
    drop(rx);
    assert_eq!(input.bytes.load(Ordering::SeqCst), 0);
    assert!(input.send(vec![0; 1]).is_err());
    assert_eq!(input.bytes.load(Ordering::SeqCst), 0);
    let (normal, mut rx) = input_channel(INPUT_BUDGET);
    // Larger than the ~27.7 MiB HTTP message limit, including base64 attachments.
    normal.send(vec![0; 32 * 1024 * 1024]).unwrap();
    assert_eq!(rx.recv().await.unwrap().bytes.len(), 32 * 1024 * 1024);
    let (small, mut rx) = input_channel(INPUT_BUDGET);
    for _ in 0..INPUT_FRAME_LIMIT {
        small.send(vec![0]).unwrap();
    }
    assert!(small.send(vec![0]).is_err());
    drop(rx.recv().await.unwrap());
    small.send(vec![0]).unwrap();
}

#[tokio::test]
async fn saturation_kills_and_records_diagnostic_without_blocking_controls() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(State::default());
    state.push(|seq| FromHost::Out {
        seq,
        line: "test".into(),
    });
    let kill = Arc::new(Notify::new());
    let (input, _rx) = input_channel(100);
    let (close, _close_rx) = watch::channel(false);
    let server = tokio::spawn({
        let state = state.clone();
        let kill = kill.clone();
        async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle(
                stream,
                1,
                state,
                ("id".into(), "token".into(), None),
                input,
                close,
                (kill, Arc::new(AtomicBool::new(false))),
            )
            .await;
        }
    });
    let mut peer = TcpStream::connect(address).await.unwrap();
    peer.write_all(
        encode(&ToHost::Hello {
            id: "id".into(),
            token: "token".into(),
        })
        .as_bytes(),
    )
    .await
    .unwrap();
    peer.write_all(
        encode(&ToHost::In {
            line: "x".repeat(80),
        })
        .as_bytes(),
    )
    .await
    .unwrap();
    peer.write_all(
        encode(&ToHost::Ack {
            seq: 1,
            evidence: Some(AckEvidence::DurableUnknown),
        })
        .as_bytes(),
    )
    .await
    .unwrap();
    peer.write_all(
        encode(&ToHost::In {
            line: "y".repeat(80),
        })
        .as_bytes(),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(1), kill.notified())
        .await
        .unwrap();
    {
        let f = state.frames.lock().unwrap();
        assert_eq!(f.acked, 1);
        assert!(
            f.kept
                .iter()
                .any(|(_, line)| line.contains("byte budget") && line.contains("queued bytes=81"))
        );
    }
    drop(peer);
    server.await.unwrap();
}

#[tokio::test]
async fn final_diagnostic_survives_a_noisy_stderr_tail() {
    let state = State::default();
    state.input_fault("runtime host stdin failure: stalled".into());
    for _ in 0..100 {
        state.push(|seq| FromHost::Err {
            seq,
            line: "child stderr".into(),
        });
    }
    state.repeat_diagnostic();
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.attach(1, None, tx);
    let tail = crate::process::StderrTail::default();
    while let Ok(line) = rx.try_recv() {
        if let FromHost::Err { line, .. } = serde_json::from_str(&line).unwrap() {
            tail.push(line).await;
        }
    }
    assert!(
        tail.describe("exited")
            .await
            .contains("runtime host stdin failure: stalled")
    );
}

// Run the real host in a separate test process: on Windows it owns a Job Object,
// which must never be assigned to the parent test runner.
#[test]
fn host_process_entry() {
    if let Ok(dir) = std::env::var("CROSSAGENTS_TEST_HOST_DIR") {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(super::serve(PathBuf::from(dir), "test-host".into()))
            .unwrap();
    }
}

#[tokio::test]
async fn offline_stall_is_retained_for_adoption_with_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let (program, args) = if cfg!(windows) {
        (
            crate::process::resolve_program("powershell"),
            vec![
                "-NoProfile".into(),
                "-Command".into(),
                "Start-Sleep -Seconds 90".into(),
            ],
        )
    } else {
        (PathBuf::from("sh"), vec!["-c".into(), "sleep 90".into()])
    };
    let spec = HostSpec {
        id: "test-host".into(),
        owner: "test".into(),
        label: "test".into(),
        program,
        args,
        cwd: dir.path().into(),
        env: vec![],
        env_remove: vec![],
    };
    std::fs::write(
        dir.path().join("test-host.spec.json"),
        serde_json::to_vec(&spec).unwrap(),
    )
    .unwrap();
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "host::serve::tests::host_process_entry",
            "--nocapture",
        ])
        .env("CROSSAGENTS_TEST_HOST_DIR", dir.path())
        .kill_on_drop(true)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let path = record_path(dir.path(), "test-host");
    let record = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(bytes) = tokio::fs::read(&path).await
                && let Ok(record) = serde_json::from_slice::<HostRecord>(&bytes)
            {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    let mut peer = TcpStream::connect(("127.0.0.1", record.port))
        .await
        .unwrap();
    peer.write_all(
        encode(&ToHost::Hello {
            id: record.id.clone(),
            token: record.token.clone(),
        })
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut peer = BufReader::new(peer);
    let mut hello = String::new();
    peer.read_line(&mut hello).await.unwrap();
    peer.get_mut()
        .write_all(
            encode(&ToHost::In {
                line: "x".repeat(1024 * 1024),
            })
            .as_bytes(),
        )
        .await
        .unwrap();
    drop(peer);
    let ended = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(bytes) = tokio::fs::read(&path).await
                && let Ok(record) = serde_json::from_slice::<HostRecord>(&bytes)
                && record.exited
            {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("host must retain its exited record");
    assert!(
        host.try_wait().unwrap().is_none(),
        "offline host must keep the unacknowledged exit"
    );
    let adopted = super::super::client::connect_for_test(&ended)
        .await
        .unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(5), adopted.process.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exit.cause, crossagents_core::ExitCause::Killed);
    let diagnostic = adopted.stderr.describe("exited").await;
    assert!(
        diagnostic.contains("stdin write stalled") || diagnostic.contains("stdin flush stalled"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("no progress")
            && diagnostic.contains("frame written=")
            && diagnostic.contains("remaining=")
            && diagnostic.contains("total pending="),
        "{diagnostic}"
    );
    tokio::time::timeout(Duration::from_secs(5), host.wait())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn real_host_adoption_can_kill_a_child_not_reading_stdin() {
    for close_input in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (program, args) = if cfg!(windows) {
            (
                crate::process::resolve_program("powershell"),
                vec![
                    "-NoProfile".into(),
                    "-Command".into(),
                    "Start-Sleep -Seconds 60".into(),
                ],
            )
        } else {
            (PathBuf::from("sh"), vec!["-c".into(), "sleep 60".into()])
        };
        let spec = HostSpec {
            id: "test-host".into(),
            owner: "test".into(),
            label: "test".into(),
            program,
            args,
            cwd: dir.path().into(),
            env: vec![],
            env_remove: vec![],
        };
        std::fs::write(
            dir.path().join("test-host.spec.json"),
            serde_json::to_vec(&spec).unwrap(),
        )
        .unwrap();
        let mut host = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "host::serve::tests::host_process_entry",
                "--nocapture",
            ])
            .env("CROSSAGENTS_TEST_HOST_DIR", dir.path())
            .kill_on_drop(true)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let record = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Ok(bytes) = tokio::fs::read(record_path(dir.path(), "test-host")).await
                    && let Ok(record) = serde_json::from_slice::<HostRecord>(&bytes)
                {
                    break record;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("host record");
        // A prior hub connects and departs. The next connection is the adopted session.
        let mut first = TcpStream::connect(("127.0.0.1", record.port))
            .await
            .unwrap();
        first
            .write_all(
                encode(&ToHost::Hello {
                    id: record.id.clone(),
                    token: record.token.clone(),
                })
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut first = BufReader::new(first);
        let mut hello = String::new();
        first.read_line(&mut hello).await.unwrap();
        drop(first);
        let mut adopted = super::super::client::connect_for_test(&record)
            .await
            .unwrap();
        adopted
            .stdin
            .write_all(format!("{}\n", "x".repeat(1024 * 1024)).as_bytes())
            .await
            .unwrap();
        adopted
            .stdin
            .write_all(b"{\"type\":\"control_response\",\"request_id\":\"permission\"}\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        if close_input {
            drop(adopted.stdin);
        } else {
            adopted.process.start_kill();
        }
        let exit = tokio::time::timeout(Duration::from_secs(5), adopted.process.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(exit.cause, crossagents_core::ExitCause::Killed);
        tokio::time::timeout(Duration::from_secs(5), host.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn hosted_permission_frame_follows_slow_large_frame() {
    let (reader, writer) = tokio::io::duplex(8);
    let (tx, rx) = input_channel(INPUT_BUDGET);
    let (_close, close_rx) = watch::channel(false);
    let kill = Arc::new(Notify::new());
    let task = tokio::spawn(write_input(
        writer,
        rx,
        close_rx,
        kill.clone(),
        Arc::new(State::default()),
        Duration::from_secs(2),
    ));
    let first = format!("{{\"prompt\":\"{}\"}}\n", "x".repeat(4096));
    let permission = b"{\"type\":\"control_response\",\"request_id\":\"permission\"}\n";
    tx.send(first.as_bytes().to_vec()).unwrap();
    tx.send(permission.to_vec()).unwrap();
    let mut lines = BufReader::new(reader).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), first.trim_end());
    assert_eq!(
        lines.next_line().await.unwrap().unwrap(),
        std::str::from_utf8(permission).unwrap().trim_end()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), kill.notified())
            .await
            .is_err()
    );
    drop(tx);
    task.await.unwrap();
}

#[tokio::test]
async fn large_hosted_frame_survives_a_long_tool_backpressure() {
    let (reader, writer) = tokio::io::duplex(8192);
    let (tx, rx) = input_channel(INPUT_BUDGET);
    let (_close, close_rx) = watch::channel(false);
    let kill = Arc::new(Notify::new());
    let task = tokio::spawn(write_input(
        writer,
        rx,
        close_rx,
        kill.clone(),
        Arc::new(State::default()),
        Duration::from_secs(5),
    ));
    let large = format!("{{\"prompt\":\"{}\"}}\n", "x".repeat(2 * 1024 * 1024));
    let permission = "{\"type\":\"control_response\",\"request_id\":\"permission\"}";
    tx.send(large.as_bytes().to_vec()).unwrap();
    tx.send(format!("{permission}\n").into_bytes()).unwrap();
    tokio::time::sleep(Duration::from_millis(3100)).await;
    let mut lines = BufReader::new(reader).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), large.trim_end());
    assert_eq!(lines.next_line().await.unwrap().unwrap(), permission);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), kill.notified())
            .await
            .is_err()
    );
    drop(tx);
    task.await.unwrap();
}

#[tokio::test]
async fn progress_for_more_than_three_seconds_does_not_kill() {
    let (mut reader, writer) = tokio::io::duplex(8);
    let (tx, rx) = input_channel(INPUT_BUDGET);
    let (_close, close_rx) = watch::channel(false);
    let kill = Arc::new(Notify::new());
    let task = tokio::spawn(write_input(
        writer,
        rx,
        close_rx,
        kill.clone(),
        Arc::new(State::default()),
        Duration::from_secs(1),
    ));
    tx.send(vec![b'x'; 400]).unwrap();
    let started = tokio::time::Instant::now();
    let mut bytes = vec![0; 400];
    for chunk in bytes.chunks_mut(8) {
        reader.read_exact(chunk).await.unwrap();
        tokio::time::sleep(Duration::from_millis(70)).await;
    }
    assert!(started.elapsed() > Duration::from_secs(3));
    assert!(bytes.iter().all(|b| *b == b'x'));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), kill.notified())
            .await
            .is_err()
    );
    drop(tx);
    task.await.unwrap();
}

#[tokio::test]
async fn stalled_input_and_close_kill_the_child() {
    for close_during_write in [false, true] {
        let (_reader, writer) = tokio::io::duplex(8);
        let (tx, rx) = input_channel(INPUT_BUDGET);
        let (close, close_rx) = watch::channel(false);
        let kill = Arc::new(Notify::new());
        let task = tokio::spawn(write_input(
            writer,
            rx,
            close_rx,
            kill.clone(),
            Arc::new(State::default()),
            Duration::from_millis(200),
        ));
        tx.send(vec![b'x'; 1024]).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        if close_during_write {
            close.send(true).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(1), kill.notified())
            .await
            .unwrap();
        task.await.unwrap();
    }
}

#[tokio::test]
async fn reconnected_host_handles_kill_while_stdin_is_blocked() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(State::default());
    let kill = Arc::new(Notify::new());
    let (_reader, stdin) = tokio::io::duplex(8);
    let (input, rx) = input_channel(INPUT_BUDGET);
    let (close, close_rx) = watch::channel(false);
    let writer = tokio::spawn(write_input(
        stdin,
        rx,
        close_rx,
        kill.clone(),
        Arc::new(State::default()),
        Duration::from_secs(5),
    ));
    let server = tokio::spawn({
        let state = state.clone();
        let kill = kill.clone();
        async move {
            for conn in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(handle(
                    stream,
                    conn,
                    state.clone(),
                    ("id".into(), "token".into(), None),
                    input.clone(),
                    close.clone(),
                    (kill.clone(), Arc::new(AtomicBool::new(false))),
                ));
            }
        }
    });
    async fn connect(
        address: std::net::SocketAddr,
    ) -> (
        tokio::net::tcp::OwnedWriteHalf,
        BufReader<tokio::net::tcp::OwnedReadHalf>,
    ) {
        let (read, mut write) = TcpStream::connect(address).await.unwrap().into_split();
        write
            .write_all(
                encode(&ToHost::Hello {
                    id: "id".into(),
                    token: "token".into(),
                })
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut read = BufReader::new(read);
        let mut hello = String::new();
        read.read_line(&mut hello).await.unwrap();
        (write, read)
    }
    let (mut first, first_read) = connect(address).await;
    first
        .write_all(
            encode(&ToHost::In {
                line: "x".repeat(1024),
            })
            .as_bytes(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(first);
    drop(first_read);
    let (mut adopted, _read) = connect(address).await;
    adopted
        .write_all(encode(&ToHost::Kill).as_bytes())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), kill.notified())
        .await
        .unwrap();
    server.await.unwrap();
    writer.abort();
}

#[tokio::test]
async fn adopted_client_observes_exit_after_hosted_stdin_stalls() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(State::default());
    let kill = Arc::new(Notify::new());
    let (_reader, stdin) = tokio::io::duplex(8);
    let (input, rx) = input_channel(INPUT_BUDGET);
    let (close, close_rx) = watch::channel(false);
    let writer = tokio::spawn(write_input(
        stdin,
        rx,
        close_rx,
        kill.clone(),
        Arc::new(State::default()),
        Duration::from_millis(300),
    ));
    let server = tokio::spawn({
        let state = state.clone();
        let kill = kill.clone();
        async move {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(handle(
                stream,
                0,
                state.clone(),
                ("id".into(), "token".into(), None),
                input,
                close,
                (kill.clone(), Arc::new(AtomicBool::new(false))),
            ));
            kill.notified().await;
            state.push(|seq| FromHost::Exit {
                seq,
                code: None,
                killed: true,
            });
        }
    });
    let record = HostRecord {
        id: "id".into(),
        owner: "test".into(),
        label: "test".into(),
        host_pid: 0,
        child_pid: None,
        port: address.port(),
        token: "token".into(),
        started_at: chrono::Utc::now(),
        isolation: "test".into(),
        exited: false,
        error: None,
    };
    let mut adopted = super::super::client::connect_for_test(&record)
        .await
        .unwrap();
    adopted
        .stdin
        .write_all(format!("{}\n", "x".repeat(4096)).as_bytes())
        .await
        .unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(2), adopted.process.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exit.cause, crossagents_core::ExitCause::Killed);
    server.await.unwrap();
    writer.await.unwrap();
}

#[test]
fn replays_what_was_not_acknowledged() {
    let state = State::default();
    for n in 0..3 {
        state.push(|seq| FromHost::Out {
            seq,
            line: format!("line {n}"),
        });
    }
    let (old_tx, _old_rx) = mpsc::unbounded_channel();
    state.attach(1, None, old_tx);
    assert!(state.ack(1, 2));
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.attach(7, None, tx);
    let hello = serde_json::from_str::<FromHost>(&rx.try_recv().unwrap()).unwrap();
    assert_eq!(
        hello,
        FromHost::Hello {
            child_pid: None,
            replay: Some(super::super::wire::ReplayWindow {
                acknowledged: 2,
                first_retained: 3,
                last: 3,
            }),
        }
    );
    let first = rx.try_recv().unwrap();
    assert!(first.contains("\"seq\":3"), "{first}");
    assert!(rx.try_recv().is_err());
    state.push(|seq| FromHost::Exit {
        seq,
        code: Some(0),
        killed: false,
    });
    assert!(rx.try_recv().unwrap().contains("exit"));
    assert!(!state.end_acknowledged());
    assert!(!state.ack(1, 4), "superseded client cannot discard replay");
    assert!(!state.ack(7, 5), "future cursor cannot discard replay");
    assert!(!state.end_acknowledged());
    assert!(state.ack(7, 4));
    assert!(state.end_acknowledged());
    state.detach(7);
    assert!(!state.connected());
}

#[test]
fn retained_window_reports_evicted_unacknowledged_frames() {
    let state = State::default();
    for _ in 0..=super::io::KEEP {
        state.push(|seq| FromHost::Out {
            seq,
            line: String::new(),
        });
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.attach(1, None, tx);
    let hello = serde_json::from_str::<FromHost>(&rx.try_recv().unwrap()).unwrap();
    assert_eq!(
        hello,
        FromHost::Hello {
            child_pid: None,
            replay: Some(super::super::wire::ReplayWindow {
                acknowledged: 0,
                first_retained: 2,
                last: super::io::KEEP as u64 + 1,
            }),
        }
    );
}
