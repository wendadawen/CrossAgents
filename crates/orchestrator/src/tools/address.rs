//! Name or id resolution for one MCP tool argument.
//!
//! The caller hands in the only agents that argument may address. A name matches
//! case-insensitively, the way stored names do. Zero matches in scope is "not here".
//! More than one match in scope is refused. An id is the
//! agent itself and does not depend on the name still being the same.

use crossagents_core::{Agent, AgentId, CoreError};

/// What `raw` is inside `scope`, given agents the caller may not address.
#[derive(Debug)]
pub(crate) enum AddressMatch<'a> {
    One(&'a Agent),
    /// Nothing in `scope`. `outside` is set when the id or name is exactly one agent
    /// the caller is not allowed to address.
    OutOfScope {
        outside: Option<&'a Agent>,
    },
    Ambiguous {
        count: usize,
    },
}

/// An owned [`AddressMatch`], so the scope lists can be dropped.
pub(crate) enum Resolved {
    One(Agent),
    OutOfScope(Option<Agent>),
    Ambiguous(usize),
}

impl Resolved {
    pub(crate) fn into_agent(self, raw: &str, scope: &str) -> Result<Agent, CoreError> {
        match self {
            Self::One(agent) => Ok(agent),
            Self::OutOfScope(Some(agent)) => Err(CoreError::Conflict(format!(
                "{} is not in {scope}",
                agent.name
            ))),
            Self::OutOfScope(None) => Err(CoreError::NotFound {
                kind: "agent",
                id: raw.trim().to_owned(),
            }),
            Self::Ambiguous(count) => Err(CoreError::Conflict(format!(
                "{:?} names {count} agents in {scope}; pass an agent id",
                raw.trim()
            ))),
        }
    }
}

pub(crate) fn names_match(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

fn matching_names<'a>(raw: &str, agents: &'a [Agent]) -> Vec<&'a Agent> {
    let mut matches: Vec<&Agent> = agents
        .iter()
        .filter(|agent| names_match(&agent.name, raw))
        .collect();
    matches.sort_by_key(|agent| agent.id);
    matches.dedup_by_key(|agent| agent.id);
    matches
}

/// `raw` is an agent id or a display name. Ids win when the text is an id: a name is
/// never parsed as an id, and an id is never compared to names.
pub(crate) fn match_address<'a>(
    raw: &str,
    scope: &'a [Agent],
    outside: &'a [Agent],
) -> AddressMatch<'a> {
    let raw = raw.trim();
    if raw.is_empty() {
        return AddressMatch::OutOfScope { outside: None };
    }
    if let Ok(id) = raw.parse::<AgentId>() {
        if let Some(agent) = scope.iter().find(|agent| agent.id == id) {
            return AddressMatch::One(agent);
        }
        return AddressMatch::OutOfScope {
            outside: outside.iter().find(|agent| agent.id == id),
        };
    }
    match matching_names(raw, scope).as_slice() {
        [agent] => AddressMatch::One(*agent),
        [] => AddressMatch::OutOfScope {
            outside: match matching_names(raw, outside).as_slice() {
                [agent] => Some(*agent),
                _ => None,
            },
        },
        many => AddressMatch::Ambiguous { count: many.len() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn agent(name: &str) -> Agent {
        Agent {
            id: AgentId::new(),
            name: name.into(),
            name_source: Default::default(),
            plugin: "mock".into(),
            driver: None,
            model: None,
            home: Default::default(),
            cwd: Default::default(),
            config: serde_json::json!({}),
            status: crossagents_core::AgentStatus::Idle,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            topic: None,
            archived_at: None,
        }
    }

    #[test]
    fn a_name_or_id_resolves_only_inside_the_scope() {
        let rex = agent("Rex");
        let ada = agent("Ada");
        let scope = [rex.clone(), ada.clone()];
        assert_eq!(
            match match_address("rex", &scope, &[]) {
                AddressMatch::One(agent) => agent.id,
                other => panic!("{other:?}"),
            },
            rex.id
        );
        assert_eq!(
            match match_address(&ada.id.to_string(), &scope, &[]) {
                AddressMatch::One(agent) => agent.id,
                other => panic!("{other:?}"),
            },
            ada.id
        );
        assert!(matches!(
            match_address("nobody", &scope, &[]),
            AddressMatch::OutOfScope { outside: None }
        ));
        assert!(matches!(
            match_address("  ", &scope, &[]),
            AddressMatch::OutOfScope { outside: None }
        ));
    }

    #[test]
    fn names_are_unique_only_within_the_addressable_scope() {
        let rex = agent("Rex");
        let other = agent("Rex");
        let scope = [rex.clone()];
        let outside = [other.clone()];
        assert!(matches!(
            match_address("Rex", &scope, &outside),
            AddressMatch::One(agent) if agent.id == rex.id
        ));
        assert!(matches!(
            match_address(&other.id.to_string(), &scope, &outside),
            AddressMatch::OutOfScope { outside: Some(agent) } if agent.id == other.id
        ));
        assert!(matches!(
            match_address("Rex", &[], &[rex.clone(), other.clone()]),
            AddressMatch::OutOfScope { outside: None }
        ));
        assert!(matches!(
            match_address(" Rex ", &[rex.clone(), rex.clone()], &outside),
            AddressMatch::One(agent) if agent.id == rex.id
        ));

        let zed = agent("Zed");
        let zed_only = [zed.clone()];
        assert!(matches!(
            match_address("Zed", &scope, &zed_only),
            AddressMatch::OutOfScope { outside: Some(agent) } if agent.id == zed.id
        ));
        assert!(matches!(
            match_address(&zed.id.to_string(), &scope, &zed_only),
            AddressMatch::OutOfScope { outside: Some(agent) } if agent.id == zed.id
        ));

        let twin = agent("Rex");
        assert!(matches!(
            match_address("rex", &[rex, twin], &outside),
            AddressMatch::Ambiguous { count: 2 }
        ));
    }
}
