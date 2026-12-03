//! Name or id resolution for one MCP tool argument.
//!
//! The caller hands in the only agents that argument may address. A name matches
//! case-insensitively, the way stored names do. Zero matches is "not here". More
//! than one match is refused, so a repeated name is never guessed. An id is the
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
    let mut ids: Vec<AgentId> = scope
        .iter()
        .chain(outside.iter())
        .filter(|agent| names_match(&agent.name, raw))
        .map(|agent| agent.id)
        .collect();
    ids.sort();
    ids.dedup();
    match ids.as_slice() {
        [id] => {
            if let Some(agent) = scope.iter().find(|agent| agent.id == *id) {
                AddressMatch::One(agent)
            } else {
                AddressMatch::OutOfScope {
                    outside: outside.iter().find(|agent| agent.id == *id),
                }
            }
        }
        [] => AddressMatch::OutOfScope { outside: None },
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
    fn a_repeated_name_is_refused_and_someone_outside_the_scope_is_not_chosen() {
        let rex = agent("Rex");
        let other = agent("Rex");
        let scope = [rex.clone()];
        let outside = [other.clone()];
        assert!(matches!(
            match_address("Rex", &scope, &outside),
            AddressMatch::Ambiguous { count: 2 }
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
            match_address("rex", &[rex, twin], &[]),
            AddressMatch::Ambiguous { count: 2 }
        ));
    }
}
