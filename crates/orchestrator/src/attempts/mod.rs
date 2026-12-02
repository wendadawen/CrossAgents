//! Runs (attempts) of a task, kept apart from the task itself: a run ends
//! when a worker's turn does, and that is not the task ending. Each run is recorded with its
//! start, its end and how it went; a failure is sorted into what the platform can fix by
//! trying again (offline, a timeout, a directory that could not be prepared, the network) and
//! what it cannot (`agent_error`: auth, quota, model). Only the first is retried, up to a cap;
//! a run whose session is unfit to carry on (context overflow) is retried in a new session,
//! in the same directory.

use chrono::Utc;
use crossagents_core::{
    AgentId, EventKind, HandoffOutcome, MessageId, Run, Task, TaskRun, TaskRunOutcome, TaskStatus,
};

use crate::brief;
use crate::engine::Orchestrator;

/// How many times the hub retries a run that failed on the platform's side.
pub(crate) const MAX_INFRA_RETRIES: u32 = 2;
/// A network fault is worth one more try than the rest: it says the least about the task.
pub(crate) const MAX_NETWORK_RETRIES: u32 = 3;

/// Why a run failed, as far as retrying is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Offline, a timeout, a directory that could not be prepared: worth another try.
    Infrastructure,
    /// The network went away: worth another try, with a little more patience.
    Network,
    /// The session cannot carry on (context overflow): a new one is worth a try.
    SessionLost,
    /// Auth, quota, model: a retry fails the same way. The task stops and says why.
    AgentError,
    /// Nothing says it is the platform's fault: do not retry blindly.
    Unknown,
}

impl Fault {
    /// How the run is recorded.
    pub(crate) fn outcome(self) -> TaskRunOutcome {
        match self {
            Self::Infrastructure | Self::Network => TaskRunOutcome::Infrastructure,
            Self::SessionLost => TaskRunOutcome::SessionLost,
            Self::AgentError | Self::Unknown => TaskRunOutcome::AgentError,
        }
    }

    /// A word for the notice.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Infrastructure => "a platform fault",
            Self::Network => "a network fault",
            Self::SessionLost => "a session that could not carry on",
            Self::AgentError => "an agent or account fault",
            Self::Unknown => "a fault the hub cannot place",
        }
    }

    /// Whether trying again may help, and how many tries that is worth.
    fn allowance(self) -> Option<u32> {
        match self {
            Self::Infrastructure | Self::SessionLost => Some(MAX_INFRA_RETRIES),
            Self::Network => Some(MAX_NETWORK_RETRIES),
            Self::AgentError | Self::Unknown => None,
        }
    }
}

/// What to do when a run ends in `fault`, given how many retries it already had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// Stop: the task stalls and its issuer decides.
    Stop,
    /// Deliver the task to the same session again, with what went wrong.
    RetrySame,
    /// Replace the worker's session (same directory and worktree) and start again.
    RetryNewSession,
}

/// Whether `error` reads like a fault the platform can fix (`retryable`) or not
///. Words, not codes: a driver says what went wrong in its own words.
pub(crate) fn classify(error: &str) -> Fault {
    let text = error.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    // First: the session itself is unfit, whatever the vendor calls it.
    if has(&[
        "context length",
        "context window",
        "context overflow",
        "context_limit",
        "too many tokens",
        "prompt is too long",
        "maximum context",
        "上下文",
    ]) {
        return Fault::SessionLost;
    }
    // Then what a retry does not fix.
    if has(&[
        "agent_error",
        "unauthor",
        "authenticat",
        "forbidden",
        "invalid api key",
        "not logged in",
        "鉴权",
        "quota",
        "usage limit",
        "rate limit",
        "insufficient",
        "credit",
        "额度",
        "余额",
        "model not found",
        "invalid model",
        "unknown model",
    ]) {
        return Fault::AgentError;
    }
    if has(&[
        "network",
        "connection",
        "connect",
        "econnreset",
        "econnrefused",
        "dns",
        "socket",
        "tls",
        "proxy",
        "stream disconnected",
        "网络",
    ]) {
        return Fault::Network;
    }
    if has(&[
        "timeout",
        "timed out",
        "deadline",
        "offline",
        "超时",
        "离线",
        "no such file or directory",
        "cannot create",
        "could not create",
        "cannot prepare",
        "worktree",
        "目录",
    ]) {
        return Fault::Infrastructure;
    }
    Fault::Unknown
}

