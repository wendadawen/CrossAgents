use chrono::{DateTime, Utc};
use crossagents_core::{
    Agent, AgentKey, CoreError, Reminder, Watch, WatchOn, WatchTarget,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::Orchestrator;

impl Orchestrator {
    pub(crate) async fn remind_set(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            after_minutes: Option<f64>,
            #[serde(default)]
            at: Option<DateTime<Utc>>,
            note: String,
            #[serde(default)]
            task: Option<String>,
            #[serde(default)]
            only_if_open: bool,
        }
        let a: A = crate::tools::args(input)?;
        let requested = match (a.after_minutes, a.at) {
            (Some(m), None) if m > 0.0 => Utc::now() + chrono::Duration::seconds((m * 60.0) as i64),
            (None, Some(at)) => at,
            _ => {
                return Err(CoreError::Conflict(
                    "give exactly one of after_minutes (> 0) or at (RFC 3339)".into(),
                ));
            }
        };
        // A wait lasts at most `WAIT_MAX_DAYS`: longer is cut to that, and the
        // wake says the thing waited for did not happen instead of staying silent for weeks.
        let cap = Utc::now() + crate::watch::wait_max();
        let wait_expired = requested > cap;
        let due_at = if wait_expired { cap } else { requested };
        let existing = self.store().list_reminders(Some(caller.id)).await?;
        if existing.len() >= crossagents_core::notify::MAX_PER_AGENT {
            return Err(CoreError::Conflict(format!(
                "you already have {} reminders; cancel some first: {}",
                existing.len(),
                existing
                    .iter()
                    .map(|r| r.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let task = match &a.task {
            Some(key) => Some(self.find_task(caller, key).await?.id),
            None => None,
        };
        // The same reminder set twice (a retried call) is one reminder.
        if let Some(same) = existing.iter().find(|r| {
            r.note == a.note && r.task == task && (r.due_at - due_at).num_seconds().abs() < 60
        }) {
            return Ok(json!({ "reminder": same, "repeated": true }));
        }
        let reminder = Reminder {
            id: format!("r-{}", short_id()),
            owner: caller.id,
            due_at,
            note: a.note,
            task,
            only_if_open: a.only_if_open && task.is_some(),
            wait_expired,
            created_at: Utc::now(),
        };
        self.store().insert_reminder(&reminder).await?;
        Ok(json!({ "reminder": reminder }))
    }

    pub(crate) async fn remind_list(&self, caller: &Agent) -> Result<Value, CoreError> {
        Ok(json!({ "reminders": self.store().list_reminders(Some(caller.id)).await? }))
    }

    pub(crate) async fn remind_cancel(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            id: String,
        }
        let a: A = crate::tools::args(input)?;
        let mine = self.store().list_reminders(Some(caller.id)).await?;
        if !mine.iter().any(|r| r.id == a.id) {
            // Already gone (fired, or a retried cancel): nothing to do.
            return Ok(json!({ "cancelled": false, "repeated": true }));
        }
        self.store().delete_reminder(&a.id).await?;
        Ok(json!({ "cancelled": true }))
    }

    pub(crate) async fn watch_add(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            task: Option<String>,
            #[serde(default)]
            agent: Option<String>,
            #[serde(default)]
            on: Vec<WatchOn>,
        }
        let a: A = crate::tools::args(input)?;
        let target = match (a.task, a.agent) {
            (Some(task), None) => WatchTarget::Task {
                task_id: self.find_task(caller, &task).await?.id,
            },
            (None, Some(name)) => WatchTarget::Agent {
                agent_id: self.store().get_agent(&AgentKey::parse(&name)).await?.id,
            },
            _ => {
                return Err(CoreError::Conflict(
                    "give exactly one of task or agent".into(),
                ));
            }
        };
        let on = if a.on.is_empty() {
            vec![WatchOn::Any]
        } else {
            a.on
        };
        let existing = self.store().list_watches(Some(caller.id)).await?;
        if let Some(same) = existing.iter().find(|w| w.target == target && w.on == on) {
            return Ok(json!({ "watch": same, "repeated": true }));
        }
        if existing.len() >= crossagents_core::notify::MAX_PER_AGENT {
            return Err(CoreError::Conflict(format!(
                "you already watch {} things; remove some with watch_cancel first",
                existing.len()
            )));
        }
        let watch = Watch {
            id: format!("w-{}", short_id()),
            owner: caller.id,
            target,
            on,
            created_at: Utc::now(),
            // The default wait; a rule that never fires is woken once when it runs out.
            expires_at: None,
            chain: 0,
            health: crossagents_core::Health::default(),
        };
        self.store().insert_watch(&watch).await?;
        Ok(json!({ "watch": watch }))
    }

    pub(crate) async fn watch_list(&self, caller: &Agent) -> Result<Value, CoreError> {
        Ok(json!({ "watches": self.store().list_watches(Some(caller.id)).await? }))
    }

    pub(crate) async fn watch_cancel(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            id: String,
        }
        let a: A = crate::tools::args(input)?;
        let mine = self.store().list_watches(Some(caller.id)).await?;
        if !mine.iter().any(|w| w.id == a.id) {
            return Ok(json!({ "cancelled": false, "repeated": true }));
        }
        self.store().delete_watch(&a.id).await?;
        Ok(json!({ "cancelled": true }))
    }
}

fn short_id() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    id[..10].to_owned()
}
