//! Questions and notices for the person. The
//! run's policy decides whether agents may ask, and whether a question waits forever or
//! falls back to its default; every fallback is recorded and listed when the run ends.

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AskPolicy, CoreError, Envelope, EventKind, HumanAction, HumanItem,
    HumanItemKind, HumanItemStatus, MessageSource, Run, RunId, RunPolicy,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::Orchestrator;

/// Converts a configured timeout in minutes to a finite, non-negative duration, clamping
/// NaN, negative, or out-of-range values before casting to `i64`.
pub(crate) fn ask_timeout_duration(minutes: f64) -> chrono::Duration {
    // 100 years in milliseconds: well within both `i64` and `DateTime<Utc>` bounds.
    const MAX_MS: f64 = 100.0 * 365.0 * 24.0 * 60.0 * 60_000.0;
    let ms = minutes * 60_000.0;
    if ms.is_nan() || ms <= 0.0 {
        return chrono::Duration::zero();
    }
    let clamped = if ms.is_infinite() || ms > MAX_MS {
        MAX_MS
    } else {
        ms
    };
    chrono::Duration::milliseconds(clamped.round() as i64)
}

fn item_id(prefix: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}-{}", &id[..10])
}

impl Orchestrator {
    /// The policy that applies to `agent`: its run's, else the defaults.
    async fn policy_for(&self, agent: AgentId) -> Result<(Option<Run>, RunPolicy), CoreError> {
        Ok(match self.run_of(agent).await? {
            Some((run, _)) => {
                let policy = run.config.policy.clone();
                (Some(run), policy)
            }
            None => (None, RunPolicy::default()),
        })
    }

