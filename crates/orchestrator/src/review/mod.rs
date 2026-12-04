//! Reviews: a task's diff, a run's total diff,
//! and a reviewer's verdict on a verified report. The hub opens a review by itself when the task
//! has a reviewer, and sends a change request straight back to the worker that made the work,
//! with the findings numbered (`F1`, `F2`…) so that its answers name the same things. Only what
//! needs a decision reaches the lead: the verdict to accept, a dispute, or a limit reached.

mod flow;
mod open;
mod verdict;
#[cfg(test)]
mod tests;

pub(crate) use flow::ReturnWork;

use crossagents_core::model::{
    FindingStatus, ReviewFinding, ReviewSeverity, ReviewVerdict, TaskReport,
};
use crossagents_core::{CoreError, Task, TaskStatus};
use serde::Deserialize;

/// The verdict a review submits: the one it names, or — when it names none — the one its
/// `approve` implies. Two answers that disagree are refused, so the reviewer fixes the call
/// instead of leaving the issuer with a contradiction.
///
/// The rule: `approve=true` cannot carry `do_not_merge`,
/// `approve=false` cannot carry `merge`, and a P0 finding cannot carry `merge` — P0 blocks
/// the merge. Confidence must be a number from 0 to 1.
pub(crate) fn effective_verdict(
    approve: bool,
    verdict: Option<ReviewVerdict>,
    findings: &[ReviewFinding],
) -> Result<ReviewVerdict, CoreError> {
    for finding in findings {
        if !(0.0..=1.0).contains(&finding.confidence) {
            return Err(CoreError::Conflict(format!(
                "finding {:?} has confidence {}; it must be a number from 0 to 1",
                finding.title, finding.confidence
            )));
        }
    }
    let effective = verdict.unwrap_or(if approve {
        ReviewVerdict::Merge
    } else {
        ReviewVerdict::DoNotMerge
    });
    if approve && effective == ReviewVerdict::DoNotMerge {
        return Err(CoreError::Conflict(
            "approve=true but verdict=do_not_merge; approve and verdict must agree (pass approve=false, or verdict=merge)".into(),
        ));
    }
    if !approve && effective == ReviewVerdict::Merge {
        return Err(CoreError::Conflict(
            "approve=false but verdict=merge; approve and verdict must agree (pass approve=true, or verdict=do_not_merge)".into(),
        ));
    }
    if effective == ReviewVerdict::Merge
        && findings.iter().any(|f| f.severity == ReviewSeverity::P0)
    {
        return Err(CoreError::Conflict(
            "the review has a P0 finding but verdict=merge; P0 blocks the merge".into(),
        ));
    }
    Ok(effective)
}

/// One finding as a reviewer hands it in (`review_submit.findings`). The hub numbers it, and
/// makes it blocking when the reviewer leaves that out: P0 and P1 block.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct FindingInput {
    /// The id of a finding of the previous round that this one still is.
    #[serde(default)]
    pub(crate) id: Option<String>,
    pub(crate) severity: ReviewSeverity,
    pub(crate) confidence: f64,
    #[serde(default)]
    pub(crate) file: Option<String>,
    #[serde(default)]
    pub(crate) line: Option<u32>,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) detail: Option<String>,
    #[serde(default)]
    pub(crate) blocking: Option<bool>,
    #[serde(default)]
    pub(crate) basis: Option<String>,
    #[serde(default)]
    pub(crate) verify: Option<String>,
}

impl FindingInput {
    /// The finding before the hub numbers it; its `id` is only the one it claims to carry on.
    pub(crate) fn into_finding(self) -> ReviewFinding {
        let blocking = self.blocking.unwrap_or(matches!(
            self.severity,
            ReviewSeverity::P0 | ReviewSeverity::P1
        ));
        ReviewFinding {
            id: self.id.unwrap_or_default().trim().to_owned(),
            severity: self.severity,
            confidence: self.confidence,
            file: self.file,
            line: self.line,
            title: self.title,
            detail: self.detail,
            blocking,
            basis: self.basis,
            verify: self.verify,
        }
    }
}

