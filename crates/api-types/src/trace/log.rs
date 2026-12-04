use crossagents_core::Event;

fn date_of(name: &str) -> Option<chrono::NaiveDate> {
    let date = name.strip_prefix("events-")?.strip_suffix(".jsonl")?;
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// Every event of `logs/` in order (`events-*.jsonl`, oldest day first). Lines that do not
/// parse (one half-written by a running hub) are skipped.
pub fn read_log(dir: &std::path::Path) -> std::io::Result<Vec<Event>> {
    let mut files: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            date_of(&name).map(|date| (date, e.path()))
        })
        .collect();
    files.sort();
    let mut events = Vec::new();
    for (_, path) in files {
        let text = std::fs::read_to_string(path)?;
        events.extend(
            text.lines()
                .filter_map(|line| serde_json::from_str::<Event>(line).ok()),
        );
    }
    events.sort_by_key(|e| e.seq);
    Ok(events)
}
