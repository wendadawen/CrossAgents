//! Dialect capabilities and extension hooks for stream-json CLI flavors.
//!
//! Keeps [`crate::claude_native`] independent of sibling stream-json driver modules:
//! sibling drivers supply their own [`StreamJsonHooks`] implementation when constructing a
//! driver via [`super::ClaudeNativeDriver::with_dialect`].

use std::path::Path;
use std::time::Duration;

use crossagents_core::CoreError;

use super::wire::{Flavor, Start};

/// Default handshake timeout for stream-json `initialize`.
pub(super) const INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// `qodercli >= 1.1.101` silently ignores `control_request` (`initialize`) in headless
/// `-p --input-format stream-json`, so probe briefly before falling back to no-control mode.
const QODER_INIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Declarative protocol & launch capabilities for a stream-json CLI [`Flavor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectCaps {
    /// Whether messages written mid-turn are read before the turn finishes.
    pub steer: bool,
    /// Whether `get_context_usage` control requests are supported.
    pub supports_context_usage: bool,
    /// Whether resuming a session replays historical messages followed by a closing `result`.
    pub replays_on_resume: bool,
    /// Handshake timeout waiting for the `initialize` control response.
    pub init_timeout: Duration,
    /// Whether a silent `initialize` timeout with a live child enters no-control mode.
    pub tolerate_silent_init: bool,
    /// Whether `set_model` accepts combined `model` + `reasoning_effort` fields.
    pub combined_set_model_effort: bool,
    /// Whether rate-limit polling uses Qoder's `get_usage_info` control subtype.
    pub qoder_usage_protocol: bool,
    /// Whether `QODER_EXPOSE_TOKEN_USAGE=1` is needed to surface token counts.
    pub expose_qoder_token_usage: bool,
    /// Whether Claude-compatible `CLAUDE_CODE_*` checkpoint/entrypoint variables apply.
    pub use_claude_checkpoint_env: bool,
}

impl Flavor {
    /// Returns the static capability matrix for this stream-json flavor.
    pub fn caps(self) -> DialectCaps {
        match self {
            Self::Claude => DialectCaps {
                steer: true,
                supports_context_usage: true,
                replays_on_resume: false,
                init_timeout: INIT_TIMEOUT,
                tolerate_silent_init: false,
                combined_set_model_effort: false,
                qoder_usage_protocol: false,
                expose_qoder_token_usage: false,
                use_claude_checkpoint_env: true,
            },
            Self::Codebuddy => DialectCaps {
                steer: false,
                supports_context_usage: false,
                replays_on_resume: true,
                init_timeout: INIT_TIMEOUT,
                tolerate_silent_init: false,
                combined_set_model_effort: false,
                qoder_usage_protocol: false,
                expose_qoder_token_usage: false,
                use_claude_checkpoint_env: true,
            },
            Self::Qoder => DialectCaps {
                steer: false,
                supports_context_usage: true,
                replays_on_resume: false,
                init_timeout: QODER_INIT_TIMEOUT,
                tolerate_silent_init: true,
                combined_set_model_effort: true,
                qoder_usage_protocol: true,
                expose_qoder_token_usage: true,
                use_claude_checkpoint_env: false,
            },
        }
    }
}

/// Dialect-specific lifecycle hooks injected by sibling stream-json drivers.
pub trait StreamJsonHooks: Send + Sync {
    /// Copies or prepares an existing session transcript before resuming or forking into `cwd`.
    fn adopt_transcript(&self, _session_id: &str, _cwd: &Path, _env: &[(String, String)]) {}

    /// Strips enclosing/empty vendor auth variables and returns env names to remove on spawn.
    fn prepare_env(&self, _env: &mut Vec<(String, String)>) -> Vec<String> {
        Vec::new()
    }

    /// Performs a manual transcript fork when `--fork-session` cannot honor our chosen `id`.
    /// Returning `Ok(Some(start))` overrides the default `Start::Fork`.
    fn fork_transcript(
        &self,
        _from: &str,
        _id: &str,
        _at: Option<&str>,
        _cwd: &Path,
        _env: &[(String, String)],
    ) -> Result<Option<Start>, CoreError> {
        Ok(None)
    }
}

/// Default no-op hooks for upstream Claude Code (`Flavor::Claude`).
pub struct ClaudeHooks;

impl StreamJsonHooks for ClaudeHooks {}
