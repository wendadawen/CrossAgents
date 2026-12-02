use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use crossagents_core::{
    Agent, AgentId, CarriedNotice, CoreError, Envelope, EventKind, MessageId, MessageSource,
    NoticeClass, PendingNotice, Store,
};
use tokio::sync::Mutex;

use super::inbox::Inbox;
use super::{Runtime, publish};

impl Runtime {
    /// Wakes agents whose pending batch window has elapsed, or who still have an immediate
    /// notice. Called on the reminder tick and after a restart.
    pub(crate) async fn poll_notice_wakes(&self) -> Result<(), CoreError> {
        let _gate = self.inner.notice_state.gate.lock().await;
        let rows = self.store().list_pending_notices(None).await?;
        let mut by_agent: HashMap<AgentId, Vec<PendingNotice>> = HashMap::new();
        for row in rows {
            by_agent.entry(row.agent).or_default().push(row);
        }
        for (id, rows) in by_agent {
            let Ok(agent) = self.store().get_agent(id).await else {
                continue;
            };
            // Archived agents are not delivered to. The rows stay on this agent id, so a
            // later session of the same agent still has them.
            if agent.archived_at.is_some() {
                continue;
            }
            let stale = self.inner.notice_state.digest_message(id).is_some()
                && !self.has_waiting_digest(id).await;
            if !stale && !self.should_wake(id, &rows) {
                continue;
            }
            if let Err(err) = self.sync_digest(&agent, &rows).await {
                tracing::warn!(agent = %agent.name, error = %err, "cannot deliver notices");
            }
        }
        Ok(())
    }

    /// Pending notices a person's message should carry. Caller holds [`NoticeState::gate`].
    /// Versions already being read in a turn stay there. `None` when there is nothing new.
    pub(super) async fn absorb_pending_locked(
        &self,
        id: AgentId,
        inbox: Option<&Inbox>,
    ) -> Option<Carried> {
        let rows = self
            .store()
            .list_pending_notices(Some(id))
            .await
            .unwrap_or_default();
        let inflight = self.inner.notice_state.inflight_versions(id);
        let withdrawn = self.withdraw_waiting_digest(id, inbox).await;
        // A version already being read stays with that turn. A waiting wake was just
        // withdrawn, so its rows move onto this message.
        let active: Vec<PendingNotice> = rows
            .into_iter()
            .filter(|row| {
                if version_inflight(row, &inflight) {
                    return false;
                }
                match row.carried_by {
                    Some(by) => Some(by) == withdrawn,
                    None => true,
                }
            })
            .collect();
        if active.is_empty() {
            return None;
        }
        let (text, lines) = compose_notices(&active);
        Some(Carried {
            withdrawn,
            text,
            lines,
            rows: active,
        })
    }

    pub(super) async fn mark_carried(
        &self,
        id: AgentId,
        message: MessageId,
        rows: &[PendingNotice],
    ) {
        if rows.is_empty() {
            return;
        }
        if let Err(err) = self
            .store()
            .mark_notices_carried(id, &versions_of(rows), message)
            .await
        {
            tracing::warn!(%id, error = %err, "cannot mark notices carried by a message");
            return;
        }
        self.publish_carried(id, message, rows).await;
    }

    /// Tells the event log which notices a message carries from now on (`notice.carried`, read
    /// by round accounting). Published once the store has marked them.
    async fn publish_carried(&self, id: AgentId, message: MessageId, rows: &[PendingNotice]) {
        let notices = rows
            .iter()
            .map(|row| CarriedNotice {
                line: row.line.clone(),
                class: row.class,
                topic: row.topic.clone(),
            })
            .collect();
        publish(
            &self.inner.bus,
            EventKind::NoticeCarried {
                id,
                message_id: message,
                notices,
            },
        )
        .await;
    }

    /// Automatic wakes of one version that failed. After this many, it only rides along.
    const fn notice_auto_limit() -> u32 {
        2
    }

    fn can_start_wake(&self, id: AgentId, row: &PendingNotice) -> bool {
        let inflight = self.inner.notice_state.inflight_versions(id);
        row.carried_by.is_none()
            && row.wake_tries < Self::notice_auto_limit()
            && !version_inflight(row, &inflight)
    }

