use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use crossagents_core::{RequestUsage, SessionUsage, TokenTotals};
use serde_json::Value;

/// Transcripts: `projects/<directory>/<session id>.jsonl`.
pub(super) fn transcript_files(home: &Path) -> Vec<PathBuf> {
    let Ok(projects) = std::fs::read_dir(home.join("projects")) else {
        return Vec::new();
    };
    projects
        .flatten()
        .filter_map(|dir| std::fs::read_dir(dir.path()).ok())
        .flat_map(|files| files.flatten().map(|f| f.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect()
}

/// Token use of one transcript. Each model call's usage (`providerData.rawUsage`, in the
/// OpenAI shape, plus the `credit` it cost) is repeated on every line the call produced, so
/// it counts once per `providerData.messageId`.
pub(super) fn scan_transcript(path: &Path) -> Option<SessionUsage> {
    let file = std::fs::File::open(path).ok()?;
    let mut started_at: Option<DateTime<Utc>> = None;
    let mut model = None;
    // Per call: when the line was written, the model it used and its usage.
    let mut calls: HashMap<String, (DateTime<Utc>, Option<String>, Value)> = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let at = entry
            .get("timestamp")
            .and_then(Value::as_i64)
            .and_then(DateTime::from_timestamp_millis);
        if started_at.is_none() {
            started_at = at;
        }
        let Some(provider) = entry.get("providerData") else {
            continue;
        };
        let asked = provider
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if model.is_none() {
            model = asked.clone();
        }
        if let (Some(id), Some(usage)) = (
            provider.get("messageId").and_then(Value::as_str),
            provider.get("rawUsage"),
        ) {
            let at = at.or(started_at).unwrap_or_default();
            calls.insert(id.to_owned(), (at, asked, usage.clone()));
        }
    }
    if calls.is_empty() {
        return None;
    }
    let mut totals = TokenTotals {
        sessions: 1,
        ..TokenTotals::default()
    };
    let mut requests = Vec::with_capacity(calls.len());
    for (at, asked, usage) in calls.into_values() {
        let mut call = TokenTotals::default();
        let num = |pointer: &str| usage.pointer(pointer).and_then(Value::as_u64).unwrap_or(0);
        call.input_tokens += num("/prompt_tokens");
        call.cached_input_tokens += num("/prompt_tokens_details/cached_tokens");
        call.output_tokens += num("/completion_tokens");
        call.reasoning_output_tokens += num("/completion_tokens_details/reasoning_tokens");
        call.credits += usage.get("credit").and_then(Value::as_f64).unwrap_or(0.0);
        totals.input_tokens += call.input_tokens;
        totals.cached_input_tokens += call.cached_input_tokens;
        totals.output_tokens += call.output_tokens;
        totals.reasoning_output_tokens += call.reasoning_output_tokens;
        totals.credits += call.credits;
        requests.push(RequestUsage {
            at,
            model: asked.clone().or_else(|| model.clone()),
            totals: call,
        });
    }
    requests.sort_by_key(|r| r.at);
    Some(SessionUsage {
        session_id: path.file_stem()?.to_string_lossy().into_owned(),
        started_at: started_at.unwrap_or_default(),
        model,
        // Transcripts do not say who started the session.
        originator: None,
        totals,
        requests,
    })
}
