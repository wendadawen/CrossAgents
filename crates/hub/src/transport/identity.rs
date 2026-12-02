//! Agent names: what people and teammates call an agent, separate from its id (what the hub
//! routes by) and its model (an attribute that can change). The hub makes up a name when none
//! is given, never reuses a taken one, and keeps vendor and model words out of the names it
//! makes up.

use crossagents_core::names::{self, model_words};
use crossagents_core::{CoreError, NameSource, Store, validate_agent_name};

/// The words of every model the plugins know: no made-up name may contain one.
pub(crate) fn denied_words(plugins: &crossagents_plugins::PluginRegistry) -> Vec<String> {
    let models: Vec<String> = plugins.defaults().iter().flat_map(|d| d.models()).collect();
    model_words(models.iter().map(String::as_str))
}

/// A free name: `wanted`, or a made-up one when none is wanted. A taken `wanted` gets an
/// ordinal (`wanted 2`, …) when `ordinal` (an agent recruiting); a person who typed the name
/// gets a conflict instead, so they choose.
pub(crate) async fn free_name(
    store: &dyn Store,
    wanted: Option<&str>,
    ordinal: bool,
    deny: &[String],
) -> Result<(String, NameSource), CoreError> {
    let names: Vec<String> = store
        .list_agents()
        .await?
        .into_iter()
        .map(|a| a.name)
        .collect();
    match wanted.map(str::trim).filter(|w| !w.is_empty()) {
        Some(wanted) => {
            validate_agent_name(wanted)?;
            let name = names::with_ordinal(wanted, &names);
            if !ordinal && name != wanted {
                return Err(CoreError::Conflict(format!(
                    "agent name {wanted:?} is already taken"
                )));
            }
            // An ordinal can push a long name over the limit.
            validate_agent_name(&name)?;
            Ok((name, NameSource::Chosen))
        }
        None => Ok((names::generate(&names, deny, seed()), NameSource::Generated)),
    }
}

fn seed() -> usize {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as usize)
}

