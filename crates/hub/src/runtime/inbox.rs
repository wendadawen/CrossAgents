use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossagents_core::{
    AgentId, CoreError, DeliveryState, DeliveryStatus, MessageId, Prompt, QueuedReason,
};
use tokio::sync::{Mutex, Notify};

/// What became of a message handed to an agent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Delivery {
    pub message_id: MessageId,
    /// It waits for its turn (or, for a steer that could not go in, for the next one).
    pub queued: bool,
    /// Why it waits, or why a steer did not go in; `None` when it started at once.
    pub queued_reason: Option<QueuedReason>,
    /// It went into the running turn (`agent.steered`); `queued` is then `false`.
    pub steered: bool,
    /// The driver's successful acknowledgement belongs to this execution.
    pub parent_message_id: Option<MessageId>,
}

impl Delivery {
    pub(super) fn new(
        message_id: MessageId,
        queued: bool,
        queued_reason: Option<QueuedReason>,
    ) -> Self {
        Self {
            message_id,
            queued,
            queued_reason,
            steered: false,
            parent_message_id: None,
        }
    }
}

/// Why a steer produced no delivery.
#[derive(Debug)]
pub(crate) enum SteerFailure {
    /// The driver reported a write failure or explicit refusal. Nothing was queued.
    Refused {
        reason: QueuedReason,
        error: String,
    },
    /// The write timed out: it may or may not have reached the CLI. Nothing is queued and
    /// it is not sent again; the sender is told the outcome is unknown
    Unknown {
        message_id: MessageId,
        error: String,
    },
    /// Nothing was delivered for another reason (the agent is archived, it stopped, ...).
    Error(CoreError),
}

impl From<CoreError> for SteerFailure {
    fn from(err: CoreError) -> Self {
        Self::Error(err)
    }
}

/// One fixed client id's first send: `Pending` while it is being delivered, `Done` after.
pub(super) enum ClientEntry {
    Pending(Arc<Notify>),
    Done(Delivery),
    /// The write may have reached the agent: a repeat must not write it again.
    Unknown(MessageId),
}

/// How many finished deliveries one agent keeps by client id. A hub runs for weeks, so the
/// ids it will never see again are dropped oldest first instead of piling up; a send still
/// in flight (`Pending`) is never dropped.
pub(super) const CLIENT_HISTORY: usize = 256;

/// The answer to a repeat of a message whose earlier write timed out: it may already be in,
/// so writing it again could make the model read it twice.
pub(super) const UNKNOWN_REPEAT: &str = "the earlier attempt may or may not have reached the agent; \
                                         it was not sent again";

/// Deliveries by fixed client id, per agent, bounded to [`CLIENT_HISTORY`] each.
#[derive(Default)]
pub(super) struct ClientLog {
    agents: HashMap<AgentId, ClientEntries>,
}

#[derive(Default)]
struct ClientEntries {
    /// The latest delivery by client id.
    entries: HashMap<MessageId, ClientEntry>,
    /// The `Done` ids in the order they were kept, oldest first: what overflows drops.
    order: VecDeque<MessageId>,
}

impl ClientLog {
    pub(super) fn get(&self, agent: AgentId, client: MessageId) -> Option<&ClientEntry> {
        self.agents.get(&agent)?.entries.get(&client)
    }

    /// Remembers a send that is being delivered, until it settles.
    pub(super) fn pending(&mut self, agent: AgentId, client: MessageId, wait: Arc<Notify>) {
        self.agents
            .entry(agent)
            .or_default()
            .entries
            .insert(client, ClientEntry::Pending(wait));
    }

    /// Keeps what the first send on an id turned into (dropping this agent's oldest kept one
    /// once they pass [`CLIENT_HISTORY`]), or frees the id when nothing was delivered.
    pub(super) fn settle(&mut self, agent: AgentId, client: MessageId, settled: Settled<'_>) {
        match settled {
            Settled::Delivery(delivery) => {
                self.keep(agent, client, ClientEntry::Done(delivery.clone()));
            }
            Settled::Unknown(message_id) => {
                self.keep(agent, client, ClientEntry::Unknown(message_id));
            }
            Settled::Nothing => {
                if let Some(entries) = self.agents.get_mut(&agent) {
                    entries.entries.remove(&client);
                }
            }
        }
    }

    fn keep(&mut self, agent: AgentId, client: MessageId, entry: ClientEntry) {
        let entries = self.agents.entry(agent).or_default();
        entries.entries.insert(client, entry);
        entries.order.push_back(client);
        while entries.order.len() > CLIENT_HISTORY {
            if let Some(oldest) = entries.order.pop_front() {
                entries.entries.remove(&oldest);
            }
        }
    }

