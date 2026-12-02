use std::collections::{HashMap, HashSet};

use crossagents_core::TokenUsage;
use serde_json::Value;

use super::flavor::Flavor;

/// Turns one session's output into hub events. Keeps what later messages refer back to:
/// the tool calls, which messages were already streamed, the running totals.
#[derive(Default)]
pub(crate) struct Translator {
    pub(super) tools: HashMap<String, (String, Value)>,
    /// Messages whose text arrived as stream deltas: their full copy is not shown again.
    pub(super) streamed: HashSet<String>,
    pub(super) streaming: Option<String>,
    pub(super) tokens: TokenUsage,
    /// Output tokens this turn's finished messages reported, and the count the message being
    /// streamed has reached. `tokens` only grows when a turn ends, so the live rate reads the
    /// two on top of it.
    pub(super) turn_output: u64,
    pub(super) message_output: u64,
    /// The context in use and the window size as last reported, so a mid-turn usage event
    /// carries them instead of zeroing the header.
    pub(super) context_used: u64,
    pub(super) context_size: u64,
    /// `total_cost_usd` counts from the start of the process.
    pub(super) cost_so_far: f64,
    /// The context the turn's latest request used, from its `message_delta`: the result's
    /// `usage` sums every request of the turn, which overstates it.
    pub(super) last_request: Option<u64>,
    /// A `/compact` turn is running: its summary is the session's own bookkeeping, not a
    /// reply, so its text and thinking are not shown.
    pub compacting: bool,
    /// Which CLI prints the stream: CodeBuddy counts its usage differently (see
    /// [`CodebuddyCounts`]).
    pub(super) flavor: Flavor,
    /// CodeBuddy only: what the turn's finished requests and the request being streamed
    /// reported, and the session total its last `result` gave.
    pub(super) turn_requests: CodebuddyCounts,
    pub(super) message_request: CodebuddyCounts,
    pub(super) session_reported: Option<CodebuddyCounts>,
    /// Qoder only: the latest single-request raw `input_tokens` and `context_usage_ratio`
    /// (`input_tokens / contextWindow`), used to recover `context_size` because Qoder
    /// hardcodes `modelUsage[*].contextWindow = 0`.
    pub(super) turn_last_raw_input: Option<u64>,
    pub(super) context_usage_ratio: Option<f64>,
    /// The model the session runs, from the launch and then from `system/init` and each
    /// request's `message_start`. Claude Code says the window only in a turn's `result`, so
    /// until then the window is the model's best-known one (crate::context_window).
    pub(super) model: Option<String>,
    /// The name the session was launched with (`opus`), which `system/init` replaces in
    /// `model` by the CLI's own id.
    pub(super) launch_model: Option<String>,
    /// The CLI has said a model id (`system/init`, `message_start`): the launch name only
    /// stands in until then, and for that id.
    pub(super) cli_named: bool,
    /// Windows this account's CLI reported before, by model name (Claude Code only).
    pub(super) known_windows: HashMap<String, u64>,
}

/// A model name for comparing: lower case, without a trailing `[...]` (`sonnet[1m]`).
fn model_key(name: &str) -> String {
    let name = name.trim();
    let name = match name.rfind('[') {
        Some(i) if name.ends_with(']') => &name[..i],
        _ => name,
    };
    name.trim().to_ascii_lowercase()
}

/// CodeBuddy's usage, which is not Claude Code's although the frames look alike (verified
/// against codebuddy 2.173.0 and its transcripts):
/// - `input_tokens` is the whole prompt; `cache_read_input_tokens` is the part served from
///   the cache and `cache_creation_input_tokens` the rest (the cache misses), both already
///   inside `input_tokens`. Claude Code's `input_tokens` leaves both out.
/// - `result.usage` is the session's running total, across turns and across `--resume`
///   (it is read back from the transcript), not the turn's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct CodebuddyCounts {
    pub(super) input: u64,
    pub(super) cached: u64,
    pub(super) output: u64,
}

impl CodebuddyCounts {
    pub(super) fn of(usage: &Value) -> Self {
        let num = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        Self {
            input: num("input_tokens"),
            cached: num("cache_read_input_tokens"),
            output: num("output_tokens"),
        }
    }

    pub(super) fn add(self, other: Self) -> Self {
        Self {
            input: self.input + other.input,
            cached: self.cached + other.cached,
            output: self.output + other.output,
        }
    }

    /// `self - earlier`, if `self` did not go backwards.
    pub(super) fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(earlier.input)?,
            cached: self.cached.checked_sub(earlier.cached)?,
            output: self.output.checked_sub(earlier.output)?,
        })
    }
}

impl Translator {
    pub(crate) fn new(flavor: Flavor) -> Self {
        Self {
            flavor,
            ..Self::default()
        }
    }

    /// A translator that already knows the model the session was launched on.
    #[cfg(test)]
    pub(crate) fn with_model(flavor: Flavor, model: Option<String>) -> Self {
        Self::with_known_windows(flavor, model, HashMap::new())
    }

    /// Like `Self::with_model`, also knowing the windows this account's CLI reported
    /// before (by model name), which the window falls back on until the CLI says it again.
    pub(crate) fn with_known_windows(
        flavor: Flavor,
        model: Option<String>,
        known_windows: HashMap<String, u64>,
    ) -> Self {
        let model = model.filter(|m| !m.trim().is_empty());
        Self {
            launch_model: model.clone(),
            model,
            known_windows,
            ..Self::new(flavor)
        }
    }

