use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::Utc;
use crossagents_api_types::ErrorCode;
use crossagents_core::{CoreError, EventKind};

use super::{ApiResult, AppError, AppState, effective_hub_name};

pub(super) async fn list_devices(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<crossagents_api_types::ListDevicesResponse>> {
    Ok(Json(crossagents_api_types::ListDevicesResponse {
        devices: state.store().list_devices().await?,
    }))
}

pub(super) async fn create_device(
    State(state): State<Arc<AppState>>,
    Json(req): Json<crossagents_api_types::CreateDeviceRequest>,
) -> ApiResult<Json<crossagents_api_types::CreateDeviceResponse>> {
    Ok(Json(
        issue_device(&state, &req.name, req.level.unwrap_or_default(), req.os).await?,
    ))
}

/// Records a new device and returns its token (shown only here). `POST /v1/devices` and a
/// redeemed pairing code (`crate::transport::link`) both issue through this.
pub(crate) async fn issue_device(
    state: &AppState,
    name: &str,
    level: crossagents_core::DeviceLevel,
    os: Option<crossagents_core::DeviceOs>,
) -> ApiResult<crossagents_api_types::CreateDeviceResponse> {
    let name = name.trim();
    if !(1..=64).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::BadRequest,
            "device name must contain 1–64 characters",
        ));
    }
    let device = crossagents_core::Device {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.to_owned(),
        level,
        created_at: Utc::now(),
        last_seen_at: None,
        os,
    };
    let token = format!(
        "cad_{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    state
        .store()
        .insert_device(&device, &crate::transport::devices::hash(&token))
        .await?;
    tracing::info!(device = %device.name, level = ?device.level, "device created");
    if let Err(error) = state
        .bus
        .publish(EventKind::DeviceCreated {
            device: device.clone(),
        })
        .await
    {
        tracing::error!(device = %device.name, %error, "failed to publish device created event");
    }
    Ok(crossagents_api_types::CreateDeviceResponse { device, token })
}

#[async_trait::async_trait]
impl crate::transport::link::LinkAccess for AppState {
    async fn authenticate_device(&self, token: &str) -> Result<bool, String> {
        self.devices
            .authenticate(self.bus.store().as_ref(), token)
            .await
            .map(|found| found.is_some())
            .map_err(|err| err.to_string())
    }

    async fn take_invite(&self, secret: &str) -> Option<crossagents_core::DeviceLevel> {
        self.link.take(secret).await
    }

    async fn issue_device(
        &self,
        name: &str,
        level: crossagents_core::DeviceLevel,
        os: Option<crossagents_core::DeviceOs>,
    ) -> Result<crossagents_api_types::CreateDeviceResponse, String> {
        issue_device(self, name, level, os)
            .await
            .map_err(|err| err.to_string())
    }
}

/// Where the hub listens: the entrance pipes streams there.
pub(super) fn hub_addr(state: &AppState) -> ApiResult<std::net::SocketAddr> {
    state
        .url
        .trim_start_matches("http://")
        .parse()
        .map_err(|_| {
            AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "the hub's own address is unknown",
            )
        })
}

pub(super) async fn link_status(
    State(state): State<Arc<AppState>>,
) -> Json<crossagents_api_types::LinkStatus> {
    Json(state.link.status().await)
}

pub(super) async fn set_link(
    State(state): State<Arc<AppState>>,
    Json(req): Json<crossagents_api_types::SetLinkRequest>,
) -> ApiResult<Json<crossagents_api_types::LinkStatus>> {
    let addr = hub_addr(&state)?;
    let status = state
        .link
        .set(&state, addr, req.enabled, req.relay)
        .await
        .map_err(|err| {
            AppError::new(
                StatusCode::BAD_REQUEST,
                ErrorCode::BadRequest,
                format!("{err:#}"),
            )
        })?;
    tracing::info!(enabled = req.enabled, "link: entrance switched");
    Ok(Json(status))
}

