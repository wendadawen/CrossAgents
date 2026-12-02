//! Runtime tests: pairing codes, the key file, the connection slot, and a tunnel end to end.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::client::Link;
use super::*;
use crate::proto::{CODE_PREFIX, PairedDevice};

fn invite() -> Invite {
    Invite {
        endpoint: SecretKey::generate().public().to_string(),
        relay: Some("https://relay.example./".into()),
        custom_relay: false,
        addrs: vec!["192.0.2.1:4433".into()],
        secret: "s3cret".into(),
        host: "CENTRE".into(),
        expires: 1_900_000_000,
    }
}

#[test]
fn codes_round_trip_and_survive_line_breaks() {
    let invite = invite();
    let code = invite.encode();
    assert!(code.starts_with(CODE_PREFIX));
    assert_eq!(Invite::decode(&code).unwrap(), invite);
    let broken = format!("  {}\n{}  ", &code[..20], &code[20..]);
    assert_eq!(Invite::decode(&broken).unwrap(), invite);
    let target = invite.target().unwrap();
    assert!(target.relay.is_some());
    assert_eq!(target.addrs.len(), 1);
}

#[test]
fn damaged_codes_are_refused() {
    assert!(Invite::decode("hello").is_err());
    assert!(Invite::decode("ca1-***").is_err());
    let mut bad = invite();
    bad.endpoint = "not-a-key".into();
    assert!(Invite::decode(&bad.encode()).is_err());
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ca-link-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn keys_persist() {
    let dir = scratch_dir("key");
    let path = dir.join("link.key");
    let first = load_or_create_key(&path).unwrap();
    let again = load_or_create_key(&path).unwrap();
    assert_eq!(first.public(), again.public());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn key_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode_of = |path: &std::path::Path| {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    };
    let dir = scratch_dir("key-mode");
    let path = dir.join("link.key");
    load_or_create_key(&path).unwrap();
    assert_eq!(mode_of(&path), 0o600);
    assert!(!path.with_extension("partial").exists());
    // A key an older version left readable is locked down on the next load.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    load_or_create_key(&path).unwrap();
    assert_eq!(mode_of(&path), 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

struct Accepting;

#[async_trait::async_trait]
impl Gate for Accepting {
    async fn tunnel(&self, token: &str) -> Result<(), Refusal> {
        if token == "good" {
            Ok(())
        } else {
            Err(Refusal::new("unauthorized", "revoked"))
        }
    }
    async fn redeem(
        &self,
        secret: &str,
        name: &str,
        _os: Option<&str>,
    ) -> Result<PairedCredentials, Refusal> {
        if secret == "s3cret" {
            Ok(PairedCredentials {
                device: PairedDevice {
                    id: "d1".into(),
                    name: name.into(),
                    level: "write".into(),
                    created_at: "2026-01-01T00:00:00Z".into(),
                    os: None,
                },
                token: "good".into(),
            })
        } else {
            Err(Refusal::new("expired", "used"))
        }
    }
}

#[tokio::test]
async fn connection_slot_lock_is_not_held_while_dialing() {
    let endpoint = bind(
        None,
        false,
        &Network {
            proxy: Some("direct".into()),
            relay: None,
        },
    )
    .await
    .unwrap();
    let id = SecretKey::generate().public().to_string();
    let link = Arc::new(Link::new(
        endpoint,
        Target::new(&id, None).unwrap(),
        "tok".into(),
        Arc::new(|_| {}),
    ));

    let dial_guard = link.dial_lock.lock().await;
    // `connection` slot lock must remain uncontended while a dial is in progress.
    assert!(link.slot_is_free());
    // A concurrent `connection()` waits on `dial_lock` (singleflight) rather than dialing twice.
    let waiter = link.clone();
    let handle = tokio::spawn(async move { waiter.connection().await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!handle.is_finished());
    handle.abort();
    drop(dial_guard);
    link.endpoint.close().await;
}

/// Both sides on this machine, through the real endpoint (direct paths on loopback; no
/// relay needed). Ignored by default: binding reaches n0's relays and DNS.
#[tokio::test]
#[ignore = "uses the network (n0 relays)"]
async fn tunnel_end_to_end() {
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hub = echo.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = tcp.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let server = bind(Some(SecretKey::generate()), true, &Network::default())
        .await
        .unwrap();
    server.online().await;
    let id = server.id().to_string();
    let cancel = CancellationToken::new();
    tokio::spawn(serve(server, hub, Arc::new(Accepting), cancel.clone()));
    let mut invite = invite();
    invite.endpoint = id.clone();
    invite.relay = None;
    let paired = redeem(&invite, "laptop", None, None).await.unwrap();
    assert_eq!(paired.token, "good");
    assert_eq!(paired.device.name, "laptop");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(forward(
        Target::new(&id, None).unwrap(),
        "good".into(),
        "127.0.0.1:0".parse().unwrap(),
        None,
        move |e| {
            let _ = tx.send(e);
        },
    ));
    let Some(Event::Listening { port }) = rx.recv().await else {
        panic!()
    };
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tcp.write_all(b"ping\n").await.unwrap();
    let mut buf = [0u8; 5];
    tcp.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"ping\n");
    cancel.cancel();
}
