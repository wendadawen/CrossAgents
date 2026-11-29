//! The best-known context window for a model, by its name, for drivers whose CLI does not say
//! it up front (docs/design/v4 第 16 点): Antigravity never does, Claude Code only in a turn's
//! `result`, Cursor not at all. Without a window the GUI cannot draw the context ring, so a
//! session's first turn (and every turn after a restart or a resume) showed none until it
//! ended. `None` when the model family is unknown, so the UI does not make a percentage up.

/// Best-known context window (in tokens) for a model slug or a CLI's alias (`opus`,
/// `sonnet[1m]`), or `None` when the family is unknown.
pub fn context_window_for(model: Option<&str>) -> Option<u64> {
    let m = model?.trim().to_ascii_lowercase();
    if m.is_empty() || m == "auto" || m == "default" {
        return None;
    }
    if m.contains("gemini") {
        return Some(1_000_000);
    }
    if m.contains("claude") || m.contains("opus") || m.contains("sonnet") || m.contains("haiku") {
        return Some(if m.contains("1m") { 1_000_000 } else { 200_000 });
    }
    if m.starts_with("gpt-4.1") {
        return Some(1_000_000);
    }
    if m.starts_with("gpt-5") || m.contains("codex") {
        return Some(272_000);
    }
    if m.starts_with("gpt-oss-") {
        return Some(128_000);
    }
    if m.starts_with("o3") || m.starts_with("o4") || m.starts_with("gpt-4") {
        return Some(200_000);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_families_have_a_window() {
        assert_eq!(context_window_for(Some("claude-opus-5-5")), Some(200_000));
        assert_eq!(context_window_for(Some("opus")), Some(200_000));
        assert_eq!(context_window_for(Some("sonnet[1m]")), Some(1_000_000));
        assert_eq!(context_window_for(Some("gpt-5.2-codex")), Some(272_000));
        assert_eq!(context_window_for(Some("auto")), None);
        assert_eq!(context_window_for(Some("composer-2")), None);
        assert_eq!(context_window_for(None), None);
    }
}