/// Numbers `findings` for a task: a finding keeps the id it claims when the previous round had
/// one by that id (and no other finding took it); every other gets the next number, `F<n>`,
/// from `seq` on. Ids never repeat within a task.
pub(crate) fn number_findings(
    findings: &mut [ReviewFinding],
    previous: &[ReviewFinding],
    seq: &mut u32,
) {
    let mut taken: Vec<String> = Vec::new();
    for finding in findings.iter_mut() {
        let carried = !finding.id.is_empty()
            && previous.iter().any(|p| p.id == finding.id)
            && !taken.contains(&finding.id);
        if carried {
            taken.push(finding.id.clone());
            continue;
        }
        *seq += 1;
        finding.id = format!("F{seq}");
        taken.push(finding.id.clone());
    }
}

/// The findings most severe first, blocking ones (P0/P1) before the rest. Stable, so findings
/// of one severity keep the reviewer's order.
pub(crate) fn sorted_findings(findings: &[ReviewFinding]) -> Vec<ReviewFinding> {
    let mut sorted = findings.to_vec();
    sorted.sort_by_key(|f| f.severity);
    sorted
}

pub(super) fn severity_name(severity: ReviewSeverity) -> &'static str {
    match severity {
        ReviewSeverity::P0 => "P0",
        ReviewSeverity::P1 => "P1",
        ReviewSeverity::P2 => "P2",
        ReviewSeverity::P3 => "P3",
    }
}

fn verdict_name(verdict: ReviewVerdict) -> &'static str {
    match verdict {
        ReviewVerdict::Merge => "merge",
        ReviewVerdict::MergeAfterFixes => "merge_after_fixes",
        ReviewVerdict::DoNotMerge => "do_not_merge",
    }
}

fn status_name(status: FindingStatus) -> &'static str {
    match status {
        FindingStatus::Fixed => "fixed",
        FindingStatus::NotFixed => "not_fixed",
        FindingStatus::Disputed => "disputed",
    }
}

/// `text` cut to `max` characters, with an ellipsis when it was.
pub(crate) fn cut(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}…")
}

/// One finding as a line: its id, severity, whether it blocks, and its title.
pub(super) fn finding_line(finding: &ReviewFinding) -> String {
    let blocking = if finding.blocking { " (blocking)" } else { "" };
    let place = match (&finding.file, finding.line) {
        (Some(file), Some(line)) => format!(" — {file}:{line}"),
        (Some(file), None) => format!(" — {file}"),
        (None, _) => String::new(),
    };
    format!(
        "{} {}{blocking} {}{place}",
        finding.id,
        severity_name(finding.severity),
        cut(&finding.title, 120)
    )
}

/// The reviewer's notes plus its conclusion and findings, P0 first and the blocking ones
/// (P0/P1) before the rest. A call that gives neither a verdict nor a finding gets its notes
/// back unchanged, so an old `review_submit` reads exactly as it did.
pub(crate) fn review_notes(
    notes: &str,
    findings: &[ReviewFinding],
    verdict: Option<ReviewVerdict>,
) -> String {
    let notes = notes.trim_end();
    if findings.is_empty() && verdict.is_none() {
        return notes.to_owned();
    }
    let mut out = String::from(notes);
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    if let Some(verdict) = verdict {
        out.push_str(&format!("Verdict: {}\n", verdict_name(verdict)));
    }
    if !findings.is_empty() {
        out.push_str("Findings, blocking first (P0/P1 block the merge):\n");
        for finding in sorted_findings(findings) {
            out.push_str(&format!(
                "- {} (confidence {:.2})\n",
                finding_line(&finding),
                finding.confidence
            ));
            if let Some(detail) = finding.detail.as_deref().map(str::trim)
                && !detail.is_empty()
            {
                out.push_str(&format!("  {}\n", detail.replace('\n', "\n  ")));
            }
            for (label, text) in [("basis", &finding.basis), ("verify", &finding.verify)] {
                if let Some(text) = text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    out.push_str(&format!("  {label}: {text}\n"));
                }
            }
        }
    }
    out.trim_end().to_owned()
}

/// The findings a worker must answer, for its next turn: each by its id, with what the
/// reviewer wants and how to check it.
pub(crate) fn findings_for_worker(findings: &[ReviewFinding]) -> String {
    let mut out = String::from(
        "Findings to answer. Reply to each by its id in task_complete's answers: status fixed, not_fixed or disputed, with a note. A disputed finding goes to the lead to decide.\n",
    );
    for finding in sorted_findings(findings) {
        out.push_str(&format!("- {}\n", finding_line(&finding)));
        if let Some(detail) = finding
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            out.push_str(&format!("  {}\n", detail.replace('\n', "\n  ")));
        }
        for (label, text) in [("basis", &finding.basis), ("verify", &finding.verify)] {
            if let Some(text) = text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                out.push_str(&format!("  {label}: {text}\n"));
            }
        }
    }
    out
}

