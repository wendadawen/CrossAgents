use crossagents_core::driver::{DriverKind, DriverToolEvent, DriverToolIdentity, DriverTurnRef};
use crossagents_core::tool_lifecycle::{
    CancellationEvidence, FailureEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome,
    UnknownEvidence,
};
use crossagents_core::{OutputStream, SessionEventKind, StopReason, TokenUsage, ToolDetail};
use serde_json::{Value, json};

use super::flavor::Flavor;
use super::limits::rate_limit_event;
use super::tools::{native_exit_code, result_images, result_text, tool_call, tool_detail};
use super::translator::{CodebuddyCounts, Translator};

impl Translator {
    pub(crate) fn set_tool_scope(&mut self, session_id: Option<String>, turn_id: Option<String>) {
        if self.session_id != session_id || self.turn_id != turn_id {
            self.tools.clear();
            self.session_id = session_id;
            self.turn_id = turn_id;
        }
    }

    fn tool_identity(&self, call_id: Option<String>) -> DriverToolIdentity {
        DriverToolIdentity {
            session_id: self.session_id.clone(),
            turn: self
                .turn_id
                .clone()
                .map_or(DriverTurnRef::Unknown, |turn_id| DriverTurnRef::Vendor {
                    turn_id,
                }),
            request_id: None,
            call_id,
        }
    }

    /// Events for one printed message. `result` messages go through [`Self::turn_end`].
    pub(crate) fn translate(&mut self, message: &Value) -> Vec<SessionEventKind> {
        // A subagent's own steps stay inside its tool call.
        if message
            .get("parent_tool_use_id")
            .is_some_and(|p| !p.is_null())
        {
            return Vec::new();
        }
        if self.compacting {
            // Only the usage of the summarising request is kept.
            if let Some(event) = message.get("event") {
                self.stream_event(event);
            }
            return Vec::new();
        }
        match message.get("type").and_then(Value::as_str) {
            Some("stream_event") => self.stream_event(message.get("event").unwrap_or(&Value::Null)),
            Some("assistant") => self.assistant(message.get("message").unwrap_or(&Value::Null)),
            Some("user") => self.tool_results(message),
            Some("rate_limit_event") => message
                .get("rate_limit_info")
                .map(|info| {
                    vec![SessionEventKind::RateLimits {
                        limits: rate_limit_event(info),
                    }]
                })
                .unwrap_or_default(),
            Some("system") => match message.get("subtype").and_then(Value::as_str) {
                Some("init") => {
                    self.note_model(message.get("model"));
                    Vec::new()
                }
                // Claude Code compacted the conversation by itself (its context filled up):
                // the earlier messages are gone from the model's context. A `/compact` the
                // hub asked for does not show here, because `compacting` filters it.
                Some("compact_boundary") => vec![SessionEventKind::Compacted],
                Some("api_retry") => vec![SessionEventKind::Warning {
                    message: format!(
                        "API request failed ({}); retrying, attempt {}",
                        message
                            .get("error")
                            .and_then(Value::as_str)
                            .or_else(|| message.get("error_status").and_then(Value::as_str))
                            .unwrap_or("error"),
                        message.get("attempt").and_then(Value::as_u64).unwrap_or(1)
                    ),
                }],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn stream_event(&mut self, event: &Value) -> Vec<SessionEventKind> {
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                // The message before this one is done: its output belongs to the turn now.
                self.turn_output += self.message_output;
                self.message_output = 0;
                self.turn_requests = self
                    .turn_requests
                    .add(std::mem::take(&mut self.message_request));
                self.note_model(event.pointer("/message/model"));
                self.streaming = event
                    .pointer("/message/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Vec::new()
            }
            Some("message_delta") => {
                let Some(usage) = event.get("usage") else {
                    return Vec::new();
                };
                let num = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
                let input = match self.flavor {
                    Flavor::Claude => {
                        num("input_tokens")
                            + num("cache_read_input_tokens")
                            + num("cache_creation_input_tokens")
                    }
                    // Already the whole prompt; adding the cache fields doubled it.
                    Flavor::Codebuddy => num("input_tokens"),
                };
                let output = num("output_tokens");
                // Only a delta that carries the request's input says how much context is in
                // use; one with the output alone would show a handful of tokens.
                if input > 0 {
                    self.last_request = Some(input + output);
                    self.context_used = input + output;
                    if self.flavor == Flavor::Codebuddy {
                        // A message's deltas repeat its input; the latest is the request's.
                        self.message_request = CodebuddyCounts::of(usage);
                    }
                }
                if output <= self.message_output {
                    return Vec::new();
                }
                // The message's count is cumulative, so the latest is what it has reached: a
                // usage event now lets the GUI show the turn's output rate while it runs.
                self.message_output = output;
                vec![SessionEventKind::Usage {
                    used: self.context_used,
                    size: self.window(),
                    cost_usd: None,
                    tokens: Some(TokenUsage {
                        output: self.tokens.output + self.turn_output + output,
                        total: self.tokens.total + self.turn_output + output,
                        ..self.tokens.clone()
                    }),
                }]
            }
            Some("content_block_delta") => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                let (stream, text) = match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => (OutputStream::Text, delta.get("text")),
                    Some("thinking_delta") => (OutputStream::Thought, delta.get("thinking")),
                    _ => return Vec::new(),
                };
                let Some(text) = text.and_then(Value::as_str) else {
                    return Vec::new();
                };
                if let Some(id) = &self.streaming {
                    self.streamed.insert(id.clone());
                }
                vec![SessionEventKind::Output {
                    stream,
                    text: text.to_owned(),
                }]
            }
            _ => Vec::new(),
        }
    }

