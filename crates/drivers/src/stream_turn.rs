//! Shared lifecycle and text-emission primitives for stream-JSON CLI drivers.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

use crate::launch::ProcessHandle;

/// How a stream-JSON turn handles stdout after a terminal `result` event arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TurnTermination {
    /// Keep reading until the child closes stdout (normal when the CLI exits promptly).
    #[default]
    DrainUntilEof,
    /// Once a terminal result arrives, drain trailing lines for at most `grace`, then
    /// force-kill the child process so pipe-holding CLIs cannot stall turn completion.
    KillAfterResult { grace: Duration },
}

/// Reads newline-delimited output from `stdout` until EOF, I/O error, or `termination`
/// expires after `on_line` reports a terminal event (`true`).
///
/// Returns `Ok(true)` if the process was killed after `KillAfterResult` grace elapsed,
/// or `Ok(false)` if stdout reached EOF normally.
pub(crate) async fn read_turn_lines<R, F>(
    stdout: R,
    process: &ProcessHandle,
    termination: TurnTermination,
    mut on_line: F,
) -> std::io::Result<bool>
where
    R: AsyncRead + Unpin,
    F: FnMut(&str) -> bool,
{
    let mut lines = BufReader::new(stdout).lines();
    let mut kill_deadline: Option<tokio::time::Instant> = None;

    loop {
        let next = match kill_deadline {
            Some(deadline) => match tokio::time::timeout_at(deadline, lines.next_line()).await {
                Ok(res) => res,
                Err(_) => {
                    process.start_kill();
                    return Ok(true);
                }
            },
            None => lines.next_line().await,
        };

        match next {
            Ok(Some(line)) => {
                let terminal = on_line(&line);
                if terminal
                    && kill_deadline.is_none()
                    && let TurnTermination::KillAfterResult { grace } = termination
                {
                    kill_deadline = Some(tokio::time::Instant::now() + grace);
                }
            }
            Ok(None) => return Ok(false),
            Err(err) => return Err(err),
        }
    }
}

/// Tracks whether assistant text was already emitted in the current turn so fallback
/// summary/result events never produce silent turns AND never duplicate streamed deltas.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextEmissionTracker {
    emitted_text: bool,
}

impl TextEmissionTracker {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Marks that text has been emitted during this turn.
    pub(crate) fn mark_emitted(&mut self) {
        self.emitted_text = true;
    }

    /// Marks text as emitted when `text` is non-empty; returns whether it was non-empty.
    #[cfg(test)]
    pub(crate) fn record(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        self.emitted_text = true;
        true
    }

    /// Whether any text has already been emitted during this turn.
    pub(crate) fn has_emitted(&self) -> bool {
        self.emitted_text
    }

    /// Returns `Some(text)` and marks emitted only if nothing has been emitted yet and
    /// `candidate` is non-empty.
    pub(crate) fn take_fallback<'a>(&mut self, candidate: Option<&'a str>) -> Option<&'a str> {
        if self.emitted_text {
            return None;
        }
        let text = candidate.filter(|s| !s.is_empty())?;
        self.emitted_text = true;
        Some(text)
    }

    /// Resets emission state for a new turn.
    #[cfg(test)]
    pub(crate) fn reset(&mut self) {
        self.emitted_text = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_emits_fallback_only_when_no_prior_text_was_emitted() {
        let mut tracker = TextEmissionTracker::new();
        assert!(!tracker.has_emitted());
        assert!(!tracker.record(""));
        assert!(!tracker.has_emitted());
        assert_eq!(tracker.take_fallback(Some("")), None);
        assert_eq!(tracker.take_fallback(None), None);
        assert_eq!(tracker.take_fallback(Some("fallback")), Some("fallback"));
        assert!(tracker.has_emitted());
        assert_eq!(tracker.take_fallback(Some("second")), None);

        tracker.reset();
        assert!(!tracker.has_emitted());
        assert!(tracker.record("delta"));
        assert_eq!(tracker.take_fallback(Some("result")), None);
    }
}