/// The last `chars` characters of `text` (its end is what says how a command failed).
fn tail(text: &str, chars: usize) -> String {
    let count = text.chars().count();
    if count <= chars {
        return text.trim_end().to_owned();
    }
    let rest: String = text.chars().skip(count - chars).collect();
    format!("…{}", rest.trim_end())
}

/// What a worker is sent when its checks did not pass: each failing command, and the end of its
/// output, which says what went wrong.
pub(crate) fn checks_note(checks: &[crossagents_core::CheckResult]) -> String {
    let mut out = String::from("The checks did not pass. Fix what they show, then report again.\n");
    for check in checks.iter().filter(|c| !c.passed()) {
        out.push_str(&format!(
            "\n$ {} ({})\n",
            check.command.trim(),
            check.outcome.description()
        ));
        let shown = tail(&check.output, 2000);
        if !shown.is_empty() {
            out.push_str(&shown);
            out.push('\n');
        }
    }
    out
}

/// The last round's findings and the worker's answers to them, for the next reviewer: a
/// finding that still stands keeps its id. Empty when there is no last round.
pub(crate) fn previous_round(report: &TaskReport) -> String {
    if report.findings.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "The last review's findings, with the worker's answers. A finding that still stands keeps its id (give it back as `id`); a fixed one you may drop.\n",
    );
    for finding in sorted_findings(&report.findings) {
        out.push_str(&format!("- {}", finding_line(&finding)));
        match report.answers.iter().find(|a| a.id == finding.id) {
            Some(answer) => {
                out.push_str(&format!(" — worker: {}", status_name(answer.status)));
                if !answer.note.trim().is_empty() {
                    out.push_str(&format!(": {}", cut(&answer.note, 200)));
                }
            }
            None => out.push_str(" — no answer"),
        }
        out.push('\n');
    }
    out
}

/// Bytes of diff handed out at once; more is cut and flagged.
pub(crate) const DIFF_LIMIT: usize = 2 * 1024 * 1024;

/// A diff and what it compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub base: String,
    pub head: String,
    pub diff: String,
    pub truncated: bool,
}

impl Changes {
    pub(crate) fn new(base: String, head: String, mut diff: String) -> Self {
        let truncated = diff.len() > DIFF_LIMIT;
        if truncated {
            let mut end = DIFF_LIMIT;
            while !diff.is_char_boundary(end) {
                end -= 1;
            }
            diff.truncate(end);
        }
        Self {
            base,
            head,
            diff,
            truncated,
        }
    }
}

/// What a reviewer submitted, as the hub reads it (`review_submit`).
pub(crate) struct Submission {
    pub approve: bool,
    pub notes: String,
    /// Unnumbered: the hub numbers them.
    pub findings: Vec<ReviewFinding>,
    pub verdict: Option<ReviewVerdict>,
    /// The commit and review round named in the reviewer's brief.
    pub reviewed_sha: Option<String>,
    pub review_attempt: u32,
}

/// Why a review that is not open is refused: it came in already, or belongs to someone else.
pub(super) fn not_open(task: &Task) -> String {
    if task.status == TaskStatus::Reviewing {
        return format!(
            "#{} is being reviewed by another session (review round {}), not by you; nothing changed",
            task.key, task.report.review_attempt
        );
    }
    if task.report.review_attempt > 0 {
        return format!(
            "the review of #{} (round {}) already came in and ended ({:?}); a repeated or late review changes nothing",
            task.key, task.report.review_attempt, task.status
        );
    }
    format!("you are not reviewing #{}", task.key)
}

/// Whether a reviewer's `given` names the round's commit `current`. Spaces around it and case
/// do not count; a prefix of at least seven characters does, since it can only be the commit
/// the brief names (a reviewer copies the short form people write). Shorter, or another
/// commit's prefix, is a different commit.
pub(super) fn same_commit(given: &str, current: &str) -> bool {
    let given = given.trim().to_ascii_lowercase();
    let current = current.trim().to_ascii_lowercase();
    if given.is_empty() || current.is_empty() {
        return false;
    }
    given == current || (given.len() >= 7 && current.starts_with(&given))
}

