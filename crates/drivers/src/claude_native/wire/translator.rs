use std::collections::{HashMap, HashSet};

use crossagents_core::TokenUsage;
use serde_json::Value;

use super::flavor::Flavor;

/// Turns one session's output into hub events. Keeps what later messages refer back to:
/// the tool calls, which messages were already streamed, the running totals.
#[derive(Default)]
pub(crate) struct Translator {
    pub(super) tools: HashMap<String, (String, Value)>,
    pub(super) session_id: Option<String>,
    pub(super) turn_id: Option<String>,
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

    /// The window to report. Claude Code (CodeBuddy recovers its own way):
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
