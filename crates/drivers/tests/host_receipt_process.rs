//! A real runtime-host process and an actual failing SQLite receipt, without a Hub.
mod common;

use common::{crossagents_bin, mock_agent, wait_limit};
use crossagents_core::CoreError;
use crossagents_core::driver::host_delivery::{
    HostCommit, HostCommitJournal, HostCursor, HostReceipt, HostSource, HostUnknownBoundary,
};
use crossagents_drivers::host::{self, HostRecord};
use crossagents_drivers::launch::{LaunchSpec, launch};
use crossagents_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

async fn peer(record: &HostRecord) -> (BufReader<TcpStream>, Value) {
    let mut socket = TcpStream::connect(("127.0.0.1", record.port))
        .await
        .unwrap();
    let hello = json!({"t":"hello","id":record.id,"token":record.token});
    socket
        .write_all(format!("{hello}\n").as_bytes())
        .await
        .unwrap();
    let mut socket = BufReader::new(socket);
    let response = frame(&mut socket).await;
    assert_eq!(response["t"], "hello");
    assert!(response["replay"].is_object());
    (socket, response)
}

async fn frame(socket: &mut BufReader<TcpStream>) -> Value {
    let mut line = String::new();
    let n = tokio::time::timeout(wait_limit(), socket.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(n, 0, "host went away before observation");
    serde_json::from_str(&line).unwrap()
}

fn source(record: &HostRecord) -> HostSource {
    HostSource {
        id: record.id.clone(),
        started_at: record.started_at,
    }
}

#[tokio::test]
async fn real_host_does_not_ack_a_failed_sqlite_receipt() {
    let home = tempfile::tempdir().unwrap();
    let runtimes = home.path().join("runtimes");
    let db = home.path().join("receipts.sqlite");
    let store = Arc::new(SqliteStore::open(&db).await.unwrap());

    struct CloseOnCommit(Arc<SqliteStore>);
    #[async_trait::async_trait]
    impl HostCommitJournal for CloseOnCommit {
        async fn frontier(&self, source: &HostSource) -> Result<u64, CoreError> {
            self.0.frontier(source).await
        }
        async fn commit(&self, receipt: &HostReceipt) -> Result<HostCommit, CoreError> {
            // Fail the actual SQLite transaction, after a successful handshake.
            self.0.close().await;
            self.0.commit(receipt).await
        }
        async fn record_suppressed_replay(&self, cursor: &HostCursor) -> Result<(), CoreError> {
            self.0.record_suppressed_replay(cursor).await
        }
        async fn record_unknown_boundary(
            &self,
            boundary: &HostUnknownBoundary,
        ) -> Result<(), CoreError> {
            self.0.record_unknown_boundary(boundary).await
        }
    }
    host::enable_with_journal(
        host::Settings {
            command: vec![crossagents_bin(), "runtime-host".into()],
            dir: runtimes.clone(),
        },
        Arc::new(CloseOnCommit(store)),
    );
    let mut agent = launch(LaunchSpec {
        program: mock_agent().into(),
        args: vec!["app-server".into()],
        cwd: home.path().into(),
        env: vec![(
            "CODEX_HOME".into(),
            home.path().join("codex").display().to_string(),
        )],
        label: "receipt-fixture".into(),
        owner: Some("receipt-fixture".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    agent
        .stdin
        .write_all(format!("{initialize}\n").as_bytes())
        .await
        .unwrap();
    let exit = agent.process.exit_within(wait_limit()).await.unwrap();
    assert_eq!(exit.cause, crossagents_core::ExitCause::Lost);
    let record = host::records(&runtimes)
        .pop()
        .expect("disconnect must retain the host record");
    let (mut socket, hello) = peer(&record).await;
    assert_eq!(hello["replay"]["acknowledged"], 0);
    let replayed = frame(&mut socket).await;
    assert_eq!(replayed["seq"], 1);
    let reopened = SqliteStore::open(&db).await.unwrap();
    assert_eq!(reopened.frontier(&source(&record)).await.unwrap(), 0);
    reopened.close().await;
    socket
        .get_mut()
        .write_all(b"{\"t\":\"kill\"}\n")
        .await
        .unwrap();
    drop(socket);
    drop(agent);
    tokio::time::timeout(wait_limit(), async {
        while !host::records(&runtimes).is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("fixture host must terminate");
    host::disable();
}
