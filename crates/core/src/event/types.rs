use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::kind::EventKind;
use crate::ids::{AgentId, MessageId, RunId, TaskId};

pub const EVENT_SCHEMA_VERSION: u32 = 1;

/// Who worked out what a turn changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DiffSource {
    /// The driver reported it (`structured_diff`).
    #[default]
    Driver,
    /// The hub compared snapshots of the working directory taken before and after the turn.
    Hub,
}

/// Why a vendor observation could not be associated with an established call.
/// Persist correlation metadata only; unmatched payloads are not transcript evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ToolOrphanReason {
    MissingSession,
    UnmatchedSession,
    MissingTurn,
    UnmatchedTurn,
    MissingCall,
    MissingStart,
    ConflictingTurn,
    ConflictingLifecycle,
}

/// Why a message waits for its turn instead of starting one, or why a steer attempt
/// delivered nothing. Clients show a sentence per code
/// and the raw code for one they do not know, so variants are only ever added, never
/// renamed or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum QueuedReason {
    /// A turn runs; the message waits behind it.
    TurnRunning,
    /// A person's message is already waiting ahead of this one.
    OwnerQueueAhead,
    /// A steer was asked for, but the driver cannot take one.
    RuntimeNoSteer,
    /// A steer was asked for, but no turn runs (it just ended).
    NoActiveTurn,
    /// A steer was asked for, but writing it into the CLI failed: nothing was delivered
    /// and nothing is queued; the sender decides whether to send it again.
    SteerWriteFailed,
    /// A steer was written but the CLI did not answer in time: it may or may not have
    /// arrived. Nothing is queued and it is not sent again; the sender is told the outcome
    /// is unknown.
    OutcomeUnknown,
    /// The conversation is archived.
    Archived,
    /// The message already started; it cannot be taken back or moved.
    AlreadyStarted,
    /// The agent or its driver refused the files sent with it.
    AttachmentRefused,
    /// Nothing was sent: no text and no files.
    Empty,
}

/// What a session is doing with messages right now.
/// The hub answers this from the inbox that admits messages, so clients do not work "busy"
/// out of process status, started turns or a queue count of their own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// Nothing runs and nothing waits: a message would start a turn at once.
    #[default]
    Idle,
    /// A message waits for its turn to begin: the session is being started, or the last
    /// turn just ended and the next one has not been taken yet.
    Starting,
    /// A turn runs; `DeliveryStatus::queued` says how many messages wait behind it.
    Turn,
    /// The agent runs outside the hub: it takes its messages when it asks for them.
    Held,
}

/// A session's delivery state and how many messages have not started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct DeliveryStatus {
    pub state: DeliveryState,
    /// Messages that have not started: those waiting behind the running turn, or, in
    /// `starting`, those waiting for their turn to begin.
    pub queued: usize,
}

/// One account weighed for a dispatch, with why it ranks where it does: the accounts are
/// listed best first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AccountCandidate {
    pub account: String,
    /// Why it is where it is in the order, in words.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Event {
    /// Assigned by the store; strictly increasing. Used as the SSE event id.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seq: u64,
    pub id: Uuid,
    pub ts: DateTime<Utc>,
    pub schema: u32,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// Who asked for a browser request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BrowserAgent {
    pub id: AgentId,
    pub name: String,
}

/// A message on its way to an agent. The id is fixed before delivery, so a sender can
/// refer to the message (and others reply to it) before the agent has even started.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub id: MessageId,
    pub from: MessageSource,
    pub text: String,
    /// The message this one answers.
    pub reply_to: Option<MessageId>,
    /// Files sent with it.
    pub attachments: Vec<crate::Attachment>,
}

impl Envelope {
    pub fn new(from: MessageSource, text: String) -> Self {
        Self {
            id: MessageId::new(),
            from,
            text,
            reply_to: None,
            attachments: Vec::new(),
        }
    }
}

/// Who sent a message that started or joined a round (see [`EventKind::AgentRound`]).
/// Unlike [`MessageSource`], a notice that a reminder woke is its own kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoundSource {
    /// A person.
    Human,
    /// The hub's digest of things the agent asked to hear about.
    Notice,
    /// A reminder or watch the agent set fired.
    Reminder,
    /// Another agent (`agent_send`).
    Teammate { agent_id: AgentId },
    /// The orchestrator, about a run and possibly one of its tasks.
    Orchestrator {
        run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        task_id: Option<TaskId>,
    },
}

/// A notice a round took on: its line and class, as the hub had them when the message took it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RoundNotice {
    pub line: String,
    pub class: crate::NoticeClass,
}

/// A notice a message carries (`notice.carried`): its line, class and topic. The topic says
/// where it came from (a reminder or a watch, or something else).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CarriedNotice {
    pub line: String,
    pub class: crate::NoticeClass,
    pub topic: String,
}

/// Who sent a message to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageSource {
    /// A person, through the API.
    Human,
    /// A person's answer to a question the agent asked (`answer_human`). It counts as the
    /// person's words everywhere `Human` does; the question and answer ride along so the
    /// conversation can show them as an answer rather than as something the person typed.
    Answer {
        question_id: String,
        question: String,
        answer: String,
        /// The default the agent had already gone ahead with, when the answer came after that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        defaulted: Option<String>,
    },
    /// The orchestrator, about a run and possibly one of its tasks.
    Orchestrator {
        run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        task_id: Option<TaskId>,
    },
    /// Another agent (`agent_send`).
    Agent { agent_id: AgentId },
    /// The hub's digest of things the agent asked to hear about (reminders, watches,
    /// task events).
    Notice,
}

impl MessageSource {
    /// Whether the message is the person's own words: typed (`Human`) or an answer to a
    /// question the agent asked. Both take the person's path (gates, interrupts, accounting).
    pub fn is_person(&self) -> bool {
        matches!(self, Self::Human | Self::Answer { .. })
    }

    pub fn run(run_id: RunId) -> Self {
        Self::Orchestrator {
            run_id,
            task_id: None,
        }
    }

    pub fn task(run_id: RunId, task_id: TaskId) -> Self {
        Self::Orchestrator {
            run_id,
            task_id: Some(task_id),
        }
    }
}

/// A consumer of published events (cost tracking, logging, notifications, ...).
#[async_trait]
pub trait EventSink: Send + Sync {
    async fn handle(&self, event: &Event);
}