    /// Last known context window size in tokens (0 if not yet observed).
    pub(crate) fn context_size(&self) -> u64 {
        self.context_size
    }

    /// The window to report. Claude Code (Qoder and CodeBuddy recover theirs their own way):
    /// the one this process's CLI said for the current model, else the one this account's CLI
    /// reported before for that model (or for the launch name), else the model's best-known
    /// one, else 0.
    pub(super) fn window(&self) -> u64 {
        if self.flavor != Flavor::Claude {
            return self.context_size;
        }
        if self.context_size > 0 {
            return self.context_size;
        }
        let known = |name: Option<&str>| {
            let name = name?;
            let key = model_key(name);
            self.known_windows
                .get(name)
                .or_else(|| {
                    self.known_windows
                        .iter()
                        .find(|(k, _)| model_key(k) == key)
                        .map(|(_, v)| v)
                })
                .copied()
                .filter(|&w| w > 0)
        };
        known(self.model.as_deref())
            .or_else(|| known(self.launch_model.as_deref()))
            .unwrap_or(0)
    }

    pub(super) fn note_model(&mut self, model: Option<&Value>) {
        if let Some(model) = model
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
        {
            // Another model has another window: what this process's CLI reported for the
            // previous one no longer applies.
            if self.flavor == Flavor::Claude {
                let changed = self
                    .model
                    .as_deref()
                    .is_some_and(|old| model_key(old) != model_key(model));
                if changed {
                    self.context_size = 0;
                    // The CLI named one model and now another: the launch name is not
                    // this one's.
                    if self.cli_named {
                        self.launch_model = None;
                    }
                }
                self.cli_named = true;
            }
            self.model = Some(model.to_owned());
        }
    }

    /// The session switched model (`set_model` succeeded): the new name is both the model
    /// and the name its window is looked up by until the CLI says its id.
    pub(crate) fn model_switched(&mut self, model: &str) {
        let model = model.trim();
        if model.is_empty() {
            return;
        }
        self.model = Some(model.to_owned());
        self.launch_model = Some(model.to_owned());
        self.cli_named = false;
        self.context_size = 0;
    }

    /// Claude Code's `modelUsage` entry for the session's own model: the exact key, else the
    /// same name ignoring case and a trailing `[...]`, else the only entry. `None` when it
    /// cannot tell (the background haiku is not the session's model).
    pub(super) fn own_usage<'a>(
        &self,
        usage: &'a serde_json::Map<String, Value>,
    ) -> Option<(&'a String, &'a Value)> {
        if let Some(model) = self.model.as_deref() {
            if let Some(found) = usage.get_key_value(model) {
                return Some(found);
            }
            let key = model_key(model);
            if let Some(found) = usage.iter().find(|(k, _)| model_key(k) == key) {
                return Some(found);
            }
        }
        if usage.len() == 1 {
            return usage.iter().next();
        }
        None
    }

    /// Qoder writes `contextWindow: 0` in `modelUsage` but includes
    /// `context_usage_ratio = raw_input / contextWindow` on stream usage frames and
    /// `result.usage`. Invert the ratio against a single request's raw `input_tokens`
    /// (never the multi-request turn sum) to recover the window size.
    pub(super) fn note_qoder_ratio(&mut self, usage: &Value, single_request: bool) {
        if self.flavor != Flavor::Qoder {
            return;
        }
        if let Some(ratio) = usage.get("context_usage_ratio").and_then(Value::as_f64)
            && ratio.is_finite()
            && ratio > 0.0
        {
            self.context_usage_ratio = Some(ratio);
        }
        let raw_input = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .filter(|&n| n > 0);
        if single_request && raw_input.is_some() {
            self.turn_last_raw_input = raw_input;
        }
        let sample_input = if single_request {
            self.turn_last_raw_input
        } else {
            // `result.usage.input_tokens` sums all requests in a turn while its
            // `context_usage_ratio` belongs to the last request; only fall back to it
            // when no streamed request reported a single-request input count.
            self.turn_last_raw_input.or(raw_input)
        };
        if let (Some(input), Some(ratio)) = (sample_input, self.context_usage_ratio) {
            if ratio > 0.0 && ratio < 1.0 {
                let inferred = (input as f64 / ratio).round() as u64;
                if inferred >= input {
                    self.context_size = inferred;
                }
            } else if ratio >= 1.0 && self.context_size == 0 {
                self.context_size = input;
            }
        }
    }

    /// CodeBuddy: the turn's own usage. The difference of two session totals once one is
    /// known; for the first turn of a process (whose total includes every turn before a
    /// `--resume`) and a turn without a total, the sum of its streamed requests.
    pub(super) fn codebuddy_turn(&mut self, usage: &Value) -> CodebuddyCounts {
        let streamed =
            std::mem::take(&mut self.turn_requests).add(std::mem::take(&mut self.message_request));
        let total = CodebuddyCounts::of(usage);
        if total.input == 0 {
            // An interrupted turn: its requests will be in the next total, so they move the
            // baseline too, or they would count twice.
            if let Some(reported) = &mut self.session_reported {
                *reported = reported.add(streamed);
            }
            return streamed;
        }
        let turn = self
            .session_reported
            .and_then(|reported| total.since(reported))
            .unwrap_or(streamed);
        self.session_reported = Some(total);
        turn
    }
}
