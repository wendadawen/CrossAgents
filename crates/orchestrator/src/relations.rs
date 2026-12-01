//! Who an agent is now, instead of its deprecated role: what it is doing (its claim).

use std::collections::HashMap;

use crossagents_core::{AgentId, AgentNow, CoreError, RunId, Store};

/// The relations of every agent in a list, each fact read once for the whole list.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Relations {
    pub now: HashMap<AgentId, AgentNow>,
}

impl Relations {
    /// Every agent's relations: one claims query and a run and task lookup per
    /// claim (there are few at a time).
    pub async fn of(store: &dyn Store) -> Result<Self, CoreError> {
        let mut now = HashMap::new();
        let mut titles: HashMap<RunId, String> = HashMap::new();
        for claim in store.list_claims(None).await? {
            let run_title = match titles.get(&claim.run_id) {
                Some(title) => title.clone(),
                None => {
                    let title = match store.get_run(claim.run_id).await {
                        Ok(run) => run.title,
                        Err(_) => claim.run_id.to_string(),
                    };
                    titles.insert(claim.run_id, title.clone());
                    title
                }
            };
            let task_key = match claim.task_id {
                Some(id) => store.get_task(id).await.ok().map(|t| t.key),
                None => None,
            };
            now.insert(
                claim.agent_id,
                AgentNow {
                    kind: claim.role.into(),
                    run_id: claim.run_id,
                    run_title,
                    task_key,
                },
            );
        }
        Ok(Self { now })
    }

    /// The facts of one agent, as the MCP tools show them.
    pub fn json(&self, agent: AgentId) -> serde_json::Value {
        serde_json::json!({
            "now": self.now.get(&agent),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use crossagents_core::{
        Agent,
        AgentClaim, ClaimRole, NowKind,
    };
    use crossagents_store_sqlite::SqliteStore;

    fn agent(name: &str) -> Agent {
        Agent {
            node: None,
            id: AgentId::new(),
            name_source: Default::default(),
            topic: None,
            archived_at: None,
            home: Default::default(),
            name: name.into(),
            plugin: "claude".into(),
            driver: None,
            model: None,
            role: Default::default(),
            cwd: ".".into(),
            config: serde_json::json!({}),
            status: crossagents_core::AgentStatus::Idle,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            profile: Default::default(),
        }
    }

    #[tokio::test]
    async fn relations_say_what_each_agent_does() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let first = agent("w-1");
        let bob = agent("Bob");
        for a in [&first, &bob] {
            store.insert_agent(a).await.unwrap();
        }

        let run = crossagents_core::RunId::new();
        store
            .claim_agent(&AgentClaim::new(
                first.id,
                run,
                None,
                ClaimRole::Reviewer,
                true,
            ))
            .await
            .unwrap();

        let rel = Relations::of(&store).await.unwrap();
        let now = &rel.now[&first.id];
        assert_eq!(now.kind, NowKind::Reviewing);
        assert_eq!(now.run_id, run);
        assert!(!rel.now.contains_key(&bob.id));
        assert!(rel.json(bob.id)["now"].is_null());
    }
}