    fn assistant(&mut self, message: &Value) -> Vec<SessionEventKind> {
        let streamed = message
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| self.streamed.contains(id));
        let mut events = Vec::new();
        for block in message
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = |key: &str| block.get(key).and_then(Value::as_str).map(str::to_owned);
            match block.get("type").and_then(Value::as_str) {
                Some("text") if !streamed => {
                    events.extend(text("text").map(|text| SessionEventKind::Output {
                        stream: OutputStream::Text,
                        text,
                    }))
                }
                Some("thinking") if !streamed => {
                    events.extend(text("thinking").map(|text| SessionEventKind::Output {
                        stream: OutputStream::Thought,
                        text,
                    }))
                }
                Some("tool_use") => {
                    let name = text("name").unwrap_or_else(|| "tool".into());
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    let (title, kind) = tool_call(&name, &input);
                    let id = text("id").filter(|id| !id.is_empty());
                    if let Some(id) = &id {
                        self.tools.insert(id.clone(), (name, input));
                    }
                    events.push(self.tool_identity(id).observe(DriverToolEvent::Started {
                        title,
                        kind: Some(kind.to_owned()),
                        lifecycle: ToolLifecycle::Running,
                    }));
                }
                _ => {}
            }
        }
        events
    }

    fn tool_results(&mut self, message: &Value) -> Vec<SessionEventKind> {
        let blocks: Vec<&Value> = message
            .pointer("/message/content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .collect();
        // The structured result belongs to the message's only tool result.
        let structured = (blocks.len() == 1)
            .then(|| message.get("tool_use_result"))
            .flatten()
            .filter(|r| r.is_object());
        let mut events = Vec::new();
        let driver = match self.flavor {
            Flavor::Claude => DriverKind::ClaudeNative,
            Flavor::Codebuddy => DriverKind::CodebuddyNative,
        };
        for block in blocks {
            let id = block
                .get("tool_use_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let identity = self.tool_identity(id.map(str::to_owned));
            let flag = block.get("is_error").and_then(Value::as_bool);
            let is_error = flag == Some(true);
            let text = result_text(block.get("content"));
            let mut exit_code = None;
            let detail = if let Some((name, input)) = id.and_then(|id| self.tools.remove(id)) {
                exit_code = native_exit_code(&name, structured);
                let mut detail = tool_detail(&name, &input, structured, &text, is_error);
                // A tool with its own result text (not Read, whose path shows the image).
                if let Some(result) = &detail.result {
                    let images = result_images(block.get("content"));
                    if !images.is_empty() {
                        let mut blocks = Vec::with_capacity(images.len() + 1);
                        if !result.is_empty() {
                            blocks.push(json!({ "type": "text", "text": result }));
                        }
                        blocks.extend(images);
                        detail.result = Some(Value::Array(blocks).to_string());
                    }
                }
                detail
            } else {
                ToolDetail {
                    result: Some(text),
                    ..ToolDetail::default()
                }
            };
            let code = exit_code.and_then(std::num::NonZeroI32::new);
            let cancelled = structured
                .and_then(|result| result.get("interrupted"))
                .and_then(Value::as_bool)
                == Some(true);
            let outcome = if cancelled {
                ToolOutcome::Cancelled {
                    evidence: CancellationEvidence::VendorCancelled { driver },
                }
            } else if let Some(code) = code {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorExit { driver, code },
                }
            } else if is_error {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorFailed { driver },
                }
            } else if exit_code == Some(0) {
                ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorExitZero { driver },
                }
            } else if flag == Some(false) {
                ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorCompleted { driver },
                }
            } else {
                ToolOutcome::Unknown {
                    evidence: UnknownEvidence::VendorMissingOutcome { driver },
                }
            };
            events.push(identity.observe(DriverToolEvent::Updated {
                title: None,
                lifecycle: Some(ToolLifecycle::Terminal { outcome }),
            }));
            if detail != ToolDetail::default() {
                events.push(identity.observe(DriverToolEvent::DetailSnapshot { detail }));
            }
        }
        events
    }

    /// The end of a turn (`result`): how it stopped, and the usage and error events.
    pub(crate) fn turn_end(
        &mut self,
        result: &Value,
        interrupted: bool,
    ) -> (StopReason, Vec<SessionEventKind>) {
        self.tools.clear();
        let mut events = Vec::new();
        let usage = result.get("usage").unwrap_or(&Value::Null);
        let num = |v: &Value, key: &str| v.get(key).and_then(Value::as_u64).unwrap_or(0);
        // What the messages reported during the turn is the floor: a result that sums them
        // (or omits them, interrupted) must not make the total go backwards.
        let streamed =
            std::mem::take(&mut self.turn_output) + std::mem::take(&mut self.message_output);
        let (input, cached, cache_write, reported_output) = match self.flavor {
            Flavor::Claude => (
                num(usage, "input_tokens")
                    + num(usage, "cache_read_input_tokens")
                    + num(usage, "cache_creation_input_tokens"),
                num(usage, "cache_read_input_tokens"),
                num(usage, "cache_creation_input_tokens"),
                num(usage, "output_tokens"),
            ),
            // `cache_creation_input_tokens` are the misses, not cache writes: the transcript
            // says `prompt_cache_write_tokens: 0` for the same requests.
            Flavor::Codebuddy => {
                let turn = self.codebuddy_turn(usage);
                (turn.input, turn.cached, 0, turn.output)
            }
        };
        let output = reported_output.max(streamed);
        self.tokens.input += input;
        self.tokens.cached_input += cached;
        self.tokens.cache_write_input += cache_write;
        self.tokens.requests = match (
            self.tokens.requests,
            usage.get("iterations").and_then(Value::as_array),
        ) {
            (Some(n), Some(iterations)) => Some(n + iterations.len() as u64),
            (None, Some(iterations)) if self.tokens.total == 0 => Some(iterations.len() as u64),
            _ => None,
        };
        self.tokens.output += output;
        self.tokens.reasoning_output += usage
            .pointer("/output_tokens_details/thinking_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        self.tokens.total += input + output;
        // The context in use: what the CLI says (CodeBuddy), else what the last request of
        // the turn sent and got back. `usage` itself sums all of the turn's requests.
        let last_request = self.last_request.take();
        let used = result
            .pointer("/_meta/codebuddy.ai~1contextUsed")
            .and_then(Value::as_u64)
            .or_else(|| {
                let last = usage
                    .get("iterations")
                    .and_then(Value::as_array)
                    .and_then(|i| i.last())?;
                Some(
                    num(last, "input_tokens")
                        + num(last, "cache_read_input_tokens")
                        + num(last, "cache_creation_input_tokens")
                        + num(last, "output_tokens"),
                )
            })
            .or(last_request)
            .unwrap_or(input + output);
        let model_usage = result.get("modelUsage").and_then(Value::as_object);
        let window_of = |m: &Value| {
            m.get("contextWindow")
                .and_then(Value::as_u64)
                .filter(|&w| w > 0)
        };
        let own = if self.flavor == Flavor::Claude {
            model_usage.and_then(|u| self.own_usage(u))
        } else {
            None
        };
        let reported = own.and_then(|(name, m)| window_of(m).map(|w| (name.clone(), w)));
        let size = match &reported {
            Some((_, w)) => *w,
            None => model_usage
                .into_iter()
                .flat_map(|m| m.values())
                .filter_map(window_of)
                .max()
                .unwrap_or(self.context_size),
        };
        self.context_used = used;
        self.context_size = size;
        let size = self.window();
        let total_cost = result.get("total_cost_usd").and_then(Value::as_f64);
        let cost_usd = total_cost.map(|total| {
            let turn = (total - self.cost_so_far).max(0.0);
            self.cost_so_far = total;
            turn
        });
        if input + output > 0 {
            events.push(SessionEventKind::Usage {
                used,
                size,
                cost_usd,
                tokens: Some(self.tokens.clone()),
            });
        }
        if let Some((model, size)) = reported {
            events.push(SessionEventKind::ContextWindow { model, size });
        }
        let subtype = result.get("subtype").and_then(Value::as_str).unwrap_or("");
        let stop_reason = if interrupted {
            StopReason::Cancelled
        } else {
            match (subtype, result.get("stop_reason").and_then(Value::as_str)) {
                // An API error the CLI answers itself (a model it does not know, say) ends
                // as a "success" that is an error: no request ran.
                ("success", _) if result.get("is_error").and_then(Value::as_bool) == Some(true) => {
                    StopReason::Error
                }
                ("success", Some("max_tokens")) => StopReason::MaxTokens,
                ("success", Some("refusal")) => StopReason::Refusal,
                ("success", _) => StopReason::EndTurn,
                ("error_max_turns", _) => StopReason::MaxTurnRequests,
                _ => StopReason::Error,
            }
        };
        if stop_reason == StopReason::Error {
            let errors: Vec<&str> = result
                .get("errors")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            events.push(SessionEventKind::Error {
                message: if errors.is_empty() {
                    result
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or(subtype)
                        .to_owned()
                } else {
                    errors.join("\n")
                },
            });
        }
        events.push(SessionEventKind::TurnCompleted {
            turn_id: result
                .get("user_message_uuid")
                .and_then(Value::as_str)
                .map(str::to_owned),
            stop_reason,
        });
        (stop_reason, events)
    }
}
