use std::path::PathBuf;
use std::sync::{Arc, Weak};

use crossagents_core::driver::WorkerSessionPermission;
use crossagents_core::{AgentId, MessageId, Prompt, StopReason, Store};
use tokio::sync::mpsc;

use crate::runtime::inbox::Inbox;
use crate::runtime::notices::NoticeState;
use crate::runtime::{Control, Runtime, RuntimeInner, TurnSession};

/// Runs one prompt at a time from the inbox. With `diff_dir` (drivers without
/// `structured_diff`), snapshots that directory around each turn to tell what it changed.
pub(in crate::runtime) async fn run_turns(
    live: TurnSession,
    inbox: Arc<Inbox>,
    control: mpsc::UnboundedSender<Control>,
    diff_dir: Option<PathBuf>,
    adopted: Option<MessageId>,
    notices: Arc<NoticeState>,
    store: Arc<dyn Store>,
) {
    let TurnSession { runtime, id, generation, worker_permission, session } = live;
    // The turn a previous hub started goes on in the process taken over; it ends first.
    if let Some(message_id) = adopted {
        let result = match session.adopted_turn().await {
            Some(result) => result
                .map(|outcome| outcome.stop_reason)
                .map_err(|e| e.to_string()),
            None => Ok(StopReason::Interrupted),
        };
        let ended = matches!(&result, Ok(StopReason::EndTurn));
        notices.settle(store.as_ref(), message_id, ended).await;
        // A delayed steer acknowledgement still belongs to this execution. Keep the
        // turn open until its attempt has settled and its receipt is persisted.
        let _steering = inbox.steering.lock().await;
        let _admission = inbox.admit.lock().await;
        if !report_turn(&control, message_id, result, None).await {
            return;
        }
    }
    while let Some((message_id, prompt)) = next_turn(&runtime, id, generation, worker_permission, &inbox, &notices).await {
        // Before the turn is announced: an interrupt that follows the announcement must find
        // the prompt already running.
        let base = match &diff_dir {
            Some(dir) => crate::workspace::snapshot::take(dir).await,
            None => None,
        };
        let (ready, forwarded) = tokio::sync::oneshot::channel();
        if control
            .send(Control::TurnStarted(message_id, ready))
            .is_err()
            || forwarded.await.is_err()
        {
            return;
        }
        let result = session
            .prompt_with(&prompt)
            .await
            .map(|outcome| outcome.stop_reason)
            .map_err(|e| e.to_string());
        let diff = match (&diff_dir, base) {
            (Some(dir), Some(base)) => match crate::workspace::snapshot::take(dir).await {
                Some(head) => crate::workspace::snapshot::diff(dir, &base, &head).await,
                None => None,
            },
            _ => None,
        };
        // Deleted only when the turn ends on its own. A failure or interrupt keeps the
        // rows and counts one failed automatic wake.
        let ended = matches!(&result, Ok(StopReason::EndTurn));
        notices.settle(store.as_ref(), message_id, ended).await;
        // A delayed steer acknowledgement still belongs to this execution. Keep the
        // turn open until its attempt has settled and its receipt is persisted.
        let _steering = inbox.steering.lock().await;
        let _admission = inbox.admit.lock().await;
        if !report_turn(&control, message_id, result, diff).await {
            return;
        }
    }
}

/// Hands a finished turn to the forwarder and waits until it has published it; `false`
/// when the forwarder is gone (so is the session).
///
/// The next prompt must not reach the session before this: the forwarder would still be
/// reading the last turn's output, and the transcript would file it under the new turn.
async fn report_turn(
    control: &mpsc::UnboundedSender<Control>,
    message_id: MessageId,
    result: Result<StopReason, String>,
    diff: Option<String>,
) -> bool {
    let (done, published) = tokio::sync::oneshot::channel();
    if control
        .send(Control::TurnFinished(message_id, result, diff, done))
        .is_err()
    {
        return false;
    }
    published.await.is_ok()
}

/// The next inbox message, marking its notice versions in flight in the same critical
/// section as the pop so a flush cannot queue them a second time.
async fn next_turn(
    runtime: &Weak<RuntimeInner>,
    id: AgentId,
    generation: u64,
    worker_permission: Option<WorkerSessionPermission>,
    inbox: &Inbox,
    notices: &NoticeState,
) -> Option<(MessageId, Prompt)> {
    loop {
        let handle = Runtime {
            inner: runtime.upgrade()?,
        };
        match handle
            .refresh_team_permission(id, generation, worker_permission)
            .await
        {
            Ok(true) => return None,
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(agent = %id, error = %err, "cannot verify worker permission before turn");
                let _ = handle.stop(id).await;
                return None;
            }
        }
        enum Step {
            Closed,
            Wait,
            Withdrawn,
            Ready((MessageId, Prompt)),
        }
        let step = {
            // A driver steer may take time. Acquire its per-session barrier before the
            // global notice gate, then take admission in the same order as notice senders.
            let _steering = inbox.steering.lock().await;
            let _gate = notices.gate.lock().await;
            let _admission = inbox.admit.lock().await;
            if let Some((message, mut prompt)) = inbox.pop_turn() {
                // Claim and explicit waiting are ordered by the same gate. No invalid
                // continuation text leaves this boundary, even when cleanup failed.
                if handle.prepare_notice_prompt(id, message, &mut prompt).await {
                    Step::Ready((message, prompt))
                } else {
                    inbox.finish_turn();
                    handle.withdraw_obsolete_prompt(id, message).await;
                    Step::Withdrawn
                }
            } else if inbox.is_closed() {
                Step::Closed
            } else {
                Step::Wait
            }
        };
        drop(handle);
        match step {
            Step::Closed => return None,
            Step::Ready(message) => return Some(message),
            Step::Wait => inbox.wait_for_message().await,
            Step::Withdrawn => continue,
        }
    }
}