pub(super) async fn create_link_invite(
    State(state): State<Arc<AppState>>,
    body: Option<Json<crossagents_api_types::CreateLinkInviteRequest>>,
) -> ApiResult<Json<crossagents_api_types::LinkInvite>> {
    let level = body
        .and_then(|Json(req)| req.level)
        .unwrap_or(crossagents_core::DeviceLevel::Write);
    let hub_name = effective_hub_name(state.home.clone()).await;
    let invite = state
        .link
        .invite(hub_name, level)
        .await
        .map_err(|err| {
            AppError::new(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                format!("{err:#}"),
            )
        })?;
    tracing::info!(expires = %invite.expires_at, level = ?level, "link: pairing code made");
    Ok(Json(invite))
}

pub(super) async fn set_device_level(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<crossagents_api_types::SetDeviceLevelRequest>,
) -> ApiResult<Json<crossagents_core::Device>> {
    let device = state
        .devices
        .set_level(state.store().as_ref(), &id, req.level)
        .await?;
    if req.level < crossagents_core::DeviceLevel::Admin {
        let terminals = state.terminals.clone();
        let device_id = id.clone();
        tokio::task::spawn_blocking(move || terminals.close_device(&device_id))
            .await
            .map_err(|e| CoreError::Agent(format!("terminal task failed: {e}")))?;
    }
    tracing::info!(
        device = %device.name,
        level = ?device.level,
        "device level updated"
    );
    if let Err(error) = state
        .bus
        .publish(EventKind::DeviceUpdated {
            device: device.clone(),
        })
        .await
    {
        tracing::error!(device = %device.name, %error, "failed to publish device updated event");
    }
    Ok(Json(device))
}

pub(super) async fn rename_self_device(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<crate::transport::access::Grant>,
    Json(req): Json<crossagents_api_types::RenameDeviceRequest>,
) -> ApiResult<Json<crossagents_core::Device>> {
    let crate::transport::access::Grant::Device { id, .. } = grant else {
        return Err(AppError::forbidden("只有已配对客户端凭据可以同步自身名称"));
    };
    let trimmed = req.name.trim();
    if trimmed.is_empty() {
        return Err(AppError::bad_request("设备名称不能为空"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AppError::bad_request("设备名称不能包含控制字符"));
    }
    let name: String = trimmed.chars().take(64).collect();
    let device = state
        .devices
        .rename(state.store().as_ref(), &id, &name)
        .await?;
    tracing::info!(
        device = %device.name,
        id = %device.id,
        "client self-renamed"
    );
    if let Err(error) = state
        .bus
        .publish(EventKind::DeviceUpdated {
            device: device.clone(),
        })
        .await
    {
        tracing::error!(device = %device.name, %error, "failed to publish device updated event");
    }
    Ok(Json(device))
}

pub(super) async fn revoke_device(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<crate::transport::access::Grant>,
    Path(id): Path<String>,
) -> ApiResult<Json<crossagents_core::Device>> {
    if let crate::transport::access::Grant::Device { id: caller_id, .. } = &grant
        && caller_id == &id
    {
        return Err(CoreError::Conflict("不能吊销当前正在使用的设备".into()).into());
    }
    let device = state.devices.revoke(state.store().as_ref(), &id).await?;
    tracing::info!(device = %device.name, level = ?device.level, "device revoked");
    if let Err(error) = state
        .bus
        .publish(EventKind::DeviceRevoked {
            device: device.clone(),
        })
        .await
    {
        tracing::error!(device = %device.name, %error, "failed to publish device revoked event");
    }
    let terminals = state.terminals.clone();
    let close_id = id.clone();
    tokio::task::spawn_blocking(move || terminals.close_device(&close_id))
        .await
        .map_err(|e| CoreError::Agent(format!("terminal task failed: {e}")))?;
    Ok(Json(device))
}
