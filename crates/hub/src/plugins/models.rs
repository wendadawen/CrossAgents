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
use crossagents_plugins::api_discovery::is_cross_protocol_mismatch;

use crate::accounts::Accounts;

pub(crate) struct ModelChoice {
    path: PathBuf,
    selections: RwLock<BTreeMap<String, ModelSelection>>,
    write_lock: std::sync::Mutex<()>,
}

impl ModelChoice {
    /// Reads `path`; a missing or unreadable file means every model is offered (`All`).
    pub(crate) fn load(path: PathBuf) -> Self {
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
            write_lock: std::sync::Mutex::new(()),
        }
    }

    /// The selection configured for `plugin` (defaults to [`ModelSelection::All`]).
    #[cfg(test)]
    pub(crate) fn selection(&self, plugin: &str) -> ModelSelection {
        crate::read_unpoisoned(&self.selections)
            .get(plugin)
            .cloned()
            .unwrap_or(ModelSelection::All)
    }

    /// Updates which models `plugin` offers. Deduplicates `Selected`, normalizes an empty
    /// `Selected` to `None`, and removes the entry for `All`.
    pub(crate) fn set_selection(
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

        let _write = crate::lock_unpoisoned(&self.write_lock);
        let text = {
            let selections = crate::read_unpoisoned(&self.selections);
            let mut next = selections.clone();
            next.insert(plugin.to_owned(), normalized.clone());
            serde_json::to_string_pretty(&next).map_err(|e| CoreError::Storage(e.to_string()))?
        };
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        crate::paths::write_atomic(&self.path, text.as_bytes()).map_err(|e| {
            CoreError::Storage(format!("cannot write {}: {e}", self.path.display()))
        })?;
        crate::write_unpoisoned(&self.selections).insert(plugin.to_owned(), normalized);
        Ok(())
    }

    /// `all` narrowed by the selection for `plugin`, preserving `all`'s order.
    #[cfg(test)]
    pub(crate) fn filter(&self, plugin: &str, all: Vec<String>) -> Vec<String> {
        match self.selection(plugin) {
            ModelSelection::All => all,
            ModelSelection::None => Vec::new(),
            ModelSelection::Selected(picked) => {
                all.into_iter().filter(|m| picked.contains(m)).collect()
            }
        }
    }

    /// Computes the effective selection for `plugin` over `all`:
    /// - Explicitly saved choices in `models.json` are always honored verbatim.
    /// - When no explicit choice is stored yet, cross-protocol mismatched relay models
    ///   (e.g. `gpt-*` under `claude`, or `claude-*` under `codex`) are excluded by default
    ///   unless the user manually listed them in `api.models` (`manual`).
    pub(crate) fn effective_selection(
        &self,
        plugin: &str,
        all: &[String],
        manual: &HashSet<String>,
    ) -> ModelSelection {
        if let Some(explicit) = crate::read_unpoisoned(&self.selections)
            .get(plugin)
            .cloned()
        {
            return explicit;
        }
        let has_mismatched = all
            .iter()
            .any(|id| is_cross_protocol_mismatch(plugin, id) && !manual.contains(id));
        if !has_mismatched {
            return ModelSelection::All;
        }
        let compatible: Vec<String> = all
            .iter()
            .filter(|id| !is_cross_protocol_mismatch(plugin, id) || manual.contains(*id))
            .cloned()
            .collect();
        if compatible.is_empty() {
            ModelSelection::None
        } else {
            ModelSelection::Selected(compatible)
        }
    }

    /// `all` narrowed by [`Self::effective_selection`], preserving `all`'s order.
    pub(crate) fn filter_with_defaults(
        &self,
        plugin: &str,
        all: Vec<String>,
        manual: &HashSet<String>,
    ) -> Vec<String> {
        match self.effective_selection(plugin, &all, manual) {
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
pub(crate) async fn available(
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

        // Setting back to All persists `All` and reloads as `All`.
        reloaded_none
            .set_selection("codebuddy", ModelSelection::All)
            .unwrap();
        assert_eq!(
            ModelChoice::load(path).selection("codebuddy"),
            ModelSelection::All
        );
    }

    #[test]
    fn relay_cross_protocol_models_are_excluded_by_default_unless_manual_or_explicitly_toggled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        let choice = ModelChoice::load(path.clone());
        let relay_all = vec!["claude-sonnet-4".to_owned(), "gpt-5".to_owned()];

        // Default (no entry in models.json, no manual api.models): `gpt-5` excluded under `claude`.
        let no_manual = HashSet::new();
        assert_eq!(
            choice.effective_selection("claude", &relay_all, &no_manual),
            ModelSelection::Selected(vec!["claude-sonnet-4".to_owned()])
        );
        assert_eq!(
            choice.filter_with_defaults("claude", relay_all.clone(), &no_manual),
            ["claude-sonnet-4"]
        );

        // Symmetric check for `codex` with `claude-*` models.
        let codex_all = vec!["gpt-5.2-codex".to_owned(), "claude-sonnet-4".to_owned()];
        assert_eq!(
            choice.filter_with_defaults("codex", codex_all.clone(), &no_manual),
            ["gpt-5.2-codex"]
        );

        // Manual `api.models` listing `gpt-5` honors it by default.
        let manual = HashSet::from(["gpt-5".to_owned()]);
        assert_eq!(
            choice.effective_selection("claude", &relay_all, &manual),
            ModelSelection::All
        );
        assert_eq!(
            choice.filter_with_defaults("claude", relay_all.clone(), &manual),
            ["claude-sonnet-4", "gpt-5"]
        );

        // Explicitly toggling `gpt-5` ON via `set_selection` (`Selected` or `All`) honors it even
        // without manual `api.models`, and persists across reload.
        choice
            .set_selection(
                "claude",
                ModelSelection::Selected(vec!["claude-sonnet-4".into(), "gpt-5".into()]),
            )
            .unwrap();
        let reloaded = ModelChoice::load(path.clone());
        assert_eq!(
            reloaded.filter_with_defaults("claude", relay_all.clone(), &no_manual),
            ["claude-sonnet-4", "gpt-5"]
        );

        // Clicking "Enable All" (`ModelSelection::All`) also persists and keeps `gpt-5` enabled.
        reloaded
            .set_selection("claude", ModelSelection::All)
            .unwrap();
        let reloaded_all = ModelChoice::load(path);
        assert_eq!(
            reloaded_all.effective_selection("claude", &relay_all, &no_manual),
            ModelSelection::All
        );
        assert_eq!(
            reloaded_all.filter_with_defaults("claude", relay_all, &no_manual),
            ["claude-sonnet-4", "gpt-5"]
        );
    }
}