    pub(crate) async fn human_ask(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            text: String,
            #[serde(default)]
            options: Vec<String>,
            #[serde(default)]
            default: Option<String>,
            #[serde(default)]
            task: Option<String>,
        }
        let a: A = crate::tools::args(input)?;
        let (run, policy) = self.policy_for(caller.id).await?;
        if policy.human_ask == AskPolicy::Deny {
            return Err(CoreError::Conflict(
                "this run does not ask the person: decide yourself and say why in your report"
                    .into(),
            ));
        }
        let timeout_at = (policy.human_ask == AskPolicy::Timeout)
            .then(|| Utc::now() + ask_timeout_duration(policy.ask_timeout_minutes));
        let default = a.default.or_else(|| a.options.first().cloned());
        if timeout_at.is_some() && default.is_none() {
            return Err(CoreError::Conflict(format!(
                "questions in this run fall back to their default after {} minutes: give options or a default",
                policy.ask_timeout_minutes
            )));
        }
        let task_id = match &a.task {
            Some(key) => Some(self.find_task(caller, key).await?.id),
            None => None,
        };
        // A retried ask (same open question) is the same question.
        if let Some(same) = self
            .store()
            .list_human_items(true)
            .await?
            .into_iter()
            .find(|i| {
                i.from == caller.id
                    && i.text == a.text
                    && i.kind == HumanItemKind::Question
                    && i.action.is_none()
            })
        {
            return Ok(json!({ "question_id": same.id, "repeated": true }));
        }
        let item = HumanItem {
            id: item_id("q"),
            detail: None,
            kind: HumanItemKind::Question,
            from: caller.id,
            run_id: run.as_ref().map(|r| r.id),
            task_id,
            text: a.text,
            options: a.options,
            default,
            timeout_at,
            status: HumanItemStatus::Open,
            answer: None,
            answered_at: None,
            action: None,
            created_at: Utc::now(),
        };
        self.store().put_human_item(&item).await?;
        self.publish(EventKind::HumanAsked { item: item.clone() })
            .await;
        let next = match timeout_at {
            Some(at) => format!(
                "End your turn. The answer arrives as a message; without one by {} the default ({}) is used and you are told so.",
                at.to_rfc3339(),
                item.default.as_deref().unwrap_or_default()
            ),
            None => "End your turn; the answer arrives as a message.".to_owned(),
        };
        Ok(json!({ "question_id": item.id, "next": next }))
    }

    pub(crate) async fn human_notify(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            text: String,
            #[serde(default)]
            task: Option<String>,
        }
        let a: A = crate::tools::args(input)?;
        let (run, _) = self.policy_for(caller.id).await?;
        let task_id = match &a.task {
            Some(key) => Some(self.find_task(caller, key).await?.id),
            None => None,
        };
        let item = HumanItem {
            id: item_id("n"),
            detail: None,
            kind: HumanItemKind::Notice,
            from: caller.id,
            run_id: run.map(|r| r.id),
            task_id,
            text: a.text,
            options: Vec::new(),
            default: None,
            timeout_at: None,
            status: HumanItemStatus::Open,
            answer: None,
            answered_at: None,
            action: None,
            created_at: Utc::now(),
        };
        self.store().put_human_item(&item).await?;
        self.publish(EventKind::HumanAsked { item: item.clone() })
            .await;
        Ok(json!({ "notice_id": item.id }))
    }

    /// The person's answer. Answering a question that already fell back to its default
    /// tells the agent that the person decided otherwise.
    pub async fn answer_human(&self, id: &str, answer: String) -> Result<HumanItem, CoreError> {
        // Read under the card's lock: a second 开始 that arrived while the first was
        // starting the run finds the card answered.
        let _card = self.lock_card(id).await;
        let mut item = match self.store().get_human_item(id).await {
            Ok(item) => item,
            Err(error) => {
                self.fail_approval_waiter(id);
                return Err(error);
            }
        };
        if item.kind != HumanItemKind::Question {
            return Err(CoreError::Conflict(format!(
                "{id} is a notice, not a question"
            )));
        }
        if item.action == Some(HumanAction::Approval) {
            return self.answer_approval_locked(item, Some(&answer)).await;
        }
        let previous = item.status;
        if !matches!(previous, HumanItemStatus::Open | HumanItemStatus::Defaulted) {
            return Err(CoreError::Conflict(format!("{id} is already answered")));
        }
        if item.action == Some(HumanAction::Work) {
            return Err(CoreError::Conflict("this historical proposal cannot start a work group".into()));
        }
        let default = item.answer.clone();
        item.status = HumanItemStatus::Answered;
        item.answer = Some(answer.clone());
        item.answered_at = Some(Utc::now());
        self.store().put_human_item(&item).await?;
        self.publish(EventKind::HumanAnswered { item: item.clone() })
            .await;

        let text = if previous == HumanItemStatus::Defaulted {
            format!(
                "The person has now answered your question {id} (you went ahead with the default \"{}\"): {answer}",
                default.clone().unwrap_or_default()
            )
        } else {
            format!(
                "The person answered your question {id} (\"{}\"): {answer}",
                item.text
            )
        };
        let source = MessageSource::Answer {
            question_id: item.id.clone(),
            question: item.text.clone(),
            answer,
            defaulted: if previous == HumanItemStatus::Defaulted {
                default
            } else {
                None
            },
        };
        self.tell(item.from, source, text).await;
        Ok(item)
    }

    pub async fn dismiss_human(&self, id: &str) -> Result<(), CoreError> {
        let _card = self.lock_card(id).await;
        let mut item = match self.store().get_human_item(id).await {
            Ok(item) => item,
            Err(error) => {
                self.fail_approval_waiter(id);
                return Err(error);
            }
        };
        if item.action == Some(HumanAction::Approval) {
            return self.answer_approval_locked(item, None).await.map(|_| ());
        }
        if item.status == HumanItemStatus::Answered {
            return Err(CoreError::Conflict(format!("{id} is already answered")));
        }
        if item.status != HumanItemStatus::Open {
            return Ok(());
        }
        item.status = HumanItemStatus::Dismissed;
        // When it was decided, for the chat's record of a Work that did not start.
        item.answered_at = Some(Utc::now());
        self.store().put_human_item(&item).await?;
        self.publish(EventKind::HumanDismissed { id: id.to_owned() })
            .await;
        Ok(())
    }

    /// Questions past their timeout take their default answer.
    pub(crate) async fn expire_questions(&self) -> Result<(), CoreError> {
        self.reconcile_approvals().await?;
        for snapshot in self.store().list_human_items(true).await? {
            if snapshot.action == Some(HumanAction::Approval) {
                continue;
            }
            let _card = self.lock_card(&snapshot.id).await;
            let mut item = self.store().get_human_item(&snapshot.id).await?;
            let now = Utc::now();
            if item.kind != HumanItemKind::Question
                || item.status != HumanItemStatus::Open
                || item.timeout_at.is_none_or(|at| at > now)
            {
                continue;
            }
            item.status = HumanItemStatus::Defaulted;
            item.answer = item.default.clone();
            item.answered_at = Some(now);
            self.store().put_human_item(&item).await?;
            self.publish(EventKind::HumanAnswered { item: item.clone() })
                .await;
            let text = format!(
                "No answer to your question {} in time; go ahead with the default: {}",
                item.id,
                item.default.as_deref().unwrap_or("(none)")
            );
            self.tell(item.from, MessageSource::Notice, text).await;
        }
        Ok(())
    }

    /// Every answer in the run that was a default rather than the person's choice.
    pub(crate) async fn defaulted_decisions(
        &self,
        run: RunId,
    ) -> Result<Vec<HumanItem>, CoreError> {
        Ok(self
            .store()
            .list_human_items(false)
            .await?
            .into_iter()
            .filter(|i| i.run_id == Some(run) && i.status == HumanItemStatus::Defaulted)
            .collect())
    }

    async fn tell(&self, agent: AgentId, from: MessageSource, text: String) {
        let host = self.host.clone();
        tokio::spawn(async move {
            if let Err(err) = host
                .send_envelope(agent, Envelope::new(from, text), false)
                .await
            {
                tracing::warn!(%agent, error = %err, "cannot deliver an answer");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::ask_timeout_duration;

    #[test]
    fn ask_timeout_duration_clamps_non_finite_negative_and_overflow() {
        assert_eq!(ask_timeout_duration(f64::NAN), chrono::Duration::zero());
        assert_eq!(
            ask_timeout_duration(f64::NEG_INFINITY),
            chrono::Duration::zero()
        );
        assert_eq!(ask_timeout_duration(-5.0), chrono::Duration::zero());
        assert_eq!(ask_timeout_duration(0.0), chrono::Duration::zero());
        assert_eq!(
            ask_timeout_duration(0.5),
            chrono::Duration::milliseconds(30_000)
        );
        assert_eq!(ask_timeout_duration(30.0), chrono::Duration::minutes(30));
        let max = chrono::Duration::days(100 * 365);
        assert_eq!(ask_timeout_duration(f64::INFINITY), max);
        assert_eq!(ask_timeout_duration(1e30), max);
        assert_eq!(ask_timeout_duration(f64::MAX), max);
    }
}