    /// Forgets everything kept for an agent that stopped or was archived: a repeat to a
    /// session that is gone is a new turn, not the old delivery.
    pub(super) fn forget(&mut self, agent: AgentId) {
        self.agents.remove(&agent);
    }
}

/// What a send with a client id found.
pub(super) enum ClientClaim {
    /// This id was already delivered: answer with that delivery.
    Repeat(Delivery),
    /// This id's earlier write may have reached the agent: answer "unknown" again and do
    /// not write it twice.
    RepeatUnknown(MessageId),
    /// The first send on this id: deliver, then [`super::Runtime::settle_client`] it.
    First(Option<(MessageId, Arc<Notify>)>),
}

/// What a first send on a client id settled to, for repeats.
pub(super) enum Settled<'a> {
    Delivery(&'a Delivery),
    /// The write may or may not have arrived; the id must not send it again.
    Unknown(MessageId),
    /// Refused before delivery: the same id may try again.
    Nothing,
}

/// Messages waiting for their turn. Unlike a channel, a waiting message can be taken back
/// or jump the line.
#[derive(Default)]
pub(super) struct Inbox {
    pub(super) waiting: std::sync::Mutex<VecDeque<(MessageId, Prompt)>>,
    /// The messages a person sent, waiting or running: work is not put ahead of them
    pub(super) from_person: std::sync::Mutex<HashSet<MessageId>>,
    /// The message whose turn is running.
    pub(super) running: std::sync::Mutex<Option<MessageId>>,
    /// A turn is running.
    pub(super) busy: AtomicBool,
    pub(super) closed: AtomicBool,
    notify: Notify,
    /// Held by a sender from the moment it works out whether its message waits until the
    /// moment it is in line. Without it two sends can both be told they are next and then
    /// enter the queue in a different order than they were told
    pub(super) admit: Mutex<()>,
    /// Prevents a subsequent driver prompt from starting during a steer acknowledgement.
    pub(super) steering: Mutex<()>,
    /// The running turn has a persisted start event, or was adopted from that event.
    started: AtomicBool,
}

impl Inbox {
    pub(super) fn push(&self, message: (MessageId, Prompt), first: bool) {
        let mut waiting = crate::lock_unpoisoned(&self.waiting);
        if first {
            waiting.push_front(message);
        } else {
            waiting.push_back(message);
        }
        drop(waiting);
        self.notify.notify_one();
    }

    /// Whether a message admitted now waits, and why. Taken under the admission lock (see
    /// [`Self::admit`]), with the push, so a concurrent sender cannot slip in between.
    pub(super) fn queue_state(&self) -> (bool, Option<QueuedReason>) {
        // Same lock order as `next` and `is_idle`: waiting, then the turn flags.
        let waiting = crate::lock_unpoisoned(&self.waiting);
        let busy = self.busy.load(Ordering::SeqCst);
        if waiting.is_empty() && !busy {
            return (false, None);
        }
        let running = *crate::lock_unpoisoned(&self.running);
        let person = crate::lock_unpoisoned(&self.from_person);
        // A person's message that is not the running one is waiting ahead of this send.
        let ahead = person.iter().any(|id| Some(*id) != running);
        let reason = if ahead {
            QueuedReason::OwnerQueueAhead
        } else {
            QueuedReason::TurnRunning
        };
        (true, Some(reason))
    }

    /// Moves a waiting message to the front, keeping its id and its place as a person's
    /// message; `Some(queued)` when it was waiting, `None` when it already started or is
    /// unknown. `queued`: a turn must stop before it runs.
    pub(super) fn promote(&self, id: MessageId) -> Option<bool> {
        let mut waiting = crate::lock_unpoisoned(&self.waiting);
        let index = waiting.iter().position(|(m, _)| *m == id)?;
        let message = waiting.remove(index)?;
        let queued = self.busy.load(Ordering::SeqCst);
        waiting.push_front(message);
        drop(waiting);
        self.notify.notify_one();
        Some(queued)
    }

    /// Replaces a waiting message's text; `false` if it is not waiting any more.
    pub(super) fn update(&self, id: MessageId, text: &str) -> bool {
        let mut waiting = crate::lock_unpoisoned(&self.waiting);
        match waiting.iter_mut().find(|(m, _)| *m == id) {
            Some((_, old)) => {
                text.clone_into(&mut old.text);
                true
            }
            None => false,
        }
    }

    /// Takes a waiting message out; `false` if it is not waiting (started or unknown).
    pub(super) fn withdraw(&self, id: MessageId) -> bool {
        let mut waiting = crate::lock_unpoisoned(&self.waiting);
        let Some(index) = waiting.iter().position(|(m, _)| *m == id) else {
            return false;
        };
        waiting.remove(index);
        crate::lock_unpoisoned(&self.from_person).remove(&id);
        true
    }

