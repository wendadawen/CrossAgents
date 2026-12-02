use std::sync::Arc;

use crossagents_core::{MessageId, SessionEventKind, StopReason};
use serde_json::Value;

use super::shared::{PendingSteer, Shared, Turn, interrupt_kept_queued};
use super::wire;

impl Shared {
    pub(super) fn handle(self: &Arc<Self>, message: Value) {
        // Before the replay filter: a resumed CodeBuddy session's init is still the CLI's.
        if let Some(commands) = wire::commands(&message) {
            *self.commands.lock().expect("commands lock") = Some(commands);
        }
        let kind = message.get("type").and_then(Value::as_str);
        // The CLI opens a turn of its own for a message written too late (`system/init`
        // while it waits): that turn's result belongs to this one, not to the next. A
        // steer already read in this turn is not one of those: a later init (compaction,
        // say) must not make the turn wait for a result that will never come.
        if kind == Some("system") && message.get("subtype").and_then(Value::as_str) == Some("init")
        {
            let mut turn = self.turn.lock().expect("turn lock");
            if !turn.steers.is_empty() {
                turn.separate_steer_turn = true;
            }
        }
        if !matches!(kind, Some("control_response" | "control_request")) {
            let mut replay = self.replay.lock().expect("replay lock");
            if replay.is_some() {
                // History the hub already has.
                if kind == Some("result")
                    && let Some(done) = replay.take()
                {
                    let _ = done.send(());
                }
                return;
            }
        }
        match kind {
            Some("control_response") => {
                if let Some((id, answer)) = wire::control_answer(&message) {
                    let tx = self.pending.lock().expect("pending lock").remove(&id);
                    let mut turn = self.turn.lock().expect("turn lock");
                    if let Some(index) = turn
                        .interrupt_requests
                        .iter()
                        .position(|request| request == &id)
                    {
                        turn.interrupt_requests.remove(index);
                        turn.keep_queued |= interrupt_kept_queued(&answer);
                    }
                    drop(turn);
                    if let Some(tx) = tx {
                        let _ = tx.send(answer);
                    }
                }
            }
            Some("control_request") => {
                let this = self.clone();
                tokio::spawn(async move { this.answer(message).await });
            }
            Some("result") => {
                // Claude names the message in `user_message_uuid` (2.1.317).
                // CodeBuddy 2.179.2 does not supply that field.
                let ended: Option<MessageId> = message
                    .get("user_message_uuid")
                    .and_then(Value::as_str)
                    .and_then(|uuid| uuid.parse().ok());
                // A failed prompt only waits on positive evidence of a separate,
                // already-read steer (or an interrupt that kept its queue).
                let failed = message.get("is_error").and_then(Value::as_bool) == Some(true)
                    || message.get("subtype").and_then(Value::as_str) != Some("success");
                // A steer's own turn may report after the hub turn it belonged to ended.
                // Absorb its result: it must never end the next prompt's turn.
                if let Some(id) = ended {
                    let mut stale = self.stale_steers.lock().expect("stale lock");
                    if stale.contains(&id) {
                        stale.retain(|stale| *stale != id);
                        drop(stale);
                        self.emit(
                            SessionEventKind::SteerRead { message_id: id },
                            Some(&message),
                        );
                        return;
                    }
                }
                let mut turn = self.turn.lock().expect("turn lock");
                let (stop, events) = self
                    .translator
                    .lock()
                    .expect("translator lock")
                    .turn_end(&message, turn.interrupted);
                for kind in events {
                    self.emit(kind, Some(&message));
                }
                if ended.is_some_and(|id| turn.steered.contains(&id)) {
                    // The follow-up turn for a late message: it read it, and ends here.
                    let id = ended.expect("checked");
                    if turn.steers.iter().any(|steer| steer.id == id) {
                        turn.steers.retain(|steer| steer.id != id);
                        self.emit(
                            SessionEventKind::SteerRead { message_id: id },
                            Some(&message),
                        );
                    }
                    turn.steer_results.push(id);
                    if !turn.prompt_done {
                        // It came before the prompt's own result: wait for that.
                        return;
                    }
                    // More late messages wait for their turn to read them, unless this one
                    // failed: then nothing more will run for them.
                    if !failed && !turn.steers.is_empty() {
                        return;
                    }
                } else {
                    // The prompt's result. A steer still unread, or a separate turn that
                    // has not reported, keeps this turn open so no stray result ends the
                    // next one. An interrupted turn is kept open because its queued
                    // messages are still read (`still_queued`, verified with claude
                    // 2.1.317); a failure without an interrupt ends now.
                    turn.prompt_done = true;
                    turn.held_stop.get_or_insert(stop);
                    let unread = !turn.steers.is_empty();
                    let separate = turn.separate_steer_turn && turn.steer_results.is_empty();
                    let survives = turn.interrupted && turn.keep_queued;
                    let read_separate = turn.separate_steer_turn
                        && turn.steered.iter().any(|id| {
                            !turn.steers.iter().any(|steer| steer.id == *id)
                                && !turn.steer_results.contains(id)
                        });
                    if ((survives || !failed) && (unread || separate)) || read_separate {
                        return;
                    }
                }
                self.finish_turn(&mut turn, stop);
            }
            // CodeBuddy reports a turn it cannot run at all (a session it cannot find, say)
            // as a bare `error` message and then waits: no `result` follows, so this ends
            // the turn.
            Some("error") => {
                let error = match message.get("error") {
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => other.to_string(),
                    None => "error".into(),
                };
                self.emit(SessionEventKind::Error { message: error }, Some(&message));
                let mut turn = self.turn.lock().expect("turn lock");
                if let Some(waiter) = turn.waiter.take() {
                    self.emit(
                        SessionEventKind::TurnCompleted {
                            turn_id: turn.id.clone(),
                            stop_reason: StopReason::Error,
                        },
                        Some(&message),
                    );
                    let _ = waiter.send(StopReason::Error);
                }
                let unread: Vec<PendingSteer> = std::mem::take(&mut turn.steers);
                *turn = Turn::default();
                drop(turn);
                self.warn_unread(unread);
            }
            Some(kind) => {
                // The CLI echoes a user message with `isReplay` and the uuid we gave it
                // when it reads it into the running turn (`--replay-user-messages`). That,
                // and only that, says the model has seen a steer: the next assistant output
                // may still belong to the turn before it (verified with claude 2.1.317).
                if message.get("isReplay").and_then(Value::as_bool) == Some(true)
                    && let Some(id) = message
                        .get("uuid")
                        .and_then(Value::as_str)
                        .and_then(|uuid| uuid.parse::<MessageId>().ok())
                {
                    let read = {
                        let mut turn = self.turn.lock().expect("turn lock");
                        match turn.steers.iter().position(|steer| steer.id == id) {
                            Some(index) => {
                                turn.steers.remove(index);
                                true
                            }
                            // Warned about when an earlier turn ended, still queued: its
                            // turn has started now.
                            None => {
                                drop(turn);
                                let mut stale = self.stale_steers.lock().expect("stale lock");
                                let found = stale.contains(&id);
                                stale.retain(|stale| *stale != id);
                                found
                            }
                        }
                    };
                    if read {
                        self.emit(
                            SessionEventKind::SteerRead { message_id: id },
                            Some(&message),
                        );
                    }
                }
                if kind == "assistant"
                    && message.get("parent_tool_use_id").is_none_or(Value::is_null)
                    && let Some(uuid) = message.get("uuid").and_then(Value::as_str)
                {
                    self.turn.lock().expect("turn lock").last_assistant = Some(uuid.to_owned());
                }
                let events = self
                    .translator
                    .lock()
                    .expect("translator lock")
                    .translate(&message);
                for kind in events {
                    self.emit(kind, Some(&message));
                }
            }
            None => {}
        }
    }

    /// Answers a request from Claude Code: permission asks go to the hub; nothing else is
    /// offered (no SDK hooks, in-process MCP servers or forms).
    pub(super) async fn answer(&self, message: Value) {
        let id = message
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let request = message.get("request").cloned().unwrap_or(Value::Null);
        if request.get("subtype").and_then(Value::as_str) != Some("can_use_tool") {
            let _ = self
                .write(&wire::control_error(&id, "not supported by CrossAgents"))
                .await;
            return;
        }
        let asked = wire::permission_request(&id, &request);
        let decision = match &self.permissions {
            Some(handler) => handler.decide(&asked).await,
            None => self.permission.decide(),
        };
        let answer = wire::permission_response(decision, &request, self.flavor);
        let _ = self.write(&wire::control_success(&id, answer)).await;
        self.emit(
            SessionEventKind::PermissionRequested {
                request: asked,
                decision,
            },
            Some(&message),
        );
    }
}
