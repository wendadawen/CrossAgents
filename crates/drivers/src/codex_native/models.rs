use std::path::Path;

use serde_json::Value;

/// The models Codex offers in its picker, from the `models_cache.json` it keeps in `home`,
/// in its priority order.
pub fn cached_models(home: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(home.join("models_cache.json")) else {
        return Vec::new();
    };
    let Ok(cache) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let mut models: Vec<(i64, String)> = cache["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["visibility"].as_str() == Some("list"))
        .filter_map(|m| {
            Some((
                m["priority"].as_i64().unwrap_or(i64::MAX),
                m["slug"].as_str()?.to_owned(),
            ))
        })
        .collect();
    models.sort();
    models.into_iter().map(|(_, slug)| slug).collect()
}

/// Reasoning effort levels from one `models_cache.json` entry's `supported_reasoning_levels`.
/// `None` when the cache entry omits the field (older caches), so the plugin's default applies.
pub fn parse_model_efforts(entry: &serde_json::Value) -> Option<Vec<String>> {
    let arr = entry.get("supported_reasoning_levels")?.as_array()?;
    let mut levels = Vec::new();
    for item in arr {
        if let Some(effort) = item
            .get("effort")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let effort = effort.to_ascii_lowercase();
            if !levels.contains(&effort) {
                levels.push(effort);
            }
        }
    }
    Some(levels)
}

/// Speed tiers from one `models_cache.json` entry's `service_tiers` (Codex's Fast and
/// Ultrafast); empty when the model has none. The standard speed is not among them.
pub fn parse_model_speeds(entry: &serde_json::Value) -> Vec<crossagents_core::ModelSpeed> {
    let mut speeds: Vec<crossagents_core::ModelSpeed> = Vec::new();
    for item in entry
        .get("service_tiers")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = item
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if speeds.iter().any(|s| s.id == id) {
            continue;
        }
        let name = item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        speeds.push(crossagents_core::ModelSpeed {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }
    speeds
}

/// Reasoning effort levels `model` takes from `home/models_cache.json`, or `None` when
/// the cache does not declare them for `model`.
pub fn cached_model_efforts(home: &Path, model: &str) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(home.join("models_cache.json")).ok()?;
    let cache = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    cache["models"]
        .as_array()?
        .iter()
        .find(|m| m["slug"].as_str() == Some(model))
        .and_then(parse_model_efforts)
}
