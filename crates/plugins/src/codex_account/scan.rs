use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use crossagents_core::{RequestUsage, SessionUsage, TokenTotals};
use serde_json::Value;

use super::parse_time;

/// What one session log says.
pub(super) struct Scanned {
    pub(super) usage: Option<SessionUsage>,
    /// The last `rate_limits` snapshot and when it was taken.
    pub(super) limits: Option<(DateTime<Utc>, Value)>,
}

/// Fields collected from session-log lines; later lines overwrite earlier ones.
#[derive(Default)]
struct Fields {
    session_id: Option<String>,
    started_at: Option<DateTime<Utc>>,
    originator: Option<String>,
    model: Option<String>,
    totals: Option<TokenTotals>,
    limits: Option<(DateTime<Utc>, Value)>,
}

impl Fields {
    fn read(&mut self, line: &str) {
        self.read_line(line, true, |_, _, _| {});
    }

    fn read_line(
        &mut self,
        line: &str,
        capture_limits: bool,
        mut on_tokens: impl FnMut(Option<DateTime<Utc>>, Option<&str>, &TokenTotals),
    ) {
        // Cheap filter: almost every line is conversation content.
        let interesting = line.contains("\"session_meta\"")
            || line.contains("\"turn_context\"")
            || line.contains("\"token_count\"");
        if !interesting {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let payload = &v["payload"];
        match (v["type"].as_str(), payload["type"].as_str()) {
            (Some("session_meta"), _) => {
                self.session_id = payload["id"].as_str().map(str::to_owned);
                self.started_at =
                    parse_time(&payload["timestamp"]).or_else(|| parse_time(&v["timestamp"]));
                self.originator = payload["originator"].as_str().map(str::to_owned);
            }
            (Some("turn_context"), _) => {
                if let Some(m) = payload["model"].as_str() {
                    self.model = Some(m.to_owned());
                }
            }
            (Some("event_msg"), Some("token_count")) => {
                let at = parse_time(&v["timestamp"]);
                let t = &payload["info"]["total_token_usage"];
                if t.is_object() {
                    let running = TokenTotals {
                        sessions: 1,
                        input_tokens: t["input_tokens"].as_u64().unwrap_or(0),
                        cached_input_tokens: t["cached_input_tokens"].as_u64().unwrap_or(0),
                        output_tokens: t["output_tokens"].as_u64().unwrap_or(0),
                        reasoning_output_tokens: t["reasoning_output_tokens"].as_u64().unwrap_or(0),
                        credits: 0.0,
                    };
                    on_tokens(at, self.model.as_deref(), &running);
                    self.totals = Some(running);
                }
                if capture_limits
                    && payload["rate_limits"].is_object()
                    && let Some(at) = at
                {
                    self.limits = Some((at, payload["rate_limits"].clone()));
                }
            }
            _ => {}
        }
    }

    fn into_usage(self, requests: Vec<RequestUsage>) -> Option<SessionUsage> {
        Some(SessionUsage {
            session_id: self.session_id?,
            started_at: self.started_at?,
            model: self.model,
            originator: self.originator,
            totals: self.totals.unwrap_or(TokenTotals {
                sessions: 1,
                ..Default::default()
            }),
            requests,
        })
    }
}

/// Files up to this size are read whole.
pub(super) const SMALL_FILE: u64 = 5 << 20;
/// Session metadata is at the very start of a log.
const HEAD_BYTES: u64 = 1 << 20;
/// Tail windows tried, in order, to find the last token count of a big log.
const TAIL_WINDOWS: [u64; 3] = [4 << 20, 16 << 20, 64 << 20];

/// Lines of `file` from byte `start` up to `end`, skipping a partial first line.
fn lines_between(file: &std::fs::File, start: u64, end: u64, fields: &mut Fields) {
    use std::io::{Read, Seek, SeekFrom};
    let mut reader = BufReader::new(file);
    if reader.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    let mut lines = BufReader::new(reader.take(end - start)).lines();
    if start > 0 {
        let _ = lines.next(); // starts mid-line
    }
    for line in lines.map_while(Result::ok) {
        fields.read(&line);
    }
}

/// Reads what a session log says. Logs can be gigabytes, so big ones are read only at the
/// start (session metadata) and the end (the cumulative token count is the last one).
pub(super) fn scan_file(path: &Path) -> Scanned {
    let mut out = Scanned {
        usage: None,
        limits: None,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return out;
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut fields = Fields::default();
    if len <= SMALL_FILE {
        lines_between(&file, 0, len, &mut fields);
    } else {
        lines_between(&file, 0, HEAD_BYTES, &mut fields);
        for window in TAIL_WINDOWS {
            let mut tail = Fields::default();
            lines_between(&file, len.saturating_sub(window), len, &mut tail);
            if tail.totals.is_some() || window >= len {
                fields.totals = tail.totals;
                fields.limits = tail.limits;
                fields.model = tail.model.or(fields.model);
                break;
            }
        }
    }
    out.limits = fields.limits.take();
    out.usage = fields.into_usage(Vec::new());
    out
}

/// The whole log, with each request timed. Codex reports `token_count` after every request
/// with the session's running totals, so the step from one report to the next is that
/// request's use; the report's own timestamp is when it finished. Unlike [`scan_file`] this
/// reads big logs to the end, so it is only used where every request is wanted.
pub(super) fn scan_requests(path: &Path) -> Option<SessionUsage> {
    let file = std::fs::File::open(path).ok()?;
    let mut fields = Fields::default();
    let mut previous = TokenTotals::default();
    let mut requests = Vec::new();
    // These logs run to hundreds of megabytes, so the line buffer is reused and only the
    // few lines that carry session metadata or a token count are parsed.
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        fields.read_line(text, false, |at, current_model, running| {
            let call = TokenTotals {
                sessions: 0,
                input_tokens: running.input_tokens.saturating_sub(previous.input_tokens),
                cached_input_tokens: running
                    .cached_input_tokens
                    .saturating_sub(previous.cached_input_tokens),
                output_tokens: running.output_tokens.saturating_sub(previous.output_tokens),
                reasoning_output_tokens: running
                    .reasoning_output_tokens
                    .saturating_sub(previous.reasoning_output_tokens),
                credits: 0.0,
            };
            previous = running.clone();
            // A report that adds nothing repeats an earlier one: not a request of its own.
            let used = call.input_tokens
                + call.cached_input_tokens
                + call.output_tokens
                + call.reasoning_output_tokens;
            if used > 0
                && let Some(at) = at
            {
                requests.push(RequestUsage {
                    at,
                    model: current_model.map(str::to_owned),
                    totals: call,
                });
            }
        });
    }
    requests.sort_by_key(|r| r.at);
    fields.into_usage(requests)
}

/// Every `rollout-*.jsonl` under `sessions/` and `archived_sessions/`.
pub(super) fn session_files(home: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
            {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&home.join("sessions"), &mut files);
    walk(&home.join("archived_sessions"), &mut files);
    files
}

/// The newest file's rate-limit snapshot, scanning from the most recently modified.
pub(super) fn latest_snapshot(home: &Path) -> Option<(DateTime<Utc>, Value)> {
    let mut files: Vec<(SystemTime, PathBuf)> = session_files(home)
        .into_iter()
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    files.iter().take(20).find_map(|(_, p)| scan_file(p).limits)
}
