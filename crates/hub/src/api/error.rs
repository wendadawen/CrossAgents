use std::sync::Arc;

use axum::Json;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use crossagents_api_types::{ApiError, ErrorCode, QueuedReason};
use crossagents_core::{AgentKey, CoreError};
use crossagents_orchestrator::{FileError, GitError};

use super::AppState;

pub struct AppError(StatusCode, ApiError);

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1.error.message)
    }
}

impl AppError {
    pub(super) fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self(status, ApiError::new(code, message))
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::BadRequest, message)
    }

    pub(crate) fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, ErrorCode::Forbidden, message)
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal, message)
    }

    /// The same error, saying why a message was refused.
    pub(super) fn with_reason(self, reason: QueuedReason) -> Self {
        Self(self.0, self.1.with_reason(reason))
    }
}

impl From<CoreError> for AppError {
    fn from(err: CoreError) -> Self {
        let (status, code) = match &err {
            CoreError::NotFound { .. } => (StatusCode::NOT_FOUND, ErrorCode::NotFound),
            CoreError::Conflict(_) | CoreError::ConflictFiles { .. } | CoreError::Busy(_) => {
                (StatusCode::CONFLICT, ErrorCode::Conflict)
            }
            CoreError::InvalidName(_)
            | CoreError::InvalidTransition { .. }
            | CoreError::Unsupported(_) => (StatusCode::BAD_REQUEST, ErrorCode::BadRequest),
            CoreError::Agent(_) => (StatusCode::BAD_GATEWAY, ErrorCode::AgentError),
            CoreError::OutcomeUnknown(_) => {
                (StatusCode::GATEWAY_TIMEOUT, ErrorCode::OutcomeUnknown)
            }
            CoreError::Storage(_) => {
                tracing::error!(error = %err, "storage error");
                (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal)
            }
        };
        let mut body = ApiError::new(code, err.to_string());
        // What is in the way, for a client that lists it (a run's checkout with changes).
        if let CoreError::ConflictFiles { files, .. } = &err {
            body.error.files = Some(files.clone());
        }
        Self(status, body)
    }
}

impl From<FileError> for AppError {
    fn from(err: FileError) -> Self {
        let (status, code) = match &err {
            // A path that leads out of the workspace is refused, not looked for.
            FileError::Outside(_) => (StatusCode::FORBIDDEN, ErrorCode::Forbidden),
            FileError::NotFound(_) => (StatusCode::NOT_FOUND, ErrorCode::NotFound),
            FileError::BadRequest(_) => (StatusCode::BAD_REQUEST, ErrorCode::BadRequest),
            FileError::Failed(_) => {
                tracing::error!(error = %err, "cannot read a workspace file");
                (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal)
            }
        };
        Self::new(status, code, err.to_string())
    }
}