    fn free_rows(&self, id: AgentId, rows: &[PendingNotice]) -> Vec<PendingNotice> {
        let inflight = self.inner.notice_state.inflight_versions(id);
        rows.iter()
            .filter(|row| row.carried_by.is_none() && !version_inflight(row, &inflight))
            .cloned()
            .collect()
    }

    pub(super) fn should_wake(&self, id: AgentId, rows: &[PendingNotice]) -> bool {
        let mut immediate = false;
        let mut first: Option<DateTime<Utc>> = None;
        let mut last: Option<DateTime<Utc>> = None;
        for row in rows.iter().filter(|row| self.can_start_wake(id, row)) {
            if row.class.wakes_immediately() {
                immediate = true;
            }
            if row.class == NoticeClass::Batch {
                first = Some(first.map_or(row.first_at, |at| at.min(row.first_at)));
                last = Some(last.map_or(row.updated_at, |at| at.max(row.updated_at)));
            }
        }
        if immediate {
            return true;
        }
        match (first, last) {
            (Some(first), Some(last)) => {
                Utc::now()
                    >= batch_deadline(
                        first,
                        last,
                        self.inner.notice_state.quiet(),
                        self.inner.notice_state.max_wait(),
                    )
            }
            _ => false,
        }
    }

    /// The inbox holding queued messages for `id`, whether already live or still starting (`carried`).
    /// Locks `live` before `carried` to match `install` and `deliver_once`, so an open completing
    /// concurrently cannot fall between the two checks.
    async fn active_inbox(&self, id: AgentId) -> Option<Arc<Inbox>> {
        let live_map = self.inner.live.lock().await;
        if let Some(live) = live_map.get(&id).filter(|l| !l.inbox.is_closed()) {
            return Some(live.inbox.clone());
        }
        self.inner.carried.lock().await.get(&id).cloned()
    }

    pub(super) async fn has_waiting_digest(&self, id: AgentId) -> bool {
        let Some(message) = self.inner.notice_state.digest_message(id) else {
            return false;
        };
        self.active_inbox(id)
            .await
            .is_some_and(|inbox| inbox.is_waiting(message))
    }

    /// Rows a waiting wake should show: ones it already carries, plus ones nobody has.
    fn rows_for_digest(
        &self,
        id: AgentId,
        rows: &[PendingNotice],
        message: MessageId,
    ) -> Vec<PendingNotice> {
        let inflight = self.inner.notice_state.inflight_versions(id);
        rows.iter()
            .filter(|row| {
                if version_inflight(row, &inflight) {
                    return false;
                }
                match row.carried_by {
                    Some(by) => by == message,
                    None => true,
                }
            })
            .cloned()
            .collect()
    }

    async fn message_is_waiting(&self, agent: &Agent, message: MessageId) -> bool {
        self.active_inbox(agent.id)
            .await
            .is_some_and(|inbox| inbox.is_waiting(message))
    }

    /// The wake left the queue without being read. Its rows stay, and this counts as one
    /// failed automatic wake so a dead session cannot be woken every second.
    async fn release_withdrawn(&self, agent: &Agent, message: MessageId) {
        self.inner.notice_state.clear_digest_if(agent.id, message);
        if let Err(err) = self.store().settle_carried_notices(message, false).await {
            tracing::warn!(agent = %agent.name, error = %err, "cannot release notices from a withdrawn wake");
        }
    }

    /// Writes the pending notices into the waiting wake, or queues a new one when it is time.
    /// Caller holds [`NoticeState::gate`].
    pub(super) async fn sync_digest(
        &self,
        agent: &Agent,
        rows: &[PendingNotice],
    ) -> Result<(), CoreError> {
        let mut rows = rows.to_vec();
        if let Some(message) = self.inner.notice_state.digest_message(agent.id) {
            let active = self.rows_for_digest(agent.id, &rows, message);
            if active.is_empty() {
                let held = self.inner.notice_state.is_inflight(message)
                    || self.message_is_waiting(agent, message).await;
                if held {
                    return Ok(());
                }
                self.release_withdrawn(agent, message).await;
            } else if self.update_waiting(agent, message, &active).await? {
                return Ok(());
            }
            rows = self.store().list_pending_notices(Some(agent.id)).await?;
        }
        let active = self.free_rows(agent.id, &rows);
        if active.is_empty() || !self.should_wake(agent.id, &active) {
            return Ok(());
        }
        self.queue_wake(agent, &active).await
    }

