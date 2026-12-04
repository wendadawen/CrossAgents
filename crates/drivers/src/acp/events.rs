use crossagents_core::driver::{
    DriverKind, DriverToolEvent, DriverToolIdentity, DriverTurnRef, PermissionAnswer,
};
use crossagents_core::tool_lifecycle::{
    FailureEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use crossagents_core::{
    FileChange, OutputStream, PermissionDecision, PermissionHandler, PermissionPolicy,
    PermissionRequest, SessionEvent, SessionEventKind, ToolDetail,
};
use serde_json::Value;
use tokio::sync::mpsc;

use super::wire::{
    PermissionOption, PermissionOutcome, ProtocolSessionId, RequestPermissionRequest,
    RequestPermissionResponse, SessionNotification, method,
};
use crate::jsonrpc::{RpcError, RpcHandler, RpcReply};
use crossagents_core::tool_lifecycle::{ApprovalDelivery, ApprovalRequestId};

/// Answers the agent's requests and turns its updates into [`SessionEvent`]s.
pub(super) struct ClientHandler {
    pub(super) events: mpsc::UnboundedSender<SessionEvent>,
    pub(super) permission: PermissionPolicy,
    pub(super) permissions: Option<Arc<dyn PermissionHandler>>,
    pub(super) once_only: bool,
    pub(super) protocol_session_id: OnceLock<ProtocolSessionId>,
    pub(super) active_prompt: Mutex<Option<i64>>,
}

impl ClientHandler {
    fn matches_protocol_session(&self, id: Option<&ProtocolSessionId>) -> bool {
        !self.once_only
            || self
                .protocol_session_id
                .get()
                .is_some_and(|expected| id == Some(expected))
    }
}

#[async_trait]
impl RpcHandler for ClientHandler {
    async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.request_with_id(&Value::Null, method, params)
            .await
            .result
    }

    async fn request_with_id(&self, id: &Value, method: &str, params: Value) -> RpcReply {
        if method != method::SESSION_REQUEST_PERMISSION {
            return RpcReply::plain(Err(RpcError::method_not_found(method)));
        }
        let req: RequestPermissionRequest = match serde_json::from_value(params) {
            Ok(req) => req,
            Err(error) => return RpcReply::plain(Err(RpcError::invalid_params(error))),
        };
        if !self.matches_protocol_session(req.session_id.as_ref()) {
            return RpcReply::plain(
                serde_json::to_value(RequestPermissionResponse {
                    outcome: PermissionOutcome::Cancelled,
                })
                .map_err(|e| RpcError::new(crate::jsonrpc::INTERNAL_ERROR, e.to_string())),
            );
        }
        let request_id = if id.is_null() {
            String::new()
        } else {
            id.to_string()
        };
        let asked = permission_request_from_acp(request_id, &req.tool_call);
        // ACP permission requests name a session and a tool, but carry no
        // prompt request id. Delivery may settle after that prompt has ended.
        let turn = DriverTurnRef::Unknown;
        let approval_id = ApprovalRequestId::new();
        let permission = match &self.permissions {
            Some(handler) => handler.decide_with_receipt(approval_id, &asked).await,
            None => PermissionAnswer::policy(match self.permission {
                PermissionPolicy::Bypass => PermissionDecision::Allow,
                PermissionPolicy::Guard | PermissionPolicy::Deny => PermissionDecision::Deny,
            }),
        };
        let decision = permission.decision;
        let outcome = if self.once_only {
            outcome_once(decision, &req.options)
        } else if self.permissions.is_some() {
            outcome_for_decision(decision, &req.options)
        } else {
            choose_permission(self.permission, &req.options)
        };
        let action = match &outcome {
            PermissionOutcome::Cancelled => PermissionDecision::Cancel,
            PermissionOutcome::Selected { option_id } => match req
                .options
                .iter()
                .find(|option| &option.option_id == option_id)
                .map(|option| option.kind.as_str())
            {
                Some("allow_once") => PermissionDecision::Allow,
                Some("allow_always") => PermissionDecision::AllowForSession,
                Some("reject_once" | "reject_always") => PermissionDecision::Deny,
                _ => PermissionDecision::Cancel,
            },
        };
        let request_id = asked.id.clone();
        let session_id = req.session_id.as_ref().map(|id| id.as_str().to_owned());
        let call_id = req
            .tool_call
            .get("toolCallId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let answer = serde_json::to_value(RequestPermissionResponse { outcome })
            .map_err(|e| RpcError::new(crate::jsonrpc::INTERNAL_ERROR, e.to_string()));
        if answer.is_err() {
            return RpcReply::plain(answer);
        }
        let _ = self.events.send(
            SessionEventKind::PermissionRequested {
                approval_id,
                request: asked,
                session_id: session_id.clone(),
                turn: turn.clone(),
                call_id: call_id.clone(),
                decision,
                resolution: permission.resolution,
            }
            .into(),
        );
        let events = self.events.clone();
        RpcReply {
            result: answer,
            receipt: Some(Box::new(move |evidence| {
                let _ = events.send(
                    SessionEventKind::ApprovalDelivered {
                        approval_id,
                        request_id,
                        session_id,
                        turn,
                        call_id,
                        delivery: ApprovalDelivery { action, evidence },
                    }
                    .into(),
                );
            })),
        }
    }

    async fn notification(&self, method: &str, params: Value) {
        if method != method::SESSION_UPDATE {
            return;
        }
        let Ok(note) = serde_json::from_value::<SessionNotification>(params) else {
            return;
        };
        if !self.matches_protocol_session(note.session_id.as_ref()) {
            return;
        }
        let session_id = note.session_id.as_ref().map(|id| id.as_str().to_owned());
        let request_id = (*crate::lock_unpoisoned(&self.active_prompt))
            .filter(|_| {
                self.protocol_session_id
                    .get()
                    .is_some_and(|id| note.session_id.as_ref() == Some(id))
            })
            .map(|id| id.to_string());
        let turn = if request_id.is_some() {
            DriverTurnRef::SerialPrompt
        } else {
            DriverTurnRef::Unknown
        };
        for mut kind in parse_update(&note.update)
            .into_iter()
            .chain(parse_detail(&note.update))
        {
            if let SessionEventKind::ToolObserved { observation } = &mut kind {
                observation.identity.session_id = session_id.clone();
                observation.identity.turn = turn.clone();
                observation.identity.request_id = request_id.clone();
            }
            let _ = self
                .events
                .send(SessionEvent::with_raw(kind, note.update.clone()));
        }
    }
}

// An allow_always option can write a vendor's global allowlist. A reloadable
// session reauthorizes each request and must never save a vendor-wide grant.
fn outcome_once(decision: PermissionDecision, options: &[PermissionOption]) -> PermissionOutcome {
    match decision {
        PermissionDecision::Allow | PermissionDecision::AllowForSession => {
            pick_option(options, &["allow_once"])
        }
        PermissionDecision::Deny => pick_option(options, &["reject_once"]),
        PermissionDecision::Cancel => None,
    }
    .unwrap_or(PermissionOutcome::Cancelled)
}

fn permission_request_from_acp(id: String, tool_call: &Value) -> PermissionRequest {
    let kind = tool_call
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_owned();
    let title = tool_call
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            tool_call
                .pointer("/rawInput/command")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| kind.clone());
    PermissionRequest {
        id,
        turn_id: None,
        kind,
        title,
        // ACP's title and vendor-specific rawInput do not establish an executable argv.
        command: None,
    }
}

