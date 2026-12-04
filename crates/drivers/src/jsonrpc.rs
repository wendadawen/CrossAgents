//! JSON-RPC 2.0 over newline-delimited JSON, in both directions: we send requests and
//! notifications, and answer the peer's requests through an [`RpcHandler`].

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use async_trait::async_trait;
use crossagents_core::tool_lifecycle::{
    DeliveryEvidence, DeliveryFailureReason, DeliveryUnknownReason,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinHandle;

pub(crate) const METHOD_NOT_FOUND: i64 = -32601;
pub(crate) const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
/// Not a JSON-RPC code: the connection closed before a response arrived.
pub(crate) const CONNECTION_CLOSED: i64 = -32099;

#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("method not found: {method}"))
    }

    pub fn invalid_params(err: impl fmt::Display) -> Self {
        Self::new(INVALID_PARAMS, format!("invalid params: {err}"))
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (code {})", self.message, self.code)?;
        if let Some(data) = &self.data {
            write!(f, ": {data}")?;
        }
        Ok(())
    }
}

impl std::error::Error for RpcError {}

/// Answers requests and notifications coming from the peer.
#[async_trait]
pub trait RpcHandler: Send + Sync + 'static {
    async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError>;
    /// The original RPC id is scoped to this connection. A reply receipt observes
    /// only transport delivery and must not initiate any execution.
    async fn request_with_id(&self, _id: &Value, method: &str, params: Value) -> RpcReply {
        RpcReply::plain(self.request(method, params).await)
    }

    /// Called in arrival order, before any later message is processed.
    async fn notification(&self, method: &str, params: Value);
}

pub struct RpcReply {
    pub result: Result<Value, RpcError>,
    pub receipt: Option<Box<dyn FnOnce(DeliveryEvidence) + Send>>,
}

impl RpcReply {
    pub fn plain(result: Result<Value, RpcError>) -> Self {
        Self {
            result,
            receipt: None,
        }
    }
}

struct Outbound {
    line: String,
    written: Option<oneshot::Sender<DeliveryEvidence>>,
}

impl Outbound {
    fn plain(line: String) -> Self {
        Self {
            line,
            written: None,
        }
    }
}

struct PendingReply {
    tx: oneshot::Sender<Result<Value, RpcError>>,
    settled: Option<Box<dyn FnOnce() + Send>>,
}

impl PendingReply {
    fn finish(self, result: Result<Value, RpcError>) {
        if let Some(settled) = self.settled {
            settled();
        }
        let _ = self.tx.send(result);
    }
}

type Pending = Arc<Mutex<HashMap<i64, PendingReply>>>;

/// One side of a JSON-RPC connection. Cheap to clone.
#[derive(Clone)]
pub struct RpcPeer {
    out: mpsc::UnboundedSender<Outbound>,
    pending: Pending,
    next_id: Arc<AtomicI64>,
}

impl RpcPeer {
    /// Starts reading from `reader` and writing to `writer`. The returned task ends when the
    /// peer closes its side; pending requests then fail with [`CONNECTION_CLOSED`].
    pub fn spawn<R, W>(reader: R, writer: W, handler: Arc<dyn RpcHandler>) -> (Self, JoinHandle<()>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::spawn_from(reader, writer, handler, 1)
    }

    /// Like [`Self::spawn`], numbering requests from `first_id`: a connection taken over
    /// from another client may still carry answers to that client's requests, which must
    /// not be mistaken for answers to ours.
    pub(crate) fn spawn_from<R, W>(
        reader: R,
        writer: W,
        handler: Arc<dyn RpcHandler>,
        first_id: i64,
    ) -> (Self, JoinHandle<()>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (out, out_rx) = mpsc::unbounded_channel();
        let peer = Self {
            out,
            pending: Arc::default(),
            next_id: Arc::new(AtomicI64::new(first_id)),
        };
        tokio::spawn(write_loop(writer, out_rx));
        let task = tokio::spawn(read_loop(reader, handler, peer.clone()));
        (peer, task)
    }

    pub async fn request<P: Serialize, T: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<T, RpcError> {
        self.request_with_boundary(method, params, |_| None).await
    }

