use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use crossagents_api_types::ErrorCode;
use crossagents_core::{Event, EventKind};
use futures::Stream;
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

use super::{ApiResult, AppError, AppState, EVENT_PAGE};

/// Safety window after a device token's cancellation fires so the matching `device.revoked`
/// bus event can be delivered to the SSE client before the stream closes.
const REVOKE_FLUSH_GRACE: Duration = Duration::from_millis(500);

#[derive(Debug, Deserialize)]
pub(super) struct EventsQuery {
    since: Option<u64>,
    /// `false` ends the stream once history has been sent. Defaults to `true`.
    follow: Option<bool>,
    /// `true` skips history and sends only events published after the response starts.
    live: Option<bool>,
    /// The desktop's native browser bridge is available to claim browser requests.
    browser: Option<bool>,
    /// Only events about this agent (name or id), see `EventKind::agent_id`.
    agent: Option<String>,
}

fn is_revocation_for(event: &Event, device_id: Option<&str>) -> bool {
    matches!(
        &event.kind,
        EventKind::DeviceRevoked { device } if device_id == Some(device.id.as_str())
    )
}

pub(super) async fn events(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<crate::transport::access::Grant>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    let device_id = match &grant {
        crate::transport::access::Grant::Device { id, .. } => Some(id.clone()),
        _ => None,
    };
    let device_cancel = match &device_id {
        Some(id) => match state.devices.cancellation(id).await {
            Some(cancel) => Some(cancel),
            None => {
                return Err(AppError::new(
                    StatusCode::UNAUTHORIZED,
                    ErrorCode::Unauthorized,
                    "device revoked",
                ));
            }
        },
        None => None,
    };
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let since = last_event_id.or(query.since).unwrap_or(0);
    let agent = match &query.agent {
        Some(key) => Some(super::agent_by_key(&state, key).await?.id),
        None => None,
    };

    // Subscribe before responding: once the client sees the response headers, every
    // later event is guaranteed to reach it.
    let live = state.bus.subscribe();
    let (tx, rx) = mpsc::channel(256);
    let follow = query.follow.unwrap_or(true);
    // Only a live, unfiltered, write-capable desktop browser host can serve requests.
    // Ordinary event subscribers (including phones and CLI watchers) do not.
    let browser_host = query.browser.unwrap_or(false)
        && follow
        && agent.is_none()
        && grant.can_serve_browser();
    let viewers = state.orchestrator.viewers().clone();
    let filter_device_id = device_id.clone();
    if query.live.unwrap_or(false) {
        let latest = match state.store().latest_event_seq().await {
            Ok(seq) => seq,
            Err(err) => {
                tracing::error!(error = %err, "cannot read latest event");
                0
            }
        };
        tokio::spawn(stream_live(
            state,
            live,
            latest,
            tx,
            device_id,
            device_cancel,
        ));
    } else {
        tokio::spawn(stream_events(
            state,
            live,
            since,
            follow,
            tx,
            device_id,
            device_cancel,
        ));
    }
    // Declare the host only after its live cursor is established. A request arriving
    // while the cursor is still being read could otherwise be skipped by a live stream.
    let viewer = browser_host.then(|| viewers.attach());
    let stream = ReceiverStream::new(rx)
        .filter(move |event| {
            agent.is_none()
                || event.kind.agent_id() == agent
                || is_revocation_for(event, filter_device_id.as_deref())
        })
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
    device_id: Option<String>,
    device_cancel: Option<CancellationToken>,
) {
    let mut last = since;
    if !replay(&state, &mut last, &tx, device_id.as_deref()).await || !follow {
        return;
    }
    stream_live(state, live, last, tx, device_id, device_cancel).await;
}

/// Forwards live events with `seq > last`, catching up from the store after lagging.
/// When the connected device is revoked, delivers `device.revoked` first and immediately
/// terminates the stream.
async fn stream_live(
    state: Arc<AppState>,
    mut live: broadcast::Receiver<Event>,
    mut last: u64,
    tx: mpsc::Sender<Event>,
    device_id: Option<String>,
    mut device_cancel: Option<CancellationToken>,
) {
    let mut revoke_deadline: Option<Pin<Box<tokio::time::Sleep>>> = None;
    loop {
        let cancel_fut = async {
            match &device_cancel {
                Some(tok) => tok.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let deadline_fut = async {
            match &mut revoke_deadline {
                Some(sleep) => sleep.as_mut().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = state.shutdown.cancelled() => return,
            _ = tx.closed() => return,
            _ = cancel_fut => {
                device_cancel = None;
                revoke_deadline = Some(Box::pin(tokio::time::sleep(REVOKE_FLUSH_GRACE)));
            }
            _ = deadline_fut => {
                let _ = replay(&state, &mut last, &tx, device_id.as_deref()).await;
                return;
            }
            received = live.recv() => match received {
                Ok(event) if event.seq > last => {
                    last = event.seq;
                    let revoked = is_revocation_for(&event, device_id.as_deref());
                    if tx.send(event).await.is_err() || revoked {
                        return;
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !replay(&state, &mut last, &tx, device_id.as_deref()).await {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

/// Sends stored events after `*last`. Returns `false` if the client went away or the
/// connected device was revoked (after delivering its `device.revoked` event).
async fn replay(
    state: &AppState,
    last: &mut u64,
    tx: &mpsc::Sender<Event>,
    device_id: Option<&str>,
) -> bool {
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
            let revoked = is_revocation_for(&event, device_id);
            if tx.send(event).await.is_err() || revoked {
                return false;
            }
        }
    }
}