fn pick_option(options: &[PermissionOption], kinds: &[&str]) -> Option<PermissionOutcome> {
    kinds
        .iter()
        .find_map(|kind| options.iter().find(|o| o.kind == *kind))
        .map(|o| PermissionOutcome::Selected {
            option_id: o.option_id.clone(),
        })
}

pub(super) fn outcome_for_decision(
    decision: PermissionDecision,
    options: &[PermissionOption],
) -> PermissionOutcome {
    match decision {
        PermissionDecision::Allow => pick_option(options, &["allow_once", "allow_always"]),
        PermissionDecision::AllowForSession => {
            pick_option(options, &["allow_always", "allow_once"])
        }
        PermissionDecision::Deny => pick_option(options, &["reject_once", "reject_always"]),
        PermissionDecision::Cancel => return PermissionOutcome::Cancelled,
    }
    .unwrap_or(PermissionOutcome::Cancelled)
}

pub(super) fn choose_permission(
    policy: PermissionPolicy,
    options: &[PermissionOption],
) -> PermissionOutcome {
    let choice = match policy {
        PermissionPolicy::Bypass => pick_option(options, &["allow_always", "allow_once"]),
        // Without a permission handler, Guard never auto-approves; fail closed.
        PermissionPolicy::Deny | PermissionPolicy::Guard => {
            pick_option(options, &["reject_once", "reject_always"])
        }
    };
    choice.unwrap_or(PermissionOutcome::Cancelled)
}

fn tool_status(value: Option<&Value>) -> Option<ToolLifecycle> {
    let driver = DriverKind::AcpGeneric;
    Some(match value?.as_str() {
        Some("pending") => ToolLifecycle::Pending,
        Some("in_progress") => ToolLifecycle::Running,
        Some("completed") => ToolLifecycle::Terminal {
            outcome: ToolOutcome::Succeeded {
                evidence: SuccessEvidence::VendorCompleted { driver },
            },
        },
        Some("failed") => ToolLifecycle::Terminal {
            outcome: ToolOutcome::Failed {
                evidence: FailureEvidence::VendorFailed { driver },
            },
        },
        _ => ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown {
                evidence: UnknownEvidence::VendorUnrecognizedOutcome { driver },
            },
        },
    })
}

fn tool_identity(update: &Value) -> DriverToolIdentity {
    DriverToolIdentity {
        session_id: None,
        turn: DriverTurnRef::Unknown,
        request_id: None,
        call_id: update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    }
}