    pub(super) fn finish_turn(&self) {
        let mut running = crate::lock_unpoisoned(&self.running);
        self.started.store(false, Ordering::SeqCst);
        if let Some(id) = running.take() {
            crate::lock_unpoisoned(&self.from_person).remove(&id);
        }
        self.busy.store(false, Ordering::SeqCst);
    }

    /// A person's message is being answered or waits in line.
    pub(super) fn serving_person(&self) -> bool {
        !crate::lock_unpoisoned(&self.from_person).is_empty()
    }

    /// Why the agent cannot be moved now, if it cannot: what it is doing.
    pub(super) fn busy_with(&self, name: &str) -> Option<String> {
        if self.is_idle() {
            return None;
        }
        let running = *crate::lock_unpoisoned(&self.running);
        let person = crate::lock_unpoisoned(&self.from_person);
        Some(match running {
            Some(id) if person.contains(&id) => format!("{name} is answering a person's message"),
            _ if !person.is_empty() => format!("a person's message is waiting for {name}"),
            Some(_) => format!("{name} is in the middle of a turn"),
            None => format!("messages are waiting for {name}"),
        })
    }

    pub(super) fn is_idle(&self) -> bool {
        let waiting = crate::lock_unpoisoned(&self.waiting);
        waiting.is_empty() && !self.busy.load(Ordering::SeqCst)
    }

    /// What a client should see: the same facts `is_idle` and `busy_with` read, in one
    /// answer.
    pub(super) fn delivery(&self) -> (DeliveryStatus, Vec<MessageId>) {
        // Same lock order as `next` and `is_idle`: waiting, then the turn flags.
        let waiting = crate::lock_unpoisoned(&self.waiting);
        let queued = waiting.len();
        let state = if self.busy.load(Ordering::SeqCst) {
            DeliveryState::Turn
        } else if queued > 0 {
            // A message is in line but its turn has not begun: the session is starting or
            // the previous turn just ended.
            DeliveryState::Starting
        } else {
            DeliveryState::Idle
        };
        (DeliveryStatus { state, queued }, waiting.iter().map(|(id, _)| *id).collect())
    }

    pub(super) fn mark_started(&self, message: MessageId) {
        let running = crate::lock_unpoisoned(&self.running);
        if *running == Some(message) {
            self.started.store(true, Ordering::SeqCst);
        }
    }

    /// The turn a steer can target. The caller holds `steering` for the entire request.
    pub(super) fn steer_parent(&self) -> Option<MessageId> {
        let running = crate::lock_unpoisoned(&self.running);
        if self.started.load(Ordering::SeqCst) {
            *running
        } else {
            None
        }
    }

    /// A turn runs.
    pub(super) fn is_running(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub(super) fn is_waiting(&self, id: MessageId) -> bool {
        crate::lock_unpoisoned(&self.waiting)
            .iter()
            .any(|(m, _)| *m == id)
    }

    /// Pops the next message and marks a turn running, under the queue's lock: a closing
    /// [`Self::close_if_idle`] sees the message still queued, or the turn running, never
    /// neither. `None` when closed or nothing is waiting.
    pub(super) fn pop_turn(&self) -> Option<(MessageId, Prompt)> {
        let mut waiting = crate::lock_unpoisoned(&self.waiting);
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let message = waiting.pop_front()?;
        self.busy.store(true, Ordering::SeqCst);
        *crate::lock_unpoisoned(&self.running) = Some(message.0);
        Some(message)
    }

    /// Closes the queue unless a turn runs in it, decided under the queue's lock (see
    /// [`Self::pop_turn`]). What waits stays queued, for the session that takes it over.
    /// `false` when a turn runs: nothing is closed then.
    pub(super) fn close_if_idle(&self) -> bool {
        let _waiting = crate::lock_unpoisoned(&self.waiting);
        if self.busy.load(Ordering::SeqCst) {
            return false;
        }
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_one();
        true
    }

    pub(super) async fn wait_for_message(&self) {
        self.notify.notified().await;
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    pub(super) fn has_waiting(&self) -> bool {
        !crate::lock_unpoisoned(&self.waiting).is_empty()
    }

    /// Takes over what `other` holds waiting, behind what this queue already holds.
    pub(super) fn take_from(&self, other: &Inbox) {
        let moved: Vec<(MessageId, Prompt)> =
            crate::lock_unpoisoned(&other.waiting).drain(..).collect();
        let people: Vec<MessageId> =
            crate::lock_unpoisoned(&other.from_person).drain().collect();
        crate::lock_unpoisoned(&self.waiting).extend(moved);
        crate::lock_unpoisoned(&self.from_person).extend(people);
        self.notify.notify_one();
    }
}
