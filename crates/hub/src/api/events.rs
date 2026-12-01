use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use crossagents_core::{AgentKey, Event};
use futures::Stream;
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use super::{ApiResult, AppState, EVENT_PAGE};

#[derive(Debug, Deserialize)]
pub(super) struct EventsQuery {
    since: Option<u64>,
    /// `false` ends the stream once history has been sent. Defaults to `true`.
    follow: Option<bool>,
    /// `true` skips history and sends only events published after the response starts.
    live: Option<bool>,
    /// Only events about this agent (name or id), see `EventKind::agent_id`.
    agent: Option<String>,
}

pub(super) async fn events(
    State(state): State<Arc<AppState>>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let since = last_event_id.or(query.since).unwrap_or(0);
    let agent = match &query.agent {
        Some(key) => Some(state.store().get_agent(&AgentKey::parse(key)).await?.id),
        None => None,
    };

    // Subscribe before responding: once the client sees the response headers, every
    // later event is guaranteed to reach it.
    let live = state.bus.subscribe();
    let (tx, rx) = mpsc::channel(256);
    // A stream is a viewer: the browser tools answer "open a window" at once when there is
    // none, instead of waiting 30 s for a GUI that is not running.
    let viewer = state.orchestrator.viewers().attach();
    let follow = query.follow.unwrap_or(true);
    if query.live.unwrap_or(false) {
        let latest = match state.store().latest_event_seq().await {
            Ok(seq) => seq,
            Err(err) => {
                tracing::error!(error = %err, "cannot read latest event");
                0
            }
        };
        tokio::spawn(stream_live(state, live, latest, tx));
    } else {
        tokio::spawn(stream_events(state, live, since, follow, tx));
    }
    let stream = ReceiverStream::new(rx)
        .filter(move |event| agent.is_none() || event.kind.agent_id() == agent)
        .map(move |event| {
            // Held for as long as this stream lives; dropped with it.
            let _ = &viewer;
            Ok(to_sse(&event))
        });
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

fn to_sse(event: &Event) -> SseEvent {
    SseEvent::default()
        .id(event.seq.to_string())
        .event(event.kind.type_name())
        .data(serde_json::to_string(event).unwrap_or_default())
}

/// Sends every event with `seq > since`, then follows live events, without gaps or
/// duplicates: subscribe first, replay history from the store, then skip broadcast events
/// already sent. If the subscriber lags behind, catch up from the store again.
async fn stream_events(
    state: Arc<AppState>,
    live: broadcast::Receiver<Event>,
    since: u64,
    follow: bool,
    tx: mpsc::Sender<Event>,
) {
    let mut last = since;
    if !replay(&state, &mut last, &tx).await || !follow {
        return;
    }
    stream_live(state, live, last, tx).await;
}

/// Forwards live events with `seq > last`, catching up from the store after lagging.
async fn stream_live(
    state: Arc<AppState>,
    mut live: broadcast::Receiver<Event>,
    mut last: u64,
    tx: mpsc::Sender<Event>,
) {
    loop {
        tokio::select! {
            _ = state.shutdown.cancelled() => return,
            _ = tx.closed() => return,
            received = live.recv() => match received {
                Ok(event) if event.seq > last => {
                    last = event.seq;
                    if tx.send(event).await.is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !replay(&state, &mut last, &tx).await {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

/// Sends stored events after `*last`. Returns `false` if the client went away.
async fn replay(state: &AppState, last: &mut u64, tx: &mpsc::Sender<Event>) -> bool {
    loop {
        let page = match state.store().events_since(*last, EVENT_PAGE).await {
            Ok(page) => page,
            Err(err) => {
                tracing::error!(error = %err, "cannot read events");
                return false;
            }
        };
        if page.is_empty() {
            return true;
        }
        for event in page {
            *last = event.seq;
            if tx.send(event).await.is_err() {
                return false;
            }
        }
    }
}
