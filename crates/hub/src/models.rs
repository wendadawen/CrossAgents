//! Which models the GUI offers per plugin, chosen on the settings page and kept in
//! `<home>/models.json` (`{ "<plugin>": { "mode": "none" | "selected", ... } }`).
//! A plugin without an entry offers every model it has (`ModelSelection::All`); the hub's
//! own choices (e.g. a worker's model) stay within it.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::RwLock;

use crossagents_api_types::ModelSelection;
use crossagents_core::CoreError;
use crossagents_plugins::PluginRegistry;

use crate::accounts::Accounts;

pub struct ModelChoice {
    path: PathBuf,
    selections: RwLock<BTreeMap<String, ModelSelection>>,
}

impl ModelChoice {
    /// Reads `path`; a missing or unreadable file means every model is offered (`All`).
    pub fn load(path: PathBuf) -> Self {
        let selections = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                tracing::warn!("ignoring {}: {err}", path.display());
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        Self {
            path,
            selections: RwLock::new(selections),
        }
    }

    /// The selection configured for `plugin` (defaults to [`ModelSelection::All`]).
    pub fn selection(&self, plugin: &str) -> ModelSelection {
        self.selections
            .read()
            .unwrap()
            .get(plugin)
            .cloned()
            .unwrap_or(ModelSelection::All)
    }

    /// Updates which models `plugin` offers. Deduplicates `Selected`, normalizes an empty
    /// `Selected` to `None`, and removes the entry for `All`.
    pub fn set_selection(
        &self,
        plugin: &str,
        selection: ModelSelection,
    ) -> Result<(), CoreError> {
        let normalized = match selection {
            ModelSelection::All => ModelSelection::All,
            ModelSelection::None => ModelSelection::None,
            ModelSelection::Selected(mut models) => {
                let mut seen = HashSet::new();
                models.retain(|m| seen.insert(m.clone()));
                if models.is_empty() {
                    ModelSelection::None
                } else {
                    ModelSelection::Selected(models)
                }
            }
        };

        let mut selections = self.selections.write().unwrap();
        let mut next = selections.clone();
        match normalized {
            ModelSelection::All => {
                next.remove(plugin);
            }
            other => {
                next.insert(plugin.to_owned(), other);
            }
        }
        let text =
            serde_json::to_string_pretty(&next).map_err(|e| CoreError::Storage(e.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, &self.path))
            .map_err(|e| {
                CoreError::Storage(format!("cannot write {}: {e}", self.path.display()))
            })?;
        *selections = next;
        Ok(())
    }

    /// `all` narrowed by the selection for `plugin`, preserving `all`'s order.
    pub fn filter(&self, plugin: &str, all: Vec<String>) -> Vec<String> {
        match self.selection(plugin) {
            ModelSelection::All => all,
            ModelSelection::None => Vec::new(),
            ModelSelection::Selected(picked) => {
                all.into_iter().filter(|m| picked.contains(m)).collect()
            }
        }
    }
}

/// Every model `plugin` can run: what its logins report, unless `config.toml` lists them;
/// its built-in list until a login has reported. Reads return the account cache at once;
/// independent background probes publish an account update when more models arrive.
pub async fn available(
    registry: &PluginRegistry,
    accounts: &Accounts,
    plugin: &str,
) -> Vec<String> {
    let builtin = registry.get(plugin).map(|d| d.models()).unwrap_or_default();
    if registry.models_pinned(plugin) {
        return builtin;
    }
    let reported = accounts.offered_models(plugin).await;
    if reported.is_empty() {
        builtin
    } else {
        reported
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_persist_and_filter_without_unexpected_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        let all = || vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];

        let choice = ModelChoice::load(path.clone());
        assert_eq!(choice.selection("codebuddy"), ModelSelection::All);
        assert_eq!(choice.filter("codebuddy", all()), all());

        choice
            .set_selection(
                "codebuddy",
                ModelSelection::Selected(vec!["c".into(), "a".into(), "a".into()]),
            )
            .unwrap();
        // Kept in `all`'s order, deduplicated.
        assert_eq!(choice.filter("codebuddy", all()), ["a", "c"]);
        assert_eq!(choice.filter("codex", all()), all());

        let again = ModelChoice::load(path.clone());
        assert_eq!(
            again.selection("codebuddy"),
            ModelSelection::Selected(vec!["c".into(), "a".into()])
        );
        // Selected models absent from `all` stay filtered out rather than falling back to all.
        assert!(again.filter("codebuddy", vec!["x".into()]).is_empty());

        // Empty Selected normalizes to None and never returns 409/Conflict.
        again
            .set_selection("codebuddy", ModelSelection::Selected(Vec::new()))
            .unwrap();
        assert_eq!(again.selection("codebuddy"), ModelSelection::None);
        assert!(again.filter("codebuddy", all()).is_empty());

        let reloaded_none = ModelChoice::load(path.clone());
        assert_eq!(reloaded_none.selection("codebuddy"), ModelSelection::None);
        assert!(reloaded_none.filter("codebuddy", all()).is_empty());

        // Setting back to All removes the entry.
        reloaded_none
            .set_selection("codebuddy", ModelSelection::All)
            .unwrap();
        assert_eq!(
            ModelChoice::load(path).selection("codebuddy"),
            ModelSelection::All
        );
    }
}
