use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crossagents_api_types::{
    AttachmentContent, AttachmentUpload, ErrorCode, QueuedReason, SendMessageRequest,
    SendMessageResponse, ToolCallDetailResponse, ToolDetailTarget, Transcript, TurnDiffResponse,
};
use crossagents_core::{
    AgentId, Attachment, AttachmentSupport, CoreError, Envelope, MessageId, MessageSource,
};
use crossagents_core::tool_lifecycle::{SessionInstanceId, ToolCallKey};
use serde::Deserialize;

use super::{ApiResult, AppError, AppState, EVENT_PAGE};
use crate::runtime::{Delivery, SteerFailure};

/// The agent's conversation folded from its stored events, brought up to date: the cached fold
/// (`AppState::folds`) plus the events after the seq it had read. The slot stays locked while
/// the guard lives, so callers read it and let it go.
async fn fold_agent(
    state: &AppState,
    agent: AgentId,
) -> Result<tokio::sync::OwnedMutexGuard<crate::runtime::transcript::FoldSlot>, AppError> {
    let mut slot = state.folds.lock(agent).await;
    // Every event committed by now has a seq up to `head`: once those are folded, the next
    // request starts after it (events are committed in seq order).
    let head = state.store().latest_event_seq().await?;
    let before = slot.fold.last_seq;
    let fresh = slot.scanned == 0;
    loop {
        let after = slot.scanned.max(slot.fold.last_seq);
        let page = match state.store().timeline_events(agent, after, EVENT_PAGE).await {
            Ok(page) => page,
            Err(err) => {
                // A fold read halfway is still whole up to its `last_seq`, but start clean.
                *slot = crate::runtime::transcript::FoldSlot::for_agent(agent);
                return Err(err.into());
            }
        };
        if page.is_empty() {
            break;
        }
        page.iter().for_each(|e| slot.fold.push(e));
    }
    slot.scanned = head.max(slot.fold.last_seq).max(slot.scanned);
    if fresh || slot.fold.last_seq != before {
        state.folds.sized(agent, slot.fold.approx_bytes());
    }
    Ok(slot)
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct TranscriptQuery {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    before: Option<u64>,
    #[serde(default)]
    slim: Option<bool>,
}

/// Rebuilds the agent's conversation from its stored events as a unified chronological timeline.
/// Supports optional progressive pagination (`limit`, `before` seq cursor) and `slim=true`
/// (omits completed turns' heavy tool payloads so clients can expand them lazily).
pub(super) async fn transcript(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(query): Query<TranscriptQuery>,
) -> ApiResult<Json<Transcript>> {
    let initial = super::agent_by_key(&state, &key).await?;
    // Fold first so `slot.scanned` defines a single consistent snapshot ceiling; then read
    // agent state and delivery consistent with the folded timeline.
    let mut last_attempt = None;
    let (slot, delivery, pending) = loop {
        let slot = fold_agent(&state, initial.id).await?;
        let current = state.store().get_agent(initial.id).await.unwrap_or_else(|_| initial.clone());
        let (delivery, pending) = state.runtime.delivery_snapshot(&current).await;
        // Admission persists the receipt before publishing the waiting message. If one
        // arrived during the fold, read that suffix before returning its queue reference.
        if pending.iter().all(|id| slot.fold.messages.contains_key(id)) {
            break (slot, delivery, pending);
        }
        if last_attempt == Some(slot.scanned) {
            return Err(CoreError::Storage("waiting message is missing its durable receipt".into()).into());
        }
        last_attempt = Some(slot.scanned);
        drop(slot);
    };
    let fold = &slot.fold;
    let last_seq = slot.scanned.max(fold.last_seq);
    let slim = query.slim.unwrap_or(false);
    let paginated = query.limit.is_some() || query.before.is_some() || slim;
    let (mut entries, total_entries, has_more) = if paginated {
        let (entries, total, more) = fold.page(query.limit, query.before, slim);
        (entries, Some(total), Some(more))
    } else {
        (fold.entries.clone(), None, None)
    };
    let active_turn = fold.active_outside_page(&entries);
    let messages = fold.page_messages(&entries, &pending, active_turn.as_ref());
    let early_steer_reads = fold.early_steer_reads();
    let usage = fold.usage.clone();
    drop(slot);
    // Round numbers come from the store, not from the `run.created` snapshot the fold kept.
    let places = state.store().round_index().await?;
    crate::runtime::transcript::apply_round_places(&mut entries, &places);
    let agent = state
        .store()
        .get_agent(initial.id)
        .await
        .unwrap_or(initial);
    let driver_kind = state.runtime.driver_kind(&agent).await;
    // Read the session's immutable group ownership rather than searching historical leads.
    let work_id = state.store().team_work(agent.id).await?;
    let work = match work_id {
        Some(id) => Some(state.store().get_work(id).await?),
        None => None,
    };
    let mut team = Vec::new();
    if let Some(work) = &work {
        for member in std::iter::once(work.lead).chain(work.team.iter().copied()) {
            if member != agent.id && !team.contains(&member)
                && state.store().team_work(member).await.ok().flatten() == Some(work.id) {
                team.push(member);
            }
        }
    }
    let leads_group = work.as_ref().is_some_and(|work| work.lead == agent.id);
    // The conversation's spend includes its teammates': nothing is spent out of sight.
    // Skip scanning recruits on `slim=true` progressive requests to keep latency minimal.
    let conversation_cost_usd = if slim || !leads_group {
        usage.as_ref().and_then(|u| u.cost_usd)
    } else {
        let mut costs = vec![usage.as_ref().and_then(|u| u.cost_usd)];
        for member in &team {
            let member = fold_agent(&state, *member).await?;
            costs.push(member.fold.usage.as_ref().and_then(|u| u.cost_usd));
        }
        costs
            .iter()
            .any(Option::is_some)
            .then(|| costs.iter().flatten().sum())
    };
    let capabilities = state.runtime.capabilities(&agent).await;
    Ok(Json(Transcript {
        agent,
        driver: driver_kind,
        capabilities,
        delivery,
        entries,
        messages,
        pending,
        active_turn,
        early_steer_reads,
        usage,
        conversation_cost_usd,
        work_id,
        team,
        last_seq,
        total_entries,
        has_more,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ToolDetailKind {
    Key,
    Legacy,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ToolDetailQuery {
    target: ToolDetailKind,
    session_instance_id: Option<SessionInstanceId>,
}

/// Full output & structured detail of a single tool call (lazy load for `slim=true` transcripts).
pub(super) async fn tool_call_detail(
    State(state): State<Arc<AppState>>,
    Path((key, message_id, tool_call_id)): Path<(String, String, String)>,
    Query(query): Query<ToolDetailQuery>,
) -> ApiResult<Json<ToolCallDetailResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    let message_id: MessageId = message_id
        .parse()
        .map_err(|_| AppError::bad_request(format!("invalid message id: {message_id}")))?;
    let target = match (query.target, query.session_instance_id) {
        (ToolDetailKind::Key, Some(session_instance_id)) => ToolDetailTarget::Key {
            key: ToolCallKey {
                agent_id: agent.id,
                message_id,
                session_instance_id,
                vendor_call_id: tool_call_id,
            },
        },
        (ToolDetailKind::Legacy, None) => ToolDetailTarget::Legacy {
            agent_id: agent.id,
            message_id,
            tool_call_id,
        },
        _ => return Err(AppError::bad_request("invalid tool detail target")),
    };
    let slot = fold_agent(&state, agent.id).await?;
    let detail = slot
        .fold
        .tool_call(&target)
        .ok_or_else(|| {
            AppError::new(
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                format!(
                    "tool call target not found in turn {message_id} of {}",
                    agent.name
                ),
            )
        })?;
    Ok(Json(detail))
}

/// What one turn changed, as a unified diff.
pub(super) async fn turn_diff(
    State(state): State<Arc<AppState>>,
    Path((key, message_id)): Path<(String, String)>,
) -> ApiResult<Json<TurnDiffResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    let message_id: MessageId = message_id
        .parse()
        .map_err(|_| AppError::bad_request(format!("invalid message id: {message_id}")))?;
    let slot = fold_agent(&state, agent.id).await?;
    let fold = &slot.fold;
    let not_found = || {
        AppError::new(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            format!("turn {message_id} of {} changed nothing", agent.name),
        )
    };
    let stat = fold
        .turns()
        .find(|t| t.message_id == message_id)
        .and_then(|t| t.diff.clone())
        .ok_or_else(not_found)?;
    let diff = fold.diffs.get(&message_id).cloned().ok_or_else(not_found)?;
    Ok(Json(TurnDiffResponse {
        message_id,
        diff,
        stat,
    }))
}

/// Takes back a message that is still waiting for its turn.
pub(super) async fn withdraw_message(
    State(state): State<Arc<AppState>>,
    Path((key, message_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let message_id: MessageId = message_id
        .parse()
        .map_err(|_| AppError::bad_request("invalid message id"))?;
    let agent = super::agent_by_key(&state, &key).await?;
    state.runtime.withdraw(agent.id, message_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn send_message(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<SendMessageRequest>,
) -> ApiResult<(StatusCode, Json<SendMessageResponse>)> {
    let uploads = req.attachments.unwrap_or_default();
    if req.text.trim().is_empty() && uploads.is_empty() {
        return Err(
            AppError::bad_request("text must not be empty").with_reason(QueuedReason::Empty)
        );
    }
    // Archived and refused files are said with their reason, before the message is made.
    let stored = super::agent_by_key(&state, &key).await?;
    state.runtime.check_session_entry(stored.id).await?;
    if stored.archived_at.is_some() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
            format!(
                "{} is archived; its conversation has to be restored before it gets messages",
                stored.name
            ),
        )
        .with_reason(QueuedReason::Archived));
    }
    let attachments = store_uploads(&state, &stored, uploads).await?;
    let mut envelope = Envelope {
        attachments,
        ..Envelope::new(MessageSource::Human, req.text)
    };
    let client_message_id = req.client_message_id;
    // Reuse the client-generated id as `message_id` so optimistic outbox rows reconcile
    // immediately on SSE arrival (even before HTTP response or after `outcome_unknown`).
    if let Some(cid) = client_message_id {
        envelope.id = cid;
    }
    let delivery = if req.now == Some(true) {
        state
            .runtime
            .send_now_envelope_from(stored.id, envelope, client_message_id)
            .await
            .map_err(AppError::from)?
    } else if req.steer == Some(true) {
        match state
            .runtime
            .steer_envelope_from(stored.id, envelope, client_message_id)
            .await
        {
            Ok(delivery) => delivery,
            Err(SteerFailure::Refused {
                reason,
                error: why,
            }) => {
                return Err(
                    AppError::new(StatusCode::BAD_GATEWAY, ErrorCode::AgentError, why)
                        .with_reason(reason),
                );
            }
            // The write timed out: it may or may not have arrived. The GUI shows this code
            // as "不确定发没发出去，先别重发".
            Err(SteerFailure::Unknown { error: why, .. }) => {
                return Err(AppError::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    ErrorCode::OutcomeUnknown,
                    why,
                ));
            }
            Err(SteerFailure::Error(err)) => return Err(err.into()),
        }
    } else {
        state
            .runtime
            .send_envelope_from(stored.id, envelope, client_message_id)
            .await
            .map_err(AppError::from)?
    };
    Ok((StatusCode::ACCEPTED, Json(message_response(delivery))))
}

/// The reply for a delivered message, saying why it waits when it does.
fn message_response(delivery: Delivery) -> SendMessageResponse {
    SendMessageResponse {
        message_id: delivery.message_id,
        queued: delivery.queued,
        steered: delivery.steered,
        queued_reason: delivery.queued_reason,
    }
}

/// `POST /v1/agents/{key}/messages/{id}/send-now`: moves a waiting message to the front of
/// the line and interrupts the running turn, keeping its id. A message that already started,
/// or one nobody knows, is a conflict and leaves the queue as it was.
pub(super) async fn send_now_message(
    State(state): State<Arc<AppState>>,
    Path((key, message_id)): Path<(String, String)>,
) -> ApiResult<(StatusCode, Json<SendMessageResponse>)> {
    let message_id: MessageId = message_id
        .parse()
        .map_err(|_| AppError::bad_request("invalid message id"))?;
    let stored = super::agent_by_key(&state, &key).await?;
    if stored.archived_at.is_some() {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
            format!("{} is archived", stored.name),
        )
        .with_reason(QueuedReason::Archived));
    }
    let delivery = state
        .runtime
        .promote(stored.id, message_id)
        .await
        .map_err(|err| match err {
            CoreError::Conflict(why) => {
                AppError::new(StatusCode::CONFLICT, ErrorCode::Conflict, why)
                    .with_reason(QueuedReason::AlreadyStarted)
            }
            other => other.into(),
        })?;
    Ok((StatusCode::ACCEPTED, Json(message_response(delivery))))
}

/// Checks `uploads` against what the agent takes and stores them for it; nothing to do
/// without uploads.
pub(super) async fn store_uploads(
    state: &AppState,
    agent: &crossagents_core::Agent,
    uploads: Vec<AttachmentUpload>,
) -> ApiResult<Vec<Attachment>> {
    if uploads.is_empty() {
        return Ok(Vec::new());
    }
    // Refuse a kind the agent does not take, before storing anything; an
    // ACP agent declares its kinds when its session starts.
    let support = state
        .runtime
        .attachment_support(agent)
        .await?
        .unwrap_or(AttachmentSupport::TEXT_ONLY);
    let driver = state
        .runtime
        .plugins()
        .driver(&agent.plugin, agent.driver.as_deref())
        .map(|resolved| resolved.driver.kind().as_str())
        .unwrap_or("unknown");
    crate::workspace::attachments::check_support(&uploads, support, &agent.name, driver).map_err(
        |refused| AppError::bad_request(refused.0).with_reason(QueuedReason::AttachmentRefused),
    )?;
    let home = state.home.clone();
    let agent_id = agent.id;
    tokio::task::spawn_blocking(move || crate::workspace::attachments::store(&home, agent_id, uploads))
        .await
        .map_err(|e| AppError::from(CoreError::Agent(format!("attachment store failed: {e}"))))?
        .map_err(|refused| {
            AppError::bad_request(refused.0).with_reason(QueuedReason::AttachmentRefused)
        })
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct ChunkQuery {
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    limit: Option<u64>,
}

/// One file sent to the agent, for clients to show (supports optional `?offset=&limit=` chunks).
pub(super) async fn get_attachment(
    State(state): State<Arc<AppState>>,
    Path((key, id)): Path<(String, String)>,
    Query(chunk): Query<ChunkQuery>,
) -> ApiResult<Json<AttachmentContent>> {
    let agent = super::agent_by_key(&state, &key).await?;
    let home = state.home.clone();
    let id_for_task = id.clone();
    let content = tokio::task::spawn_blocking(move || {
        crate::workspace::attachments::read_range(&home, agent.id, &id_for_task, chunk.offset, chunk.limit)
    })
    .await
    .map_err(|e| AppError::from(CoreError::Agent(format!("attachment read failed: {e}"))))?;
    content.map(Json).ok_or_else(|| {
        CoreError::NotFound {
            kind: "attachment",
            id,
        }
        .into()
    })
}