/// [`classify`], for a run that failed while it was being started (its directory, say).
pub(crate) fn start_is_retryable(error: &str) -> bool {
    matches!(
        classify(error),
        Fault::Infrastructure | Fault::Network | Fault::SessionLost
    )
}

/// What to do about `fault` after `retries` retries already.
pub(crate) fn action_for(fault: Fault, retries: u32) -> Action {
    match fault.allowance() {
        Some(cap) if retries < cap => match fault {
            Fault::SessionLost => Action::RetryNewSession,
            _ => Action::RetrySame,
        },
        _ => Action::Stop,
    }
}

/// How many retries the runs before the last one were: the ones this failure adds to.
pub(crate) fn retries_so_far(task: &Task) -> u32 {
    task.runs
        .iter()
        .rev()
        .skip(1)
        .take_while(|run| run.retried)
        .count() as u32
}

/// The note on a run whose turn was cut short while a message waited for the agent (an
/// `agent_send` with `now: true`): the next turn carries on in a new run.
pub(crate) const SUPERSEDED: &str =
    "its turn ended while a message waited for the worker; the next turn carries on";

/// The note on an open run whose worker was already reminded to report: its next turn that
/// ends without a report stalls the task.
pub(crate) const REMINDED: &str = "the worker was reminded to report once";

/// Whether the open run's worker was already reminded to report.
fn reminded(task: &Task) -> bool {
    task.runs
        .last()
        .is_some_and(|run| run.note.as_deref() == Some(REMINDED))
}

/// The reminder a worker gets when a turn ends without a report.
fn reminder_text(task: &Task) -> String {
    format!(
        "Your turn on {} ended without a report, and the task is still yours. Report with the tools now: task_progress for where it stands, task_complete when it is done (with a summary), task_ask if you are stuck, or task_fail if it cannot be done. Do not wait for a background command or a Monitor notification: a notification cannot wake a turn that has ended. Run what you need in the foreground, within this turn. If this turn also ends without a report, the task stalls.",
        brief::task_ref(task)
    )
}

/// Whether `agent`'s turn `turn` is this task's open run: the guard that keeps a duplicate
/// event, or another run's turn, from being taken for this one.
fn open_run(task: &Task, agent: AgentId, turn: Option<&MessageId>) -> bool {
    let Some(run) = task.runs.last() else {
        return false;
    };
    if run.outcome != TaskRunOutcome::Running || run.agent != Some(agent) {
        return false;
    }
    // A run recorded without its message (a retry, a hand-over) takes the next turn.
    match (run.message, turn) {
        (Some(recorded), Some(turn)) => recorded == *turn,
        _ => true,
    }
}

/// Starts a run for `agent`: the task's next entry. One left open (a hand-over whose end was
/// never seen) is closed first, so at most one run is ever open.
pub(crate) fn begin(task: &mut Task, agent: Option<AgentId>, message: Option<MessageId>) -> &mut TaskRun {
    if let Some(open) = task.runs.last_mut()
        && open.outcome == TaskRunOutcome::Running
    {
        open.outcome = TaskRunOutcome::NoReport;
        open.ended_at = Some(Utc::now());
        open.note = Some("a new run started".into());
    }
    let idx = task.runs.len();
    task.runs.push(TaskRun {
        index: idx as u32 + 1,
        started_at: Utc::now(),
        ended_at: None,
        outcome: TaskRunOutcome::Running,
        agent,
        message,
        note: None,
        retried: false,
    });
    &mut task.runs[idx]
}

