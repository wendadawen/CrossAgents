use crossagents_core::{CoreError, PermissionPolicy, SessionEventKind};
use serde_json::Value;

use super::{AcpSession, bypass_mode, emit};
use crate::acp::ImageTurnOptions;
use crate::acp::wire::{
    NewSessionResponse, ResumeSessionResponse, SetSessionConfigOptionRequest,
    SetSessionModeRequest, find_select_option, is_effort_option, method, split_effort_suffix,
};
use crate::jsonrpc::RpcError;

impl AcpSession {
    pub(super) async fn configure_image_turn(
        &self,
        session: &NewSessionResponse,
        image: &ImageTurnOptions,
        applied_effort: Option<&str>,
    ) -> Result<(), CoreError> {
        let configure = async {
            if let Some(mode_id) = image.mode
                && session
                    .modes
                    .as_ref()
                    .is_none_or(|modes| modes.current_mode_id != mode_id)
            {
                self.peer
                    .request::<_, Value>(
                        method::SESSION_SET_MODE,
                        SetSessionModeRequest {
                            session_id: self.protocol_session_id.clone(),
                            mode_id: mode_id.into(),
                        },
                    )
                    .await?;
            }
            if let Some(effort) = image.effort.as_deref() {
                let options = session.config_options.as_deref().unwrap_or_default();
                self.set_effort(options, effort, applied_effort).await?;
            }
            Ok::<_, RpcError>(())
        };
        configure
            .await
            .map_err(|err| CoreError::Agent(err.to_string()))
    }

    /// Selects `effort` on the session's effort option, unless it is already current or
    /// `applied` (the value an earlier step selected from the stale `options`). Returns the
    /// value the option holds afterwards; `None` when the agent offers no such option or
    /// value.
    async fn set_effort(
        &self,
        options: &[Value],
        effort: &str,
        applied: Option<&str>,
    ) -> Result<Option<String>, RpcError> {
        let Some(option) = find_select_option(options, is_effort_option) else {
            return Ok(None);
        };
        let Some(value) = option.resolve(effort) else {
            return Ok(None);
        };
        if value.value != option.current && applied != Some(value.value.as_str()) {
            self.peer
                .request::<_, Value>(
                    method::SESSION_SET_CONFIG_OPTION,
                    SetSessionConfigOptionRequest {
                        session_id: self.protocol_session_id.clone(),
                        config_id: option.id.clone(),
                        value: value.value.clone(),
                    },
                )
                .await?;
        }
        Ok(Some(value.value.clone()))
    }

    /// Applies the permission mode and model. Returns the effort value selected along the
    /// way (from a combined model slug), so a later step does not send it again.
    pub(super) async fn configure(
        &self,
        session: &NewSessionResponse,
        permission: PermissionPolicy,
        model: Option<&str>,
    ) -> Option<String> {
        let warn = |message: String| emit(&self.events, SessionEventKind::Warning { message });

        if permission == PermissionPolicy::Bypass
            && let Some(modes) = &session.modes
        {
            match bypass_mode(&modes.available_modes) {
                Some(mode) if mode.id == modes.current_mode_id => {}
                Some(mode) => {
                    let request = SetSessionModeRequest {
                        session_id: self.protocol_session_id.clone(),
                        mode_id: mode.id.clone(),
                    };
                    if let Err(err) = self
                        .peer
                        .request::<_, Value>(method::SESSION_SET_MODE, request)
                        .await
                    {
                        warn(format!("cannot switch to mode {}: {err}", mode.id));
                    }
                }
                None if !modes.available_modes.is_empty() => warn(format!(
                    "no unrestricted mode among {}; staying in {:?}, so the agent may be \
                     sandboxed or ask for approvals",
                    modes
                        .available_modes
                        .iter()
                        .map(|m| m.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    modes.current_mode_id
                )),
                None => {}
            }
        }

        let wanted = model?;
        let options = session.config_options.as_deref().unwrap_or_default();
        let Some(option) =
            find_select_option(options, |id, cat| cat == Some("model") || id == "model")
        else {
            warn(format!(
                "agent offers no model option; relying on its default instead of {wanted:?}"
            ));
            return None;
        };
        let Some(value) = option.resolve(wanted) else {
            let available: Vec<_> = option.values.iter().map(|v| v.value.as_str()).collect();
            warn(format!(
                "model {wanted:?} not offered (available: {})",
                available.join(", ")
            ));
            return None;
        };
        if value.value != option.current {
            let request = SetSessionConfigOptionRequest {
                session_id: self.protocol_session_id.clone(),
                config_id: option.id.clone(),
                value: value.value.clone(),
            };
            if let Err(err) = self
                .peer
                .request::<_, Value>(method::SESSION_SET_CONFIG_OPTION, request)
                .await
            {
                warn(format!("cannot select model {}: {err}", value.value));
            }
        }
        // When a combined slug (`gemini-4-neon-medium`) resolved to a base ACP model
        // (`gemini-4-neon`), also forward the stripped effort suffix if ACP exposes an effort
        // / thought_level config option.
        if let Some((_, effort)) = split_effort_suffix(wanted)
            && !value.value.eq_ignore_ascii_case(wanted)
        {
            return match self.set_effort(options, effort, None).await {
                Ok(applied) => applied,
                Err(err) => {
                    warn(format!("cannot select effort {effort}: {err}"));
                    None
                }
            };
        }
        None
    }

    pub(super) async fn select_model(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), CoreError> {
        if !self.reloadable {
            return Err(CoreError::Unsupported(
                "set_model is not supported by this ACP driver".into(),
            ));
        }
        let _turn = self
            .turn
            .try_lock()
            .map_err(|_| CoreError::Busy("a turn is running".into()))?;
        let mut options = self.model_options.lock().await;
        let Some(model) = model else {
            return Ok(());
        };
        let option = find_select_option(&options, |id, category| {
            category == Some("model") || id == "model"
        })
        .ok_or_else(|| CoreError::Agent("this ACP agent offers no model selector".into()))?;
        let value = option
            .resolve(model)
            .ok_or_else(|| CoreError::Agent(format!("ACP model {model:?} is not offered")))?;
        if value.value != option.current {
            let response: ResumeSessionResponse = self
                .peer
                .request(
                    method::SESSION_SET_CONFIG_OPTION,
                    SetSessionConfigOptionRequest {
                        session_id: self.protocol_session_id.clone(),
                        config_id: option.id.clone(),
                        value: value.value.clone(),
                    },
                )
                .await
                .map_err(|err| CoreError::Agent(err.to_string()))?;
            let updated = response.config_options.ok_or_else(|| {
                CoreError::Agent("ACP model selection did not return updated config options".into())
            })?;
            let current = find_select_option(&updated, |id, _| id == option.id)
                .ok_or_else(|| CoreError::Agent("ACP model selector disappeared".into()))?;
            if current.current != value.value {
                return Err(CoreError::Agent(format!(
                    "ACP selected model {:?} instead of {:?}",
                    current.current, value.value
                )));
            }
            *options = updated;
        }
        if let Some(effort) = effort {
            self.set_effort(&options, effort, None)
                .await
                .map_err(|err| CoreError::Agent(err.to_string()))?;
        }
        Ok(())
    }
}