    async fn update_waiting(
        &self,
        agent: &Agent,
        message: MessageId,
        rows: &[PendingNotice],
    ) -> Result<bool, CoreError> {
        if !self.message_is_waiting(agent, message).await {
            // The turn already has this message. New rows stay free so the caller can
            // queue them on their own; this one is not a withdrawn wake.
            if self.inner.notice_state.is_inflight(message) {
                return Ok(false);
            }
            self.release_withdrawn(agent, message).await;
            return Ok(false);
        }
        let versions: Vec<(String, DateTime<Utc>)> = rows
            .iter()
            .map(|row| (row.topic.clone(), row.updated_at))
            .collect();
        if self.inner.notice_state.digest_versions(agent.id) == versions {
            self.store()
                .mark_notices_carried(agent.id, &versions, message)
                .await?;
            self.publish_carried(agent.id, message, rows).await;
            return Ok(true);
        }
        let (text, _) = compose_notices(rows);
        let Some(inbox) = self.active_inbox(agent.id).await else {
            self.release_withdrawn(agent, message).await;
            return Ok(false);
        };
        let updated = {
            let _turn = crate::lock_unpoisoned(&self.inner.notice_state.turn);
            if !inbox.is_waiting(message) {
                false
            } else {
                inbox.update(message, &text);
                self.inner
                    .notice_state
                    .set_digest(agent.id, message, versions.clone());
                true
            }
        };
        if !updated {
            if self.inner.notice_state.is_inflight(message) {
                return Ok(false);
            }
            self.release_withdrawn(agent, message).await;
            return Ok(false);
        }
        self.store()
            .mark_notices_carried(agent.id, &versions, message)
            .await?;
        self.publish_carried(agent.id, message, rows).await;
        publish(
            &self.inner.bus,
            EventKind::AgentInputUpdated {
                id: agent.id,
                message_id: message,
                text,
            },
        )
        .await;
        Ok(true)
    }

    async fn queue_wake(&self, agent: &Agent, rows: &[PendingNotice]) -> Result<(), CoreError> {
        let (text, _) = compose_notices(rows);
        let versions: Vec<(String, DateTime<Utc>)> = rows
            .iter()
            .map(|row| (row.topic.clone(), row.updated_at))
            .collect();
        let message = MessageId::new();
        // Record the digest before the message can be popped, so the turn marks these
        // versions in flight instead of waking them again.
        self.inner
            .notice_state
            .set_digest(agent.id, message, versions.clone());
        if let Err(err) = self
            .store()
            .mark_notices_carried(agent.id, &versions, message)
            .await
        {
            self.inner.notice_state.clear_digest_if(agent.id, message);
            return Err(err);
        }
        let envelope = Envelope {
            id: message,
            from: MessageSource::Notice,
            text,
            reply_to: None,
            attachments: Vec::new(),
        };
        if let Err(err) = self.deliver(agent.id, envelope, false, None, None).await {
            if let Err(release) = self.store().settle_carried_notices(message, false).await {
                tracing::warn!(agent = %agent.name, error = %release, "cannot release notices after a failed wake");
            }
            self.inner.notice_state.clear_digest_if(agent.id, message);
            return Err(err);
        }
        // Published after the delivery, so a wake that failed to deliver leaves no record for
        // round accounting (its notices were released above).
        self.publish_carried(agent.id, message, rows).await;
        Ok(())
    }

    async fn withdraw_waiting_digest(
        &self,
        id: AgentId,
        inbox: Option<&Inbox>,
    ) -> Option<MessageId> {
        let message = self.inner.notice_state.digest_message(id)?;
        if let Some(inbox) = inbox {
            let _turn = crate::lock_unpoisoned(&self.inner.notice_state.turn);
            if inbox.is_waiting(message) && inbox.withdraw(message) {
                self.inner.notice_state.clear_digest_if(id, message);
                return Some(message);
            }
            return None;
        }
        None
    }