/// Closes the open run: how it ended, why, and whether a retry follows. `false` when there
/// is no open run (a duplicate event).
pub(crate) fn close(
    task: &mut Task,
    outcome: TaskRunOutcome,
    note: Option<String>,
    retried: bool,
) -> bool {
    let Some(run) = task.runs.last_mut() else {
        return false;
    };
    if run.outcome != TaskRunOutcome::Running {
        return false;
    }
    run.outcome = outcome;
    run.ended_at = Some(Utc::now());
    run.note = note.map(|note| clip(&note));
    run.retried = retried;
    true
}

/// A run or a note is a line, not a transcript: keep it readable.
fn clip(text: &str) -> String {
    let text = text.trim();
    let mut end = text.len().min(600);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    if end < text.len() {
        out.push('…');
    }
    out
}

struct RetryContext<'a> {
    issuer: AgentId,
    fault: Fault,
    error: &'a str,
    run_no: u32,
    retry: u32,
}

impl Orchestrator {
    /// A worker's turn ended while its task still waits for a report (engine's `on_idle`).
    /// The run is recorded; a platform fault is retried, an `agent_error` stops the task and
    /// says why.
    pub(crate) async fn turn_ended(
        &self,
        run: &Run,
        task: &mut Task,
        agent: AgentId,
        turn: Option<MessageId>,
        error: Option<String>,
        cancelled: bool,
    ) {
        let issuer = task.issuer_or(run.planner);
        let name = self
            .name_of(agent)
            .await
            .unwrap_or_else(|| agent.to_string());
        if !open_run(task, agent, turn.as_ref()) {
            // A duplicate of an event already handled, or another run's turn.
            return;
        }
        let Some(error) = error else {
            // A turn cut short by a message sent with `now: true` ends cancelled with that
            // message waiting: its next turn carries on. This run closes and the next one
            // takes that turn; nothing stalls and nobody is told. A cancel with nothing
            // waiting stalls as before.
            if cancelled {
                if !self.host.has_queued(agent).await {
                    close(
                        task,
                        TaskRunOutcome::NoReport,
                        Some("its turn was cancelled".into()),
                        false,
                    );
                    self.stall(run, task, &name, None, None).await;
                    return;
                }
                close(
                    task,
                    TaskRunOutcome::NoReport,
                    Some(SUPERSEDED.into()),
                    false,
                );
                begin(task, Some(agent), None);
                self.save_run(task).await;
                return;
            }
            // The first turn of a run that ends empty-handed gets a reminder; the second
            // stalls.
            if !reminded(task) {
                self.remind(task, agent, issuer).await;
                return;
            }
            close(task, TaskRunOutcome::NoReport, None, false);
            self.stall(run, task, &name, None, None).await;
            return;
        };
        let fault = classify(&error);
        let retries = retries_so_far(task);
        let action = action_for(fault, retries);
        close(
            task,
            fault.outcome(),
            Some(error.clone()),
            action != Action::Stop,
        );
        let run_no = task.runs.len() as u32;
        match action {
            Action::Stop => {
                let why = match fault.allowance() {
                    Some(cap) => {
                        format!("it was retried {cap} time(s) already; its allowance is used up")
                    }
                    None => "a retry would fail the same way".into(),
                };
                self.stall(run, task, &name, Some(error), Some(why)).await;
            }
            Action::RetrySame => {
                self.retry_same(
                    run,
                    task,
                    agent,
                    RetryContext {
                        issuer,
                        fault,
                        error: &error,
                        run_no,
                        retry: retries + 1,
                    },
                )
                .await;
            }
            Action::RetryNewSession => {
                self.retry_new_session(
                    run,
                    task,
                    RetryContext {
                        issuer,
                        fault,
                        error: &error,
                        run_no,
                        retry: retries + 1,
                    },
                )
                .await;
            }
        }
    }