impl From<GitError> for AppError {
    fn from(err: GitError) -> Self {
        let (status, code) = match &err {
            // A directory the hub does not know is refused, not read.
            GitError::Outside(_) => (StatusCode::FORBIDDEN, ErrorCode::Forbidden),
            GitError::NotFound(_) => (StatusCode::NOT_FOUND, ErrorCode::NotFound),
            GitError::Conflict(_) => (StatusCode::CONFLICT, ErrorCode::Conflict),
            GitError::BadRequest(_) => (StatusCode::BAD_REQUEST, ErrorCode::BadRequest),
            GitError::Failed(_) => {
                tracing::error!(error = %err, "cannot read the git view");
                (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal)
            }
        };
        Self::new(status, code, err.to_string())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

pub(crate) type ApiResult<T> = Result<T, AppError>;

pub(super) async fn require_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut request: Request,
    next: Next,
) -> Response {
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let grant = match presented {
        Some(token) => grant_of(&state, token, &headers).await,
        None => None,
    };
    let Some(grant) = grant else {
        return AppError::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthorized,
            "missing or invalid bearer token",
        )
        .into_response();
    };
    // The policy point: the route's level against the grant's.
    let pattern = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| request.uri().path().to_owned());
    if let crate::transport::access::Grant::Device { name, level, .. } = &grant {
        if crate::transport::access::required(request.method(), &pattern) == crate::transport::access::Level::Admin {
            tracing::info!(device = %name, ?level, method = %request.method(), route = %pattern, "device request");
        } else {
            tracing::debug!(device = %name, ?level, method = %request.method(), route = %pattern, "device request");
        }
    }
    let device_cancel = if let crate::transport::access::Grant::Device { id, .. } = &grant {
        // A revoke between authentication and this lookup must refuse this request too.
        match state.devices.cancellation(id).await {
            Some(cancel) => Some(cancel),
            None => {
                return AppError::new(
                    StatusCode::UNAUTHORIZED,
                    ErrorCode::Unauthorized,
                    "device revoked",
                )
                .into_response();
            }
        }
    } else {
        None
    };
    let streaming = pattern == "/v1/events" || pattern == "/v1/terminals/{id}/output";
    match crate::transport::access::refusal(&grant, request.method(), &pattern) {
        None => {
            // Handlers that act as the caller read who it is from here, never from the body.
            request.extensions_mut().insert(grant);
            let response = next.run(request).await;
            if streaming && let Some(cancel) = device_cancel {
                let (parts, body) = response.into_parts();
                let stream = futures::StreamExt::take_until(
                    body.into_data_stream(),
                    cancel.cancelled_owned(),
                );
                Response::from_parts(parts, axum::body::Body::from_stream(stream))
            } else {
                response
            }
        }
        Some(why) => {
            AppError::new(StatusCode::FORBIDDEN, ErrorCode::Forbidden, why).into_response()
        }
    }
}

/// What a presented token may do: the hub's token everything, the read-only token read,
/// an agent's session token nothing here.
/// A device token's request may report the device's system (`x-crossagents-client-os`).
async fn grant_of(
    state: &AppState,
    token: &str,
    headers: &HeaderMap,
) -> Option<crate::transport::access::Grant> {
    use crate::transport::access::{Grant, Level};
    if constant_time_eq(token.as_bytes(), state.token.as_bytes()) {
        Some(Grant::Level(Level::Admin))
    } else if constant_time_eq(token.as_bytes(), state.read_token.as_bytes()) {
        Some(Grant::Level(Level::Read))
    } else if state.tokens.agent(token).await.is_some() {
        Some(Grant::Agent)
    } else if token.starts_with("cad_") {
        match state
            .devices
            .authenticate_reporting(state.store().as_ref(), token, reported_os(headers))
            .await
        {
            Ok(Some((d, _))) => Some(Grant::Device {
                id: d.id,
                name: d.name,
                kind: d.kind,
                level: d.level,
            }),
            Ok(None) => None,
            Err(error) => {
                tracing::error!(%error, "device authentication failed");
                None
            }
        }
    } else {
        None
    }
}

/// The system a client reported in `x-crossagents-client-os`; empty or missing is none.
fn reported_os(headers: &HeaderMap) -> Option<crossagents_core::DeviceOs> {
    headers
        .get(crossagents_core::DeviceOs::HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(crossagents_core::DeviceOs::parse_reported)
}

/// Resolves the agent behind a per-session token and passes it on as an extension.
pub(super) async fn require_agent_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut request: Request,
    next: Next,
) -> Response {
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let agent = match presented {
        Some(token) => match state.tokens.agent(token).await {
            Some(id) => state.store().get_agent(&AgentKey::Id(id)).await.ok(),
            None => None,
        },
        None => None,
    };
    // A node credential is valid, but no existing HTTP channel is its node channel.
    if agent.is_none()
        && let Some(token) = presented
        && let Some(crate::transport::access::Grant::Device {
            kind: crossagents_core::DeviceKind::Node,
            ..
        }) = grant_of(&state, token, &headers).await
    {
        return AppError::new(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "node tokens only use the node channel (B1)",
        )
        .into_response();
    }
    match agent {
        Some(agent) => {
            request.extensions_mut().insert(agent);
            next.run(request).await
        }
        None => AppError::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthorized,
            "missing or invalid agent token",
        )
        .into_response(),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
