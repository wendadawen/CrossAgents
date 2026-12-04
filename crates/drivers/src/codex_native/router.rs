use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    CoreError, MessageId, PermissionDecision, PermissionHandler, PermissionPolicy, SessionEvent,
    SessionEventKind, TokenUsage,
};
use serde_json::Value;
use tokio::sync::{Notify, mpsc, oneshot};

use super::wire::{self, TurnEnd, method};
use crate::jsonrpc::{RpcError, RpcHandler, RpcReply};
use crossagents_core::driver::{DriverTurnRef, PermissionAnswer};
use crossagents_core::tool_lifecycle::{
    ApprovalDelivery, ApprovalRequestId, DeliveryEvidence, DeliveryUnknownReason,
};

/// Messages for a thread no session has claimed yet, kept for it (adopted processes only).
const ORPHANS_KEPT: usize = 5_000;
/// How long a permission request for an unclaimed thread waits for its session.
const CLAIM_WAIT: Duration = Duration::from_secs(30);

/// Routes the process's messages to the sessions, by thread id.
#[derive(Default)]
pub(super) struct Router {
    threads: Mutex<HashMap<String, Arc<ThreadSink>>>,
    /// We are stopping the process: its exit is not a failure.
    pub(super) closing: AtomicBool,
    pub(super) exited: AtomicBool,
    /// Taken over from a previous hub: messages for threads whose sessions have not been
    /// taken over yet wait in `orphans`.
    pub(super) adopted: bool,
    orphans: Mutex<HashMap<String, Vec<(String, Value)>>>,
    claimed: Notify,
}

impl Router {
    pub(super) fn new(adopted: bool) -> Self {
        Self {
            adopted,
            ..Self::default()
        }
    }

    pub(super) fn get(&self, thread_id: &str) -> Option<Arc<ThreadSink>> {
        self.lock().get(thread_id).cloned()
    }

    /// Adds the thread's session and hands it what arrived for it before.
    pub(super) fn insert(&self, thread_id: &str, sink: Arc<ThreadSink>) {
        self.lock().insert(thread_id.to_owned(), sink.clone());
        let waiting = crate::lock_unpoisoned(&self.orphans)
            .remove(thread_id)
            .unwrap_or_default();
        for (method, params) in waiting {
            route(&sink, &method, &params);
        }
        self.claimed.notify_waiters();
    }

    /// Keeps a message for a thread without a session; `false` if it is not kept.
    fn keep(&self, thread_id: &str, method: &str, params: &Value) -> bool {
        if !self.adopted {
            return false;
        }
        let mut orphans = crate::lock_unpoisoned(&self.orphans);
        let kept = orphans.entry(thread_id.to_owned()).or_default();
        if kept.len() < ORPHANS_KEPT {
            kept.push((method.to_owned(), params.clone()));
        }
        true
    }