    /// The open run's turn ended without a report for the first time: the worker is told to
    /// report with the tools. The run stays open and takes the reminder's turn.
    async fn remind(&self, task: &mut Task, agent: AgentId, issuer: AgentId) {
        let envelope = self.relay_envelope(issuer, reminder_text(task));
        if let Some(open) = task.runs.last_mut() {
            open.message = Some(envelope.id);
            open.note = Some(REMINDED.into());
        }
        if !self.save_run(task).await {
            return;
        }
        self.send_in_background(agent, envelope);
    }

    /// Records the task's runs as they are now; `false` when that failed.
    async fn save_run(&self, task: &mut Task) -> bool {
        task.updated_at = Utc::now();
        if let Err(err) = self.store.update_task(task).await {
            tracing::error!(task = %task.key, error = %err, "cannot record a run");
            return false;
        }
        true
    }

    /// The run stops here: the task is `Stalled` and its issuer reads why (the rule before
    /// runs were kept, now saying whether a retry was even possible).
    async fn stall(
        &self,
        run: &Run,
        task: &mut Task,
        name: &str,
        error: Option<String>,
        why_not: Option<String>,
    ) {
        let issuer = task.issuer_or(run.planner);
        // The task's failure says why it stopped, not just that a turn ended.
        if let Some(error) = &error {
            task.report.failure = Some(error.clone());
        }
        if task.status == TaskStatus::Running {
            if let Err(err) = self.transition(task, TaskStatus::Stalled).await {
                tracing::error!(task = %task.key, error = %err, "cannot mark a task stalled");
                return;
            }
        } else {
            // Already out of `Running` (the report raced the turn's end): only the record goes.
            task.updated_at = Utc::now();
            if let Err(err) = self.store.update_task(task).await {
                tracing::error!(task = %task.key, error = %err, "cannot record a finished run");
                return;
            }
        }
        let line = match (error, why_not) {
            (Some(error), Some(why)) => format!(
                "Task {} is stalled: {name}'s turn failed before it could report: {error}\nIt is not retried automatically: {why}. Fix it, or task_assign the task to someone else.",
                brief::task_ref(task)
            ),
            (Some(error), None) => format!(
                "Task {} is stalled: {name}'s turn failed before it could report: {error}\nA nudge fails the same way while the cause stays: fix it, or task_assign the task to someone else.",
                brief::task_ref(task)
            ),
            _ => format!(
                "Task {} is stalled: {name} ended a turn without reporting.",
                brief::task_ref(task)
            ),
        };
        self.notice(
            issuer,
            &format!("task:{}", task.id),
            &line,
            crossagents_core::NoticeClass::Decide,
        )
        .await;
    }

    /// The fault is one the platform can fix: the same session gets the task again, with what
    /// went wrong. The run after this one is the retry.
    async fn retry_same(
        &self,
        run: &Run,
        task: &mut Task,
        agent: AgentId,
        ctx: RetryContext<'_>,
    ) {
        let RetryContext {
            issuer,
            fault,
            error,
            run_no,
            retry,
        } = ctx;
        let cap = fault.allowance().unwrap_or(MAX_INFRA_RETRIES);
        let text = format!(
            "Your last turn on {} failed before it reported: {}\n\nThe hub is retrying it ({retry}/{cap}): {}. The task is still yours and your worktree is as you left it. Carry on and call task_complete when it is done, or task_ask if you are stuck.",
            brief::task_ref(task),
            clip(error),
            fault.word()
        );
        let envelope = self.relay_envelope(issuer, text);
        begin(task, Some(agent), Some(envelope.id));
        task.progress = Some(format!(
            "run {run_no} failed ({}); retrying it with the same session ({retry}/{cap})",
            fault.word()
        ));
        task.updated_at = Utc::now();
        if let Err(err) = self.store.update_task(task).await {
            tracing::error!(task = %task.key, error = %err, "cannot record a retry");
            return;
        }
        self.publish(EventKind::TaskProgress {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            text: task.progress.clone().unwrap_or_default(),
        })
        .await;
        self.send_in_background(agent, envelope);
        self.notice(
            issuer,
            &format!("task:{}", task.id),
            &format!(
                "Task {}: its run failed on {}; retrying ({retry}/{cap}) in the same session.",
                brief::task_ref(task),
                fault.word()
            ),
            crossagents_core::NoticeClass::Silent,
        )
        .await;
    }

