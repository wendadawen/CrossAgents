use crossagents_core::{TokenUsage, ToolDetail};

use super::wire;

/// Token tracking for one driver session.
///
/// Empirically verified on `agy 1.5.14`:
/// - `input_tokens` and `total_tokens` exclude `cache_read_tokens`; the full prompt size of a
///   step is `input_tokens + cache_read_tokens`, and `thinking_tokens` is a subset of
///   `output_tokens`.
/// - `result.usage` is cumulative across the entire conversation lifetime, even across
///   `--conversation <id>` resumes. A driver session must report tokens starting from 0 for its
///   own lifetime (`crates/hub/src/usage.rs`), so resumed sessions rebase `result.usage` on the
///   first result using the steps observed during that turn.
#[derive(Default)]
pub(super) struct UsageTracker {
    /// Cumulative tokens for this driver session, starting from 0.
    totals: TokenUsage,
    /// Step-level raw usage accumulated during the current turn (for rebasing on resume).
    turn_steps: wire::Usage,
    /// Conversation-lifetime usage before this driver session started (`Some` once established).
    result_baseline: Option<wire::Usage>,
    /// Single-step prompt + output context size from the latest `step_update.usage`.
    context_used: u64,
}

impl UsageTracker {
    pub(super) fn new(resumed: bool) -> Self {
        Self {
            result_baseline: (!resumed).then(wire::Usage::default),
            ..Self::default()
        }
    }

    pub(super) fn start_turn(&mut self) {
        self.turn_steps = wire::Usage::default();
    }

    /// Full prompt tokens of one `agy` usage object (`input_tokens + cache_read_tokens`).
    fn full_input(u: wire::Usage) -> u64 {
        u.input.saturating_add(u.cache_read)
    }

    /// Context window occupancy of a single model step: prompt (uncached + cached) + output.
    fn step_context(u: wire::Usage) -> u64 {
        let prompt = Self::full_input(u);
        if prompt > 0 {
            prompt.saturating_add(u.output)
        } else {
            u.total
        }
    }

    fn add_raw(acc: &mut wire::Usage, delta: wire::Usage) {
        acc.input = acc.input.saturating_add(delta.input);
        acc.output = acc.output.saturating_add(delta.output);
        acc.thinking = acc.thinking.saturating_add(delta.thinking);
        acc.cache_read = acc.cache_read.saturating_add(delta.cache_read);
        acc.total = acc.total.saturating_add(delta.total);
    }

    fn sub_raw(lhs: wire::Usage, rhs: wire::Usage) -> wire::Usage {
        wire::Usage {
            input: lhs.input.saturating_sub(rhs.input),
            output: lhs.output.saturating_sub(rhs.output),
            thinking: lhs.thinking.saturating_sub(rhs.thinking),
            cache_read: lhs.cache_read.saturating_sub(rhs.cache_read),
            total: lhs.total.saturating_sub(rhs.total),
        }
    }

    /// Records one `step_update.usage` mid-turn and returns `(used, tokens)` for immediate UI
    /// updates.
    pub(super) fn on_step(&mut self, usage: wire::Usage) -> Option<(u64, TokenUsage)> {
        let step_ctx = Self::step_context(usage);
        if step_ctx == 0 && usage.output == 0 {
            return None;
        }
        Self::add_raw(&mut self.turn_steps, usage);
        if step_ctx > 0 {
            self.context_used = step_ctx;
        }
        let full_in = Self::full_input(usage);
        self.totals.input = self.totals.input.saturating_add(full_in);
        self.totals.cached_input = self.totals.cached_input.saturating_add(usage.cache_read);
        self.totals.output = self.totals.output.saturating_add(usage.output);
        self.totals.reasoning_output = self.totals.reasoning_output.saturating_add(usage.thinking);
        self.totals.total = self.totals.input.saturating_add(self.totals.output);
        self.totals.requests = Some(self.totals.requests.unwrap_or(0).saturating_add(1));
        Some((self.context_used, self.totals.clone()))
    }