    /// The thread's session, waiting for it to be taken over in an adopted process.
    async fn claimed(&self, thread_id: &str) -> Option<Arc<ThreadSink>> {
        if !self.adopted {
            return self.get(thread_id);
        }
        let deadline = tokio::time::Instant::now() + CLAIM_WAIT;
        loop {
            let notified = self.claimed.notified();
            if let Some(sink) = self.get(thread_id) {
                return Some(sink);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }

    /// Removes the thread's sink if it is still `sink` (a resumed copy may have replaced it).
    pub(super) fn remove(&self, thread_id: &str, sink: &Arc<ThreadSink>) {
        let mut threads = self.lock();
        if threads.get(thread_id).is_some_and(|s| Arc::ptr_eq(s, sink)) {
            threads.remove(thread_id);
        }
    }

    fn all(&self) -> Vec<Arc<ThreadSink>> {
        self.lock().values().cloned().collect()
    }

    pub(super) fn drain(&self) -> Vec<Arc<ThreadSink>> {
        self.lock().drain().map(|(_, s)| s).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<ThreadSink>>> {
        crate::lock_unpoisoned(&self.threads)
    }
}

/// A `turn/steer` write that did not succeed. Codex answering with an error proves it did
/// not take the message; no answer at all proves nothing.
#[derive(Debug)]
pub(super) enum SteerWriteFailure {
    /// Codex answered with an error: the message is definitely not in.
    Refused(String),
    /// No answer came in time: it may or may not have arrived.
    NoAnswer(String),
}

impl SteerWriteFailure {
    pub(super) fn into_error(self) -> CoreError {
        match self {
            Self::Refused(what) => CoreError::Agent(what),
            Self::NoAnswer(what) => CoreError::OutcomeUnknown(what),
        }
    }
}

/// A `turn/steer` write, with the timeout here rather than in the generic request path: an
/// answer from Codex settles it either way, while no answer proves nothing.
pub(super) async fn steer_write<F>(timeout: Duration, write: F) -> Result<Value, SteerWriteFailure>
where
    F: std::future::Future<Output = Result<Value, RpcError>>,
{
    match tokio::time::timeout(timeout, write).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(SteerWriteFailure::Refused(format!(
            "{}: {err}",
            method::TURN_STEER
        ))),
        Err(_) => Err(SteerWriteFailure::NoAnswer(format!(
            "{}: no answer within {}s; it may or may not have reached codex",
            method::TURN_STEER,
            timeout.as_secs()
        ))),
    }
}

/// One session's end of the router.
pub(super) struct ThreadSink {
    pub(super) events: mpsc::UnboundedSender<SessionEvent>,
    pub(super) permission: PermissionPolicy,
    pub(super) permissions: Option<Arc<dyn PermissionHandler>>,
    pub(super) turn: Mutex<TurnState>,
    pub(super) requests: Mutex<Option<u64>>,
    /// The thread's `total` just before this session's first model call: what the thread had
    /// used before the session began (a resumed thread has a history). Taken from the first
    /// notification; later usage is reported as `total` minus this.
    pub(super) usage_base: Mutex<Option<TokenUsage>>,
}

#[derive(Default)]
pub(super) struct TurnState {
    /// The running turn, once its id is known.
    pub(super) active: Option<String>,
    pub(super) adopting: bool,
    /// The turn/start response established which turn belongs to this prompt.
    pub(super) start_confirmed: bool,
    /// Wakes `prompt` when the turn completes.
    pub(super) waiter: Option<oneshot::Sender<TurnEnd>>,
    /// `interrupt` came before the turn id did.
    pub(super) interrupt_requested: bool,
    /// Messages steered into the turn that the model has not read yet.
    pub(super) steers: Vec<MessageId>,
    /// Completion can be observed before the turn/start reply supplies its identity.
    pub(super) pending_ends: HashMap<String, TurnEnd>,
}

/// `total` less `base`, field by field; a count that would fall below zero is zero.
fn since(total: &TokenUsage, base: &TokenUsage) -> TokenUsage {
    TokenUsage {
        input: total.input.saturating_sub(base.input),
        cached_input: total.cached_input.saturating_sub(base.cached_input),
        cache_write_input: total
            .cache_write_input
            .saturating_sub(base.cache_write_input),
        output: total.output.saturating_sub(base.output),
        reasoning_output: total.reasoning_output.saturating_sub(base.reasoning_output),
        total: total.total.saturating_sub(base.total),
        requests: None,
    }
}

impl ThreadSink {
    pub(super) fn emit(&self, mut kind: SessionEventKind, raw: Option<&Value>) {
        if let SessionEventKind::Usage {
            tokens: Some(tokens),
            ..
        } = &mut kind
            && let Some(usage) = raw.and_then(|v| v.get("tokenUsage"))
            && usage.get("last").is_some_and(Value::is_object)
        {
            // `total` is the thread's history and `last` the latest model call. The session
            // reports its own counts from zero, as the other drivers do: the baseline is the
            // thread's total before the first call this session saw (total - last), so a
            // resumed thread's history is not counted in the first turn. A new thread's
            // baseline is zero.
            let total = wire::token_counts(usage.get("total").unwrap_or(&Value::Null));
            let last = wire::token_counts(usage.get("last").unwrap_or(&Value::Null));
            let base = crate::lock_unpoisoned(&self.usage_base)
                .get_or_insert_with(|| since(&total, &last))
                .clone();
            *tokens = since(&total, &base);
            let mut requests = crate::lock_unpoisoned(&self.requests);
            if let Some(count) = requests.as_mut() {
                *count += 1;
            }
            tokens.requests = *requests;
        }
        let event = SessionEvent {
            kind,
            raw: raw.cloned(),
        };
        let _ = self.events.send(event);
    }

    pub(super) fn turn(&self) -> std::sync::MutexGuard<'_, TurnState> {
        crate::lock_unpoisoned(&self.turn)
    }

    /// Forgets a steer whose write failed. Codex refusing it means it is not in; no answer
    /// means it may be, so the id stays and a later read is still reported.
    pub(super) fn steer_failed(&self, message_id: MessageId, failure: &SteerWriteFailure) {
        if matches!(failure, SteerWriteFailure::Refused(_)) {
            self.turn().steers.retain(|steer| *steer != message_id);
        }
    }

    /// Forgets the running turn; a waiting `prompt` fails.
    pub(super) fn end_turn(&self) {
        let mut turn = self.turn();
        turn.active = None;
        turn.adopting = false;
        turn.start_confirmed = false;
        turn.waiter = None;
        turn.steers.clear();
        turn.pending_ends.clear();
    }
}

pub(super) struct ServerHandler {
    pub(super) router: Arc<Router>,
    pub(super) hosted: bool,
}

#[async_trait]
impl RpcHandler for ServerHandler {
    async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.request_with_id(&Value::Null, method, params)
            .await
            .result
    }