/// What a tool call did, from an ACP `tool_call` / `tool_call_update`: its text content
/// as output, its diffs as file changes, `rawInput` / `rawOutput` as arguments and result.
pub(super) fn parse_detail(update: &Value) -> Option<SessionEventKind> {
    let kind = update.get("sessionUpdate")?.as_str()?;
    if kind != "tool_call" && kind != "tool_call_update" {
        return None;
    }
    let mut detail = ToolDetail::default();
    let mut texts = Vec::new();
    for item in update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("content") => {
                if let Some(text) = item.pointer("/content/text").and_then(Value::as_str) {
                    texts.push(text.to_owned());
                }
            }
            Some("diff") => {
                let Some(path) = item.get("path").and_then(Value::as_str) else {
                    continue;
                };
                let old = item.get("oldText").and_then(Value::as_str);
                let new = item
                    .get("newText")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                detail.changes.push(FileChange {
                    path: path.to_owned(),
                    kind: if old.is_none() { "add" } else { "update" }.to_owned(),
                    diff: unified_diff(old.unwrap_or_default(), new),
                });
            }
            _ => {}
        }
    }
    if !texts.is_empty() {
        detail.output = Some(texts.join("\n"));
    }
    let raw_input = update.get("rawInput").filter(|v| !v.is_null());
    if let Some(input) = raw_input {
        // Shell tools put the command in their input.
        detail.command = match input.get("command") {
            Some(Value::String(c)) => Some(c.clone()),
            Some(Value::Array(parts)) => Some(
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        };
        detail.arguments = Some(serde_json::to_string_pretty(input).unwrap_or_default());
    }
    if let Some(output) = update.get("rawOutput").filter(|v| !v.is_null()) {
        detail.result = Some(match output.as_str() {
            Some(s) => s.to_owned(),
            None => serde_json::to_string_pretty(output).unwrap_or_default(),
        });
    }
    (detail != ToolDetail::default())
        .then(|| tool_identity(update).observe(DriverToolEvent::DetailSnapshot { detail }))
}

/// Lines compared up to this many cells; bigger files are shown as replaced whole.
const DIFF_CELLS: usize = 4_000_000;

/// A one-hunk unified diff of `old` → `new` (longest common subsequence of lines).
pub(crate) fn unified_diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut lines: Vec<(char, &str)> = Vec::new();
    if a.len() * b.len() <= DIFF_CELLS {
        // lcs[i][j]: common lines of a[i..] and b[j..].
        let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                lcs[i][j] = if a[i] == b[j] {
                    lcs[i + 1][j + 1] + 1
                } else {
                    lcs[i + 1][j].max(lcs[i][j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                lines.push((' ', a[i]));
                i += 1;
                j += 1;
            } else if j < b.len() && (i == a.len() || lcs[i][j + 1] > lcs[i + 1][j]) {
                lines.push(('+', b[j]));
                j += 1;
            } else {
                lines.push(('-', a[i]));
                i += 1;
            }
        }
    } else {
        lines.extend(a.iter().map(|l| ('-', *l)));
        lines.extend(b.iter().map(|l| ('+', *l)));
    }
    let mut out = format!("@@ -1,{} +1,{} @@\n", a.len(), b.len());
    for (sign, line) in lines {
        out.push(sign);
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub(super) fn parse_update(update: &Value) -> Option<SessionEventKind> {
    let str_of = |key: &str| update.get(key).and_then(Value::as_str);
    match str_of("sessionUpdate")? {
        kind @ ("agent_message_chunk" | "agent_thought_chunk") => {
            let content = update.get("content")?;
            if content.get("type")?.as_str()? != "text" {
                return None;
            }
            Some(SessionEventKind::Output {
                stream: if kind == "agent_message_chunk" {
                    OutputStream::Text
                } else {
                    OutputStream::Thought
                },
                text: content.get("text")?.as_str()?.to_owned(),
            })
        }
        "tool_call" => Some(tool_identity(update).observe(DriverToolEvent::Started {
            title: str_of("title").unwrap_or_default().to_owned(),
            kind: str_of("kind").map(str::to_owned),
            lifecycle: tool_status(update.get("status")).unwrap_or(ToolLifecycle::Pending),
        })),
        "tool_call_update" => Some(tool_identity(update).observe(DriverToolEvent::Updated {
            title: str_of("title").map(str::to_owned),
            lifecycle: tool_status(update.get("status")),
        })),
        "usage_update" => {
            let cost = update.get("cost");
            let cost_usd = cost
                .filter(|c| c.get("currency").and_then(Value::as_str) == Some("USD"))
                .and_then(|c| c.get("amount")?.as_f64());
            Some(SessionEventKind::Usage {
                used: update.get("used")?.as_u64()?,
                size: update.get("size")?.as_u64()?,
                cost_usd,
                tokens: None,
            })
        }
        _ => None,
    }
}