    /// Reconciles the turn's `result.usage` against the session's running totals.
    pub(super) fn on_result(&mut self, usage: wire::Usage) -> (u64, TokenUsage) {
        let baseline = *self
            .result_baseline
            .get_or_insert_with(|| Self::sub_raw(usage, self.turn_steps));
        let rebased = Self::sub_raw(usage, baseline);
        let full_in = Self::full_input(rebased);
        let rebased_total = if full_in > 0 || rebased.output > 0 {
            full_in.saturating_add(rebased.output)
        } else {
            rebased.total
        };
        // Never go backwards relative to steps already emitted in this session.
        self.totals.input = self.totals.input.max(full_in);
        self.totals.cached_input = self.totals.cached_input.max(rebased.cache_read);
        self.totals.output = self.totals.output.max(rebased.output);
        self.totals.reasoning_output = self.totals.reasoning_output.max(rebased.thinking);
        self.totals.total = self
            .totals
            .total
            .max(rebased_total)
            .max(self.totals.input.saturating_add(self.totals.output));
        let used = if self.context_used > 0 {
            self.context_used
        } else {
            Self::step_context(rebased)
        };
        (used, self.totals.clone())
    }
}

/// The name the GUI uses for a tool's icon.
pub(super) fn tool_kind(name: &str) -> &'static str {
    match name {
        "run_command" => "execute",
        "write_file" | "edit_file" | "write_to_file" | "replace_file_content"
        | "multi_replace_file_content" => "edit",
        "read_file" | "list_directory" | "find_by_name" | "view_file" => "read",
        "search" | "grep_search" | "codebase_search" | "google_web_search" => "search",
        "web_fetch" | "browser_navigate" => "fetch",
        _ => "tool",
    }
}

fn param_str<'a>(info: Option<&'a wire::ToolInfo>, keys: &[&str]) -> Option<&'a str> {
    let params = info?.parameters.as_ref()?.as_object()?;
    keys.iter()
        .find_map(|key| params.get(*key).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn tool_title(name: &str, info: Option<&wire::ToolInfo>) -> String {
    if name == "run_command" {
        if let Some(cmd) = param_str(info, &["CommandLine", "command", "command_line"]) {
            return cmd.lines().next().unwrap_or(cmd).trim().to_owned();
        }
        if let Some(summary) = param_str(info, &["toolSummary"]) {
            return summary.to_owned();
        }
    }
    if let Some(path) = param_str(info, &["Path", "path", "TargetFile", "file_path"]) {
        match tool_kind(name) {
            "read" => return format!("Read {path}"),
            "edit" => return format!("Edit {path}"),
            _ => {}
        }
    }
    name.to_owned()
}

fn parse_exit_code(output: &str) -> Option<i32> {
    for line in output.lines().take(8) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Command exited with code ") {
            let digits = rest.trim_end_matches('.');
            if let Ok(code) = digits.parse::<i32>() {
                return Some(code);
            }
        }
    }
    None
}

pub(super) fn tool_detail(name: &str, step: &wire::Step) -> ToolDetail {
    let info = step.tool_info.as_ref();
    let duration_ms = step
        .duration_seconds
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| (s * 1000.0).round() as u64);
    if name == "run_command" {
        let command = param_str(info, &["CommandLine", "command", "command_line"]).map(str::to_owned);
        let output = info.and_then(|i| i.output.clone());
        let exit_code = output.as_deref().and_then(parse_exit_code);
        return ToolDetail {
            command,
            exit_code,
            duration_ms,
            output,
            error: info.and_then(|i| i.error.clone()),
            ..ToolDetail::default()
        };
    }
    ToolDetail {
        duration_ms,
        arguments: info
            .and_then(|i| i.parameters.as_ref())
            .map(|parameters| parameters.to_string()),
        result: info.and_then(|i| i.output.clone()),
        error: info.and_then(|i| i.error.clone()),
        ..ToolDetail::default()
    }
}