    async fn request_with_id(&self, id: &Value, method: &str, params: Value) -> RpcReply {
        let request_id = if id.is_null() {
            String::new()
        } else {
            id.to_string()
        };
        let Some(request) = wire::permission_request(&request_id, method, &params) else {
            return RpcReply::plain(Err(RpcError::method_not_found(method)));
        };
        let session_id = wire::thread_of(&params).map(str::to_owned);
        let sink = match &session_id {
            Some(id) => self.router.claimed(id).await,
            None => None,
        };
        let approval_id = ApprovalRequestId::new();
        let permission = match &sink {
            Some(sink) => match &sink.permissions {
                Some(handler) => handler.decide_with_receipt(approval_id, &request).await,
                None => PermissionAnswer::policy(sink.permission.decide()),
            },
            // Not one of ours: never approve on someone else's behalf.
            None => PermissionAnswer::policy(PermissionDecision::Deny),
        };
        let (answer, given) = wire::permission_response(method, &params, permission.decision);
        let Some(sink) = sink else {
            return RpcReply::plain(Ok(answer));
        };
        let hosted = self.hosted;
        let request_id = request.id.clone();
        let turn = request
            .turn_id
            .clone()
            .map_or(DriverTurnRef::Unknown, |turn_id| DriverTurnRef::Vendor {
                turn_id,
            });
        let call_id = params
            .get("itemId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        sink.emit(
            SessionEventKind::PermissionRequested {
                approval_id,
                request,
                session_id: session_id.clone(),
                turn: turn.clone(),
                call_id: call_id.clone(),
                decision: permission.decision,
                resolution: permission.resolution,
            },
            Some(&params),
        );
        RpcReply {
            result: Ok(answer),
            receipt: Some(Box::new(move |evidence| {
                // A runtime host accepts the frame through a local duplex pipe.
                // That write says nothing about the subsequent child stdin write.
                let evidence = if hosted && evidence == DeliveryEvidence::Written {
                    DeliveryEvidence::Unknown {
                        reason: DeliveryUnknownReason::WriteUnconfirmed,
                    }
                } else {
                    evidence
                };
                sink.emit(
                    SessionEventKind::ApprovalDelivered {
                        approval_id,
                        request_id,
                        session_id,
                        turn,
                        call_id,
                        delivery: ApprovalDelivery {
                            action: given,
                            evidence,
                        },
                    },
                    None,
                );
            })),
        }
    }

    async fn notification(&self, method: &str, params: Value) {
        let Some(thread_id) = wire::thread_of(&params) else {
            // Account-wide: every session of this account sees it.
            if method == method::RATE_LIMITS {
                for kind in wire::translate(method, &params) {
                    for sink in self.router.all() {
                        sink.emit(kind.clone(), Some(&params));
                    }
                }
            }
            return;
        };
        let Some(sink) = self.router.get(thread_id) else {
            self.router.keep(thread_id, method, &params);
            return;
        };
        route(&sink, method, &params);
    }
}

/// Hands one notification to the thread's session.
fn route(sink: &ThreadSink, method: &str, params: &Value) {
    {
        let mut turn = sink.turn();
        if method == method::TURN_STARTED
            && let Some(id) = wire::turn_started_id(params)
            && turn.active.is_none()
            && turn.waiter.is_some()
        {
            turn.active = Some(id.to_owned());
        } else if turn.adopting
            && turn.active.is_none()
            && turn.waiter.is_some()
            && method != method::TURN_COMPLETED
            && let Some(id) = params.get("turnId").and_then(Value::as_str)
        {
            // A turn taken over mid-way: its id comes with its next item.
            turn.active = Some(id.to_owned());
        }
    }
    for kind in wire::translate(method, params) {
        sink.emit(kind, Some(params));
    }
    // A steered message is read by the model's next request; the first output of the
    // running turn is the earliest sign of it. Approximate: `app-server` has no finer
    // "read" signal (no echo like Claude Code's `--replay-user-messages`).
    if matches!(
        method,
        method::ITEM_STARTED
            | method::ITEM_COMPLETED
            | method::AGENT_MESSAGE_DELTA
            | method::REASONING_SUMMARY_DELTA
            | method::REASONING_TEXT_DELTA
            | method::COMMAND_OUTPUT_DELTA
            | method::TURN_COMPLETED
    ) {
        let read = {
            let mut turn = sink.turn();
            let event_turn = if method == method::TURN_COMPLETED {
                wire::turn_started_id(params)
            } else {
                params.get("turnId").and_then(Value::as_str)
            };
            if turn.waiter.is_some()
                && !turn.steers.is_empty()
                && event_turn.is_some()
                && turn.active.as_deref() == event_turn
            {
                Some(std::mem::take(&mut turn.steers))
            } else {
                None
            }
        };
        for message_id in read.into_iter().flatten() {
            sink.emit(SessionEventKind::SteerRead { message_id }, Some(params));
        }
    }
    if method == method::TURN_COMPLETED
        && let Some(end) = wire::turn_end(params)
    {
        let mut turn = sink.turn();
        if (turn.start_confirmed || turn.adopting)
            && (turn.active.as_deref() == Some(end.turn_id.as_str())
                || (turn.adopting && turn.active.is_none() && turn.waiter.is_some()))
        {
            turn.active = None;
            turn.adopting = false;
            turn.start_confirmed = false;
            turn.steers.clear();
            turn.pending_ends.clear();
            if let Some(waiter) = turn.waiter.take() {
                let _ = waiter.send(end);
            }
        } else if !turn.start_confirmed && !turn.adopting && turn.waiter.is_some() {
            turn.pending_ends.insert(end.turn_id.clone(), end);
        }
    }
}
