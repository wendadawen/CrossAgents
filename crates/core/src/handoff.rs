//! Handoff cards (docs/research/magpie-lancer.md §2.1): each time a task changes hands, what
//! went with it — who gave it to whom and why, the files already changed, the last word of
//! the one before, the decisions to keep and the questions still open. Facts the hub has;
//! it writes no summary of its own.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, HandoffId, RunId, TaskId};

/// Why the task changed hands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    /// Its first worker.
    Assign,
    /// Its issuer gave it to another teammate (`task_assign`).
    Reassign,
    /// Quota: the worker's account ran out and the task went to another account or teammate.
    Reroute,
    /// It moved to the run's stronger escalation teammate.
    Escalate,
}

/// How an execution (one hand on the task, docs/DESIGN.md §4.7) ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HandoffOutcome {
    /// Its work was accepted (merged).
    Delivered,
    /// Sent back for rework.
    Reworked,
    /// The task went to someone else.
    Reassigned,
    /// A person stopped it.
    Interrupted,
    /// It failed, including a session whose context could not be carried over.
    Failed,
    /// The task or its run was cancelled, or its result dropped.
    Cancelled,
}

impl HandoffOutcome {
    pub fn word(self) -> &'static str {
        match self {
            Self::Delivered => "delivered",
            Self::Reworked => "reworked",
            Self::Reassigned => "reassigned",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Handoff {
    pub id: HandoffId,
    pub run_id: RunId,
    pub task_id: TaskId,
    pub task_key: String,
    pub kind: HandoffKind,
    /// The issuer on a first assignment; the worker before otherwise. `None` when there was
    /// none (a task whose worker had already gone).
    pub from: Option<AgentId>,
    /// Who `from` is to the person: the issuer, or the worker before by the name the last
    /// card gave it.
    #[serde(default)]
    pub from_name: Option<String>,
    /// The worker that has the task now.
    pub to: AgentId,
    /// The name of `to`: the teammate that works on the task, the name to message it by.
    /// Cards from before teammates did the work themselves name an execution session here
    /// (`w-…`), cloned from the teammate in `template`.
    #[serde(default)]
    pub to_name: String,
    /// The teammate the task was for, when quota or an escalation gave it to `to` instead;
    /// `None` when `to` is who it was for. (Cards from before: the teammate an execution
    /// session was cloned from.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub template: Option<String>,
    /// Why it changed hands; always given for `reroute` and `escalate`.
    #[serde(default)]
    pub reason: Option<String>,
    /// The task's goal, from its spec.
    pub goal: String,
    /// On a first assignment, the files the spec allows; otherwise the files the worker
    /// before changed in the worktree (committed or not). Empty when that could not be read.
    #[serde(default)]
    pub files: Vec<String>,
    /// The worker before's summary or last progress line.
    #[serde(default)]
    pub summary: Option<String>,
    /// The spec's interfaces, then the issuer's rework notes.
    #[serde(default)]
    pub decisions: Vec<String>,
    /// Questions the worker before asked (`task_ask`) and nobody answered.
    #[serde(default)]
    pub open_questions: Vec<String>,
    /// Context tokens the worker before had in use, as its agent last reported; `None` when
    /// it reported none.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub context_tokens: Option<u64>,
    /// `to` took the task in a new CLI session (`true`; every card from before S1 was an
    /// execution session), or in the conversation it has (docs/tasks/S1.md §3.5).
    #[serde(default = "yes")]
    pub fresh: bool,
    /// How this execution ended; `None` while it goes on.
    #[serde(default)]
    pub outcome: Option<HandoffOutcome>,
    pub at: DateTime<Utc>,
}

impl Handoff {
    /// Marks how the execution of `agent` (the last card's when `None`) on `task` ended:
    /// the latest card handed to it. `Reassigned` does not replace an outcome already
    /// known (sent back, then given to someone else, reads as sent back).
    pub fn end(cards: &mut [Handoff], agent: Option<AgentId>, outcome: HandoffOutcome) {
        let card = match agent {
            Some(agent) => cards.iter_mut().rev().find(|c| c.to == agent),
            None => cards.last_mut(),
        };
        if let Some(card) = card
            && !(outcome == HandoffOutcome::Reassigned && card.outcome.is_some())
        {
            card.outcome = Some(outcome);
        }
    }

    /// Who has the task, as the person reads it: the teammate's name, with who the task was
    /// for when it was moved (`Lyra（原定 Rex）`).
    pub fn to_label(&self) -> String {
        let to = if self.to_name.is_empty() {
            "?"
        } else {
            &self.to_name
        };
        match &self.template {
            Some(template) if template != to => format!("{to}（原定 {template}）"),
            _ => to.to_owned(),
        }
    }

    /// `Pia → Rex`, with the reason in brackets when there is one.
    pub fn link(&self) -> String {
        let to = self.to_label();
        let kind = match self.kind {
            HandoffKind::Assign => "assign",
            HandoffKind::Reassign => "reassign",
            HandoffKind::Reroute => "reroute",
            HandoffKind::Escalate => "escalate",
        };
        match &self.reason {
            Some(reason) => format!("{to} ({kind}: {reason})"),
            None => format!("{to} ({kind})"),
        }
    }
}

/// The task's handoffs as one line: `Pia → Rex (assign) → Ada (reroute: …)`.
pub fn chain(handoffs: &[Handoff]) -> String {
    let Some(first) = handoffs.first() else {
        return String::new();
    };
    let mut out = first.from_name.clone().unwrap_or_else(|| "?".into());
    for h in handoffs {
        out.push_str(" → ");
        out.push_str(&h.link());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(kind: HandoffKind, to: &str, reason: Option<&str>) -> Handoff {
        Handoff {
            id: HandoffId::new(),
            run_id: RunId::new(),
            task_id: TaskId::new(),
            task_key: "a".into(),
            kind,
            from: None,
            from_name: Some("Pia".into()),
            to: AgentId::new(),
            to_name: to.into(),
            template: None,
            reason: reason.map(str::to_owned),
            goal: "g".into(),
            files: Vec::new(),
            summary: None,
            decisions: Vec::new(),
            open_questions: Vec::new(),
            context_tokens: None,
            fresh: true,
            outcome: None,
            at: Utc::now(),
        }
    }

    #[test]
    fn an_execution_ends_once_and_being_reassigned_does_not_hide_why() {
        let mut cards = [
            card(HandoffKind::Assign, "Rex", None),
            card(HandoffKind::Reassign, "Mia", None),
        ];
        let rex = cards[0].to;
        Handoff::end(&mut cards, Some(rex), HandoffOutcome::Reworked);
        Handoff::end(&mut cards, Some(rex), HandoffOutcome::Reassigned);
        assert_eq!(cards[0].outcome, Some(HandoffOutcome::Reworked));
        assert_eq!(cards[1].outcome, None, "Mia's goes on");
        Handoff::end(&mut cards, None, HandoffOutcome::Delivered);
        assert_eq!(cards[1].outcome, Some(HandoffOutcome::Delivered));
        // Cards from before S1 read as execution sessions, still open.
        let mut old = serde_json::to_value(&cards[0]).unwrap();
        old.as_object_mut().unwrap().remove("fresh");
        old.as_object_mut().unwrap().remove("outcome");
        let old: Handoff = serde_json::from_value(old).unwrap();
        assert!(old.fresh && old.outcome.is_none());
    }

    #[test]
    fn chain_reads_left_to_right() {
        let cards = [
            card(HandoffKind::Assign, "Rex", None),
            card(HandoffKind::Reroute, "Ada", Some("quota")),
        ];
        assert_eq!(chain(&cards), "Pia → Rex (assign) → Ada (reroute: quota)");
        assert_eq!(chain(&[]), "");
        let value = serde_json::to_value(&cards[1]).unwrap();
        assert_eq!(value["kind"], "reroute");
        assert!(value.get("template").is_none(), "no template, no key");
        let mut session = card(HandoffKind::Assign, "w-abc123-a", None);
        session.template = Some("Dara".into());
        assert_eq!(session.link(), "w-abc123-a（原定 Dara） (assign)");
        let value = serde_json::to_value(&session).unwrap();
        assert_eq!(value["template"], "Dara");
    }
}