    /// Install a boundary before the request can reach the peer. Its settlement
    /// runs on the reader before any subsequent notification is delivered.
    pub(crate) async fn request_with_boundary<P: Serialize, T: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
        begin: impl FnOnce(i64) -> Option<Box<dyn FnOnce() + Send>> + Send,
    ) -> Result<T, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            let settled = begin(id);
            pending.insert(id, PendingReply { tx, settled });
        }
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if self.out.send(Outbound::plain(message.to_string())).is_err() {
            if let Some(pending) = self.pending.lock().await.remove(&id) {
                pending.finish(Err(closed()));
            }
            return Err(closed());
        }
        let result = rx.await.map_err(|_| closed())??;
        serde_json::from_value(result)
            .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("invalid {method} result: {e}")))
    }

    pub fn notify<P: Serialize>(&self, method: &str, params: P) -> Result<(), RpcError> {
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.out
            .send(Outbound::plain(message.to_string()))
            .map_err(|_| closed())
    }

    /// A notification with no `params` member, for methods that take none.
    pub(crate) fn notify_without_params(&self, method: &str) -> Result<(), RpcError> {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        self.out
            .send(Outbound::plain(message.to_string()))
            .map_err(|_| closed())
    }

    async fn respond(&self, id: Value, reply: RpcReply) {
        let message = match reply.result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        };
        let Some(receipt) = reply.receipt else {
            let _ = self.out.send(Outbound::plain(message.to_string()));
            return;
        };
        let (written, wait) = oneshot::channel();
        let outbound = Outbound {
            line: message.to_string(),
            written: Some(written),
        };
        let evidence = if self.out.send(outbound).is_err() {
            DeliveryEvidence::WriteFailed {
                reason: DeliveryFailureReason::QueueClosed,
            }
        } else {
            wait.await.unwrap_or(DeliveryEvidence::Unknown {
                reason: DeliveryUnknownReason::WriteUnconfirmed,
            })
        };
        receipt(evidence);
    }
}

fn closed() -> RpcError {
    RpcError::new(CONNECTION_CLOSED, "connection closed")
}

async fn write_loop<W: AsyncWrite + Unpin>(
    mut writer: W,
    mut rx: mpsc::UnboundedReceiver<Outbound>,
) {
    while let Some(Outbound {
        line,
        written: receipt,
    }) = rx.recv().await
    {
        let written = async {
            writer.write_all(line.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await
        };
        match written.await {
            Ok(()) => {
                if let Some(receipt) = receipt {
                    let _ = receipt.send(DeliveryEvidence::Written);
                }
            }
            Err(err) => {
                if let Some(receipt) = receipt {
                    let _ = receipt.send(DeliveryEvidence::Unknown {
                        reason: DeliveryUnknownReason::WriteUnconfirmed,
                    });
                }
                tracing::debug!(%err, "json-rpc write failed");
                return;
            }
        }
    }
}

async fn read_loop<R: AsyncRead + Unpin>(reader: R, handler: Arc<dyn RpcHandler>, peer: RpcPeer) {
    let mut lines = BufReader::new(reader).lines();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(err) => {
                tracing::debug!(%err, "json-rpc read failed");
                break;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(err) => {
                tracing::warn!(%err, line, "ignoring malformed json-rpc message");
                continue;
            }
        };
        dispatch(message, &handler, &peer).await;
    }
    // Fail everything still waiting.
    for (_, pending) in peer.pending.lock().await.drain() {
        pending.finish(Err(closed()));
    }
}