    /// The session is unfit to carry on (context overflow): a new one takes the task in the
    /// same directory, and the worktree is kept as it is.
    async fn retry_new_session(&self, run: &Run, task: &mut Task, ctx: RetryContext<'_>) {
        let RetryContext {
            issuer,
            fault,
            error,
            run_no,
            retry,
        } = ctx;
        let cap = fault.allowance().unwrap_or(MAX_INFRA_RETRIES);
        let old = task.assignee.take();
        crossagents_core::Handoff::end(&mut task.handoffs, old, HandoffOutcome::Failed);
        if let Some(old) = old
            && let Err(err) = self.let_go(run.id, old).await
        {
            tracing::warn!(task = %task.key, error = %err, "cannot let go of the polluted session");
        }
        // A new session of the teammate, in the worktree that is already there.
        task.worker_fresh = true;
        task.worker_restore = false;
        task.progress = Some(format!(
            "run {run_no} failed ({fault_word}); starting a new session in the same directory ({retry}/{cap})",
            fault_word = fault.word()
        ));
        task.updated_at = Utc::now();
        if let Err(err) = self.transition(task, TaskStatus::Pending).await {
            tracing::error!(task = %task.key, error = %err, "cannot requeue a task for a new session");
            return;
        }
        match self.dispatch(run, task).await {
            Ok(()) => {
                self.notice(
                    issuer,
                    &format!("task:{}", task.id),
                    &format!(
                        "Task {}: its session could not carry on ({}); a new session has the task in the same directory (retry {retry}/{cap}).",
                        brief::task_ref(task),
                        clip(error)
                    ),
                    crossagents_core::NoticeClass::Silent,
                )
                .await;
            }
            Err(err) => {
                // The new session could not start: it is the issuer's now, told why.
                let why = format!("a new session could not take it over: {err}");
                task.report.failure = Some(why.clone());
                self.force_stalled(run, task).await;
                self.notice(
                    issuer,
                    &format!("task:{}", task.id),
                    &format!("Task {} is stalled: {why}", brief::task_ref(task)),
                    crossagents_core::NoticeClass::Decide,
                )
                .await;
            }
        }
    }

    /// Leaves the task `Stalled` when no transition leads there (it is `Pending`).
    async fn force_stalled(&self, run: &Run, task: &mut Task) {
        let from = task.status;
        task.status = TaskStatus::Stalled;
        task.updated_at = Utc::now();
        if let Err(err) = self.store.update_task(task).await {
            tracing::error!(task = %task.key, error = %err, "cannot mark a task stalled");
            return;
        }
        self.publish(EventKind::TaskStatusChanged {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            from,
            to: TaskStatus::Stalled,
            assignee: task.assignee,
        })
        .await;
    }
}

/// A run that could not start at all (its directory, say): recorded as one that failed, so
/// the count and the reason show in the task's history.
pub(crate) fn record_start_failure(task: &mut Task, error: &str, retried: bool) {
    let fault = classify(error);
    if let Some(open) = task.runs.last_mut()
        && open.outcome == TaskRunOutcome::Running
    {
        open.outcome = TaskRunOutcome::NoReport;
        open.ended_at = Some(Utc::now());
        open.note = Some("a run could not start".into());
    }
    let index = task.runs.len() as u32 + 1;
    task.runs.push(TaskRun {
        index,
        started_at: Utc::now(),
        ended_at: Some(Utc::now()),
        outcome: fault.outcome(),
        agent: None,
        message: None,
        note: Some(clip(error)),
        retried,
    });
}

/// The task is ending under its open run (cancelled, dropped, its run cancelled): close it
/// so the history says so rather than leaving it running forever.
pub(crate) fn close_open(task: &mut Task, outcome: TaskRunOutcome, note: Option<String>) {
    let _ = close(task, outcome, note, false);
}

#[cfg(test)]
mod tests;
