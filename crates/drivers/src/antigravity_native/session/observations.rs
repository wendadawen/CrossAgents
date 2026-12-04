use crossagents_core::driver::{DriverKind, DriverToolEvent, DriverToolIdentity, DriverTurnRef};
use crossagents_core::tool_lifecycle::{
    FailureEvidence, RefusalEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome, UnknownEvidence,
};

use crossagents_core::{OutputStream, SessionEventKind, ToolDetail};

use super::AntigravitySession;
use super::wire::{self, Step};
use crate::antigravity_native::usage::{tool_detail, tool_kind, tool_title};

impl AntigravitySession {
    /// One answer fragment, or `None` for steps that say nothing.
    pub(super) fn on_step(&self, step: &Step) {
        let expected = crate::lock_unpoisoned(&self.conversation).clone();
        if let Some(id) = &step.conversation_id {
            self.remember(id);
        }
        if let Some(usage) = step.usage
            && let Some((used, tokens)) = crate::lock_unpoisoned(&self.usage).on_step(usage)
        {
            self.emit(SessionEventKind::Usage {
                used,
                // agy never says its window.
                size: 0,
                cost_usd: None,
                tokens: Some(tokens),
            });
        }
        if step.is_answer() {
            if let Some(delta) = step.text_delta.as_deref().filter(|d| !d.is_empty()) {
                self.emit(SessionEventKind::Output {
                    stream: OutputStream::Text,
                    text: delta.to_owned(),
                });
            }
            return;
        }
        if !step.is_tool() {
            return;
        }
        let session_id = step.conversation_id.clone().or_else(|| expected.clone());
        let identity = DriverToolIdentity {
            session_id,
            turn: if step
                .conversation_id
                .as_ref()
                .zip(expected.as_ref())
                .is_none_or(|(reported, expected)| reported == expected)
            {
                DriverTurnRef::SerialPrompt
            } else {
                DriverTurnRef::Unknown
            },
            request_id: None,
            call_id: step.step_index.map(|index| index.to_string()),
        };
        let info = step.tool_info.as_ref();
        let name = step
            .tool_name
            .clone()
            .or_else(|| info.and_then(|i| i.name.clone()))
            .unwrap_or_else(|| "tool".to_owned());
        let kind = tool_kind(&name);
        let title = tool_title(&name, info);
        let detail = tool_detail(&name, step);
        let driver = DriverKind::AntigravityNative;
        let exit_code = (name == "run_command")
            .then(|| info.and_then(|info| info.exit_code))
            .flatten();
        let lifecycle = if step.running() {
            ToolLifecycle::Running
        } else {
            let outcome = if step.state != "DONE" {
                ToolOutcome::Unknown {
                    evidence: UnknownEvidence::VendorUnrecognizedOutcome { driver },
                }
            } else if info.and_then(|i| i.error_type.as_deref()) == Some("PERMISSION_DENIED") {
                ToolOutcome::Refused {
                    evidence: RefusalEvidence::VendorDeclined { driver },
                }
            } else if let Some(code) = exit_code.and_then(std::num::NonZeroI32::new) {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorExit { driver, code },
                }
            } else if info.and_then(|i| i.error.as_ref()).is_some() {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorFailed { driver },
                }
            } else if exit_code == Some(0) {
                ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorExitZero { driver },
                }
            } else {
                ToolOutcome::Unknown {
                    evidence: UnknownEvidence::VendorMissingOutcome { driver },
                }
            };
            ToolLifecycle::Terminal { outcome }
        };
        let started = step.running()
            && identity.call_id.as_ref().is_some_and(|id| {
                identity.session_id.is_some()
                    && identity.turn == DriverTurnRef::SerialPrompt
                    && crate::lock_unpoisoned(&self.tools).insert(id.clone())
            });
        let event = if started || (step.running() && identity.call_id.is_none()) {
            DriverToolEvent::Started {
                title,
                kind: Some(kind.to_owned()),
                lifecycle,
            }
        } else {
            DriverToolEvent::Updated {
                title: Some(title),
                lifecycle: Some(lifecycle),
            }
        };
        self.emit(identity.observe(event));
        if detail != ToolDetail::default() {
            self.emit(identity.observe(DriverToolEvent::DetailSnapshot { detail }));
        }
    }

    /// The `result` event: the conversation, the answer when it never streamed, and the
    /// session's cumulative token counts.
    pub(super) fn on_result(&self, result: &wire::Result) {
        if let Some(id) = &result.conversation_id {
            self.remember(id);
        }
        if let Some(usage) = result.usage {
            let (used, tokens) = crate::lock_unpoisoned(&self.usage).on_result(usage);
            self.emit(SessionEventKind::Usage {
                used,
                // agy never says its window.
                size: 0,
                cost_usd: None,
                tokens: Some(tokens),
            });
        }
    }
}