    pub(super) async fn with_notices(&self, agent: AgentId, text: String) -> String {
        match self.inner.notices.lock().await.remove(&agent) {
            Some(notes) => {
                let notes: Vec<String> = notes.into_values().collect();
                format!("{}\n\n{text}", notes.join("\n"))
            }
            None => text,
        }
    }

    /// Keeps `note` for the agent's next message (a newer note on the same topic replaces it).
    pub(crate) async fn tell_later(&self, id: AgentId, topic: &str, note: String) {
        self.inner
            .notices
            .lock()
            .await
            .entry(id)
            .or_default()
            .insert(topic.to_owned(), note);
    }
}

/// The notice versions the store keeps carried: topic and last update, per row.
fn versions_of(rows: &[PendingNotice]) -> Vec<(String, DateTime<Utc>)> {
    rows.iter()
        .map(|row| (row.topic.clone(), row.updated_at))
        .collect()
}

/// Notices carried with a person's message.
pub(super) struct Carried {
    /// A wake message that was still waiting and was taken out of the queue.
    pub(super) withdrawn: Option<MessageId>,
    pub(super) text: String,
    /// The lines themselves, without the class mark, for the input event.
    pub(super) lines: Vec<String>,
    /// The rows the message carries, for the store (marked carried) and `notice.carried`.
    pub(super) rows: Vec<PendingNotice>,
}

/// The wake message queued for an agent, and which notice versions it contains.
struct Digest {
    message: MessageId,
    versions: Vec<(String, DateTime<Utc>)>,
}

/// Notices sent and not yet acknowledged, by message: who they are for and the versions held.
type Inflight = HashMap<MessageId, (AgentId, Vec<(String, DateTime<Utc>)>)>;

/// Quiet interval and maximum wait for batch notices. Defaults are 60s and 180s;
/// `[hub] notice_batch_quiet_secs` and `notice_batch_max_secs` override them.
pub(super) struct NoticeState {
    pub(super) gate: Mutex<()>,
    /// Held across popping a turn and updating a wake that is still waiting.
    pub(super) turn: std::sync::Mutex<()>,
    digests: std::sync::Mutex<HashMap<AgentId, Digest>>,
    inflight: std::sync::Mutex<Inflight>,
    pub(super) quiet_ms: AtomicU64,
    pub(super) max_ms: AtomicU64,
}

impl NoticeState {
    pub(super) fn new() -> Self {
        Self {
            gate: Mutex::new(()),
            turn: std::sync::Mutex::new(()),
            digests: std::sync::Mutex::new(HashMap::new()),
            inflight: std::sync::Mutex::new(HashMap::new()),
            quiet_ms: AtomicU64::new(60_000),
            max_ms: AtomicU64::new(180_000),
        }
    }

    fn quiet(&self) -> Duration {
        Duration::from_millis(self.quiet_ms.load(Ordering::Relaxed))
    }

    fn max_wait(&self) -> Duration {
        Duration::from_millis(self.max_ms.load(Ordering::Relaxed))
    }

    pub(super) fn digest_message(&self, agent: AgentId) -> Option<MessageId> {
        crate::lock_unpoisoned(&self.digests)
            .get(&agent)
            .map(|d| d.message)
    }

    fn digest_versions(&self, agent: AgentId) -> Vec<(String, DateTime<Utc>)> {
        crate::lock_unpoisoned(&self.digests)
            .get(&agent)
            .map(|d| d.versions.clone())
            .unwrap_or_default()
    }

    fn set_digest(
        &self,
        agent: AgentId,
        message: MessageId,
        versions: Vec<(String, DateTime<Utc>)>,
    ) {
        crate::lock_unpoisoned(&self.digests).insert(agent, Digest { message, versions });
    }

    pub(super) fn clear_digest_if(&self, agent: AgentId, message: MessageId) {
        let mut digests = crate::lock_unpoisoned(&self.digests);
        if digests.get(&agent).is_some_and(|d| d.message == message) {
            digests.remove(&agent);
        }
    }

    fn inflight_versions(&self, agent: AgentId) -> Vec<(String, DateTime<Utc>)> {
        crate::lock_unpoisoned(&self.inflight)
            .values()
            .filter(|(id, _)| *id == agent)
            .flat_map(|(_, versions)| versions.clone())
            .collect()
    }

