//! Reminders that come due and watches that match. Both end up as a line in the owner's notification digest (`Runtime::notify`); the hub
//! says nothing else.
//!
//! A watch is bounded by [`crossagents_orchestrator::watch`]: it never wakes its owner about the
//! owner's own turn or change, a chain with nobody in between (or a burst within an hour) pauses
//! it with a notice to the person, and its wait runs out after seven days.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use crossagents_core::{
    AgentId, CoreError, EventBus, EventKind, NoticeClass, TaskStatus,
};
use crossagents_orchestrator::watch::WAIT_MAX_DAYS;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::runtime::Runtime;

const TICK: Duration = Duration::from_secs(1);

pub(crate) struct Notices {
    pub bus: Arc<EventBus>,
    pub runtime: Arc<Runtime>,
    pub orchestrator: Arc<crossagents_orchestrator::Orchestrator>,
}

/// Run continuation is checked every this many ticks.
const CONTINUE_EVERY: u32 = 5;

impl Notices {
    /// Starts the reminder clock and the watch matcher; both end with `shutdown`.
    pub(crate) fn start(self: &Arc<Self>, shutdown: CancellationToken) {
        let clock = self.clone();
        let stop = shutdown.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(TICK);
            let mut ticks = 0u32;
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    _ = stop.cancelled() => break,
                }
                ticks = ticks.wrapping_add(1);
                if let Err(err) = clock.fire_due().await {
                    tracing::warn!(error = %err, "cannot check reminders");
                }
                if let Err(err) = clock.runtime.poll_notice_wakes().await {
                    tracing::warn!(error = %err, "cannot wake on pending notices");
                }
                // A waiting rule that ran out wakes its owner once and closes.
                clock.orchestrator.expire_due().await;
                if ticks.is_multiple_of(CONTINUE_EVERY) {
                    clock.orchestrator.continue_runs().await;
                }
            }
        });
        let matcher = self.clone();
        let mut events = self.bus.subscribe();
        tokio::spawn(async move {
            loop {
                let received = tokio::select! {
                    received = events.recv() => received,
                    _ = shutdown.cancelled() => break,
                };
                match received {
                    Ok(event) => matcher.orchestrator.handle_watch_event(&event).await,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }

    async fn fire_due(&self) -> Result<(), CoreError> {
        let store = self.bus.store();
        let now = Utc::now();
        for reminder in store.list_reminders(None).await? {
            if reminder.due_at > now {
                break; // soonest first
            }
            store.delete_reminder(&reminder.id).await?;
            if reminder.only_if_open
                && let Some(task) = reminder.task
                && let Ok(task) = store.get_task(task).await
                && ended(task.status)
            {
                continue;
            }
            self.bus
                .publish(EventKind::ReminderFired {
                    owner: reminder.owner,
                    reminder_id: reminder.id.clone(),
                    note: reminder.note.clone(),
                })
                .await?;
            // A wait longer than the cap was cut to it: say that the thing waited for did not
            // happen rather than pretend it did.
            let line = if reminder.wait_expired {
                format!(
                    "Reminder ({}): {} — the wait was cut to {} days: what you were waiting for did not happen.",
                    reminder.id, reminder.note, WAIT_MAX_DAYS
                )
            } else {
                format!("Reminder ({}): {}", reminder.id, reminder.note)
            };
            self.tell(reminder.owner, &format!("reminder:{}", reminder.id), &line)
                .await;
        }
        Ok(())
    }

    /// Adds a line to the owner's digest; `false` when it could not be delivered.
    async fn tell(&self, owner: AgentId, topic: &str, line: &str) {
        if let Err(err) = self
            .runtime
            .notify(owner, topic, line, NoticeClass::Decide)
            .await
        {
            tracing::warn!(%owner, error = %err, "cannot deliver a notice");
        }
    }
}

fn ended(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Merged | TaskStatus::Failed | TaskStatus::Cancelled
    )
}
