//! Web Push routes: the VAPID public key, the device's subscription, and a test push.
use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use crossagents_api_types::{
    SubscribeRequest, SubscribeResponse, TestPushRequest, TestPushResponse, UnsubscribeRequest,
    VapidKeyResponse,
};

use super::{ApiResult, AppError, AppState};
use crate::transport::access::Grant;

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/push/vapid-key", get(vapid_key))
        .route(
            "/v1/push/subscriptions",
            post(subscribe).delete(unsubscribe),
        )
        .route("/v1/push/test", post(send_test))
}

async fn vapid_key(State(state): State<Arc<AppState>>) -> Json<VapidKeyResponse> {
    Json(VapidKeyResponse {
        public_key: state.web_push.public_key().to_owned(),
    })
}

async fn subscribe(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Grant>,
    Json(req): Json<SubscribeRequest>,
) -> ApiResult<Json<SubscribeResponse>> {
    let device_id = match grant {
        Grant::Device { id, .. } => Some(id),
        _ => None,
    };
    let count = state
        .web_push
        .subscribe(device_id, req.endpoint, req.p256dh, req.auth)
        .await
        .map_err(AppError::bad_request)?;
    Ok(Json(SubscribeResponse { ok: true, count }))
}

async fn unsubscribe(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UnsubscribeRequest>,
) -> Json<SubscribeResponse> {
    let count = state.web_push.unsubscribe(&req.endpoint).await;
    Json(SubscribeResponse { ok: true, count })
}

async fn send_test(
    State(state): State<Arc<AppState>>,
    body: Option<Json<TestPushRequest>>,
) -> ApiResult<Json<TestPushResponse>> {
    let endpoint = body.and_then(|Json(b)| b.endpoint);
    let (sent, failed) = state
        .web_push
        .send_test(endpoint.as_deref())
        .await
        .map_err(AppError::bad_request)?;
    Ok(Json(TestPushResponse { sent, failed }))
}