    fn is_inflight(&self, message: MessageId) -> bool {
        crate::lock_unpoisoned(&self.inflight).contains_key(&message)
    }

    /// The wake `message` has started. Its versions are excluded from the next wake until
    /// [`Self::settle`] drops or releases them.
    pub(super) fn mark_inflight(&self, message: MessageId) {
        let found = crate::lock_unpoisoned(&self.digests)
            .iter()
            .find(|(_, digest)| digest.message == message)
            .map(|(agent, digest)| (*agent, digest.versions.clone()));
        if let Some((agent, versions)) = found {
            crate::lock_unpoisoned(&self.inflight).insert(message, (agent, versions));
        }
    }

    /// `success`: the turn ended with [`crossagents_core::StopReason::EndTurn`], so the versions it carried
    /// are deleted. Otherwise they stay, the carry is cleared, and one failed automatic
    /// wake is counted.
    pub(super) async fn settle(&self, store: &dyn Store, message: MessageId, success: bool) {
        let _gate = self.gate.lock().await;
        let removed = crate::lock_unpoisoned(&self.inflight).remove(&message);
        if let Some((agent, _)) = removed {
            self.clear_digest_if(agent, message);
        } else {
            let agent = crate::lock_unpoisoned(&self.digests)
                .iter()
                .find(|(_, digest)| digest.message == message)
                .map(|(agent, _)| *agent);
            if let Some(agent) = agent {
                self.clear_digest_if(agent, message);
            }
        }
        if let Err(err) = store.settle_carried_notices(message, success).await {
            tracing::warn!(error = %err, "cannot settle notices a turn finished");
        }
    }
}

fn version_inflight(row: &PendingNotice, inflight: &[(String, DateTime<Utc>)]) -> bool {
    inflight
        .iter()
        .any(|(topic, at)| topic == &row.topic && *at == row.updated_at)
}

fn batch_deadline(
    first_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    quiet: Duration,
    max_wait: Duration,
) -> DateTime<Utc> {
    let quiet_at = updated_at + ChronoDuration::from_std(quiet).unwrap_or(ChronoDuration::MAX);
    let max_at = first_at + ChronoDuration::from_std(max_wait).unwrap_or(ChronoDuration::MAX);
    quiet_at.min(max_at)
}

/// Actions first (unblock, decide, run done, batch), then silent changes. Each line is
/// marked with its class.
pub(super) fn compose_notices(rows: &[PendingNotice]) -> (String, Vec<String>) {
    let mut action: Vec<&PendingNotice> = rows.iter().filter(|row| row.class.is_action()).collect();
    let mut silent: Vec<&PendingNotice> =
        rows.iter().filter(|row| !row.class.is_action()).collect();
    let by_time = |a: &&PendingNotice, b: &&PendingNotice| {
        a.updated_at.cmp(&b.updated_at).then(a.topic.cmp(&b.topic))
    };
    action.sort_by(|a, b| {
        a.class
            .action_rank()
            .cmp(&b.class.action_rank())
            .then(by_time(a, b))
    });
    silent.sort_by(by_time);
    let mut text = String::from("CrossAgents notices (things you asked to hear about):\n");
    let mut lines = Vec::new();
    if !action.is_empty() {
        text.push_str("To handle:\n");
        for row in action {
            push_notice_line(&mut text, &mut lines, row);
        }
    }
    if !silent.is_empty() {
        text.push_str("Since last time:\n");
        for row in silent {
            push_notice_line(&mut text, &mut lines, row);
        }
    }
    (text, lines)
}

fn push_notice_line(text: &mut String, lines: &mut Vec<String>, row: &PendingNotice) {
    text.push_str("- [");
    text.push_str(row.class.as_str());
    text.push_str("] ");
    text.push_str(&row.line);
    text.push('\n');
    lines.push(row.line.clone());
}

/// The first line of what was said (skipping the `Message from …:` header `agent_send`
/// adds), at most 80 characters.
pub(super) fn excerpt(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !(l.starts_with("Message from ") && l.ends_with(':')))
        .unwrap_or_default()
        .trim();
    let mut out: String = line.chars().take(80).collect();
    if out.len() < line.len() {
        out.push('…');
    }
    out
}