async fn dispatch(mut message: Value, handler: &Arc<dyn RpcHandler>, peer: &RpcPeer) {
    let id = message.get("id").cloned().filter(|id| !id.is_null());
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let params = message
        .get_mut("params")
        .map(Value::take)
        .unwrap_or(Value::Null);
    match (method, id) {
        (Some(method), Some(id)) => {
            // Requests may take a while (e.g. waiting for a human); never block the reader.
            let handler = handler.clone();
            let peer = peer.clone();
            tokio::spawn(async move {
                let reply = handler.request_with_id(&id, &method, params).await;
                peer.respond(id, reply).await;
            });
        }
        (Some(method), None) => handler.notification(&method, params).await,
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            let Some(pending) = peer.pending.lock().await.remove(&id) else {
                tracing::debug!(id, "response to unknown request");
                return;
            };
            let result = match message.get_mut("error").map(Value::take) {
                Some(error) => Err(serde_json::from_value(error)
                    .unwrap_or_else(|e| RpcError::new(INTERNAL_ERROR, format!("bad error: {e}")))),
                None => Ok(message
                    .get_mut("result")
                    .map(Value::take)
                    .unwrap_or(Value::Null)),
            };
            pending.finish(result);
        }
        (None, None) => tracing::warn!("ignoring json-rpc message without id or method"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Echoes requests back; records notifications.
    #[derive(Default)]
    struct Echo {
        notes: Mutex<Vec<(String, Value)>>,
    }

    #[async_trait]
    impl RpcHandler for Echo {
        async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
            match method {
                "echo" => Ok(params),
                _ => Err(RpcError::method_not_found(method)),
            }
        }
        async fn notification(&self, method: &str, params: Value) {
            self.notes.lock().await.push((method.into(), params));
        }
    }

    fn pair() -> (RpcPeer, RpcPeer, Arc<Echo>, Arc<Echo>) {
        let (a, b) = tokio::io::duplex(4096);
        let (ar, aw) = tokio::io::split(a);
        let (br, bw) = tokio::io::split(b);
        let ha = Arc::new(Echo::default());
        let hb = Arc::new(Echo::default());
        let (pa, _) = RpcPeer::spawn(ar, aw, ha.clone());
        let (pb, _) = RpcPeer::spawn(br, bw, hb.clone());
        (pa, pb, ha, hb)
    }

    #[tokio::test]
    async fn requests_round_trip_both_ways() {
        let (a, b, _, _) = pair();
        let r: Value = a.request("echo", json!({ "x": 1 })).await.unwrap();
        assert_eq!(r, json!({ "x": 1 }));
        let r: Value = b.request("echo", json!([2])).await.unwrap();
        assert_eq!(r, json!([2]));
    }

    #[tokio::test]
    async fn errors_are_returned() {
        let (a, _b, _, _) = pair();
        let err = a.request::<_, Value>("nope", json!({})).await.unwrap_err();
        assert_eq!(err.code, METHOD_NOT_FOUND);
    }

    #[tokio::test]
    async fn notifications_arrive_in_order() {
        let (a, b, _, hb) = pair();
        for i in 0..20 {
            a.notify("note", json!(i)).unwrap();
        }
        // A request after the notifications forces them all through.
        let _: Value = a.request("echo", json!(null)).await.unwrap();
        let _: Value = b.request("echo", json!(null)).await.unwrap();
        let notes = hb.notes.lock().await;
        let values: Vec<_> = notes.iter().map(|(_, v)| v.as_i64().unwrap()).collect();
        assert_eq!(values, (0..20).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn pending_requests_fail_when_peer_closes() {
        let (a, b) = tokio::io::duplex(4096);
        let (ar, aw) = tokio::io::split(a);
        let (pa, _) = RpcPeer::spawn(ar, aw, Arc::new(Echo::default()));
        let request = tokio::spawn(async move { pa.request::<_, Value>("slow", json!({})).await });
        tokio::task::yield_now().await;
        drop(b);
        let err = request.await.unwrap().unwrap_err();
        assert_eq!(err.code, CONNECTION_CLOSED);
    }
    #[tokio::test]
    async fn reply_receipt_correlates_real_rpc_id_and_completed_write() {
        struct RequestReceipt {
            observed: mpsc::UnboundedSender<(Value, DeliveryEvidence)>,
        }

        #[async_trait]
        impl RpcHandler for RequestReceipt {
            async fn request(&self, _method: &str, _params: Value) -> Result<Value, RpcError> {
                unreachable!("dispatch must preserve the wire id");
            }

            async fn request_with_id(&self, id: &Value, _method: &str, params: Value) -> RpcReply {
                let id = id.clone();
                let observed = self.observed.clone();
                RpcReply {
                    result: Ok(params),
                    receipt: Some(Box::new(move |evidence| {
                        let _ = observed.send((id, evidence));
                    })),
                }
            }

            async fn notification(&self, _method: &str, _params: Value) {}
        }

        let (driver, vendor) = tokio::io::duplex(1024);
        let (driver_read, driver_write) = tokio::io::split(driver);
        let (vendor_read, mut vendor_write) = tokio::io::split(vendor);
        let (observed, mut receipt) = mpsc::unbounded_channel();
        let (_peer, reader) = RpcPeer::spawn(
            driver_read,
            driver_write,
            Arc::new(RequestReceipt { observed }),
        );
        let id = json!("approval-7");
        vendor_write.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":\"approval-7\",\"method\":\"ask\",\"params\":{\"answer\":false}}\n").await.unwrap();
        let response = BufReader::new(vendor_read)
            .lines()
            .next_line()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&response).unwrap(),
            json!({"jsonrpc":"2.0","id":id,"result":{"answer":false}})
        );
        assert_eq!(receipt.recv().await, Some((id, DeliveryEvidence::Written)));
        drop(vendor_write);
        reader.await.unwrap();
    }
}
