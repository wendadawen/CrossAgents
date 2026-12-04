use std::time::{Duration, Instant};

use crossagents_core::{
    Agent, CheckResult, CoreError, EventKind, RunStatus, TaskId, TaskRunOutcome, TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{READ_LIMIT, RUN_DEFAULT, RUN_MAX, clip, inside};
use crate::brief;
use crate::engine::Orchestrator;
use crate::tools::args;

impl Orchestrator {
    pub(crate) async fn ask(
        &self,
        caller: &Agent,
        id: TaskId,
        question: String,
    ) -> Result<Value, CoreError> {
        let (run, _) = self.task_of(id).await?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(id).await?;
        Self::require_assignee(&task, caller)?;
        if task.status == TaskStatus::WaitingAnswer
            && task.report.question.as_deref() == Some(&question)
        {
            return Ok(json!({ "question_id": task.report.question_message, "repeated": true }));
        }
        // Asked again while the first waits: the worker learned more (it synced, it read
        // further). The new wording replaces the open question; refusing it left the worker
        // unable to ask while its answer sat behind its own turn.
        let replaces = (task.status == TaskStatus::WaitingAnswer)
            .then_some(task.report.question_message)
            .flatten();
        let message = self.relay(
            task.issuer_or(run.planner),
            caller.id,
            format!(
                "{}\n\n---\nquestion about task {}",
                question.trim(),
                brief::task_ref(&task)
            ),
            None,
        );
        task.report.question = Some(question);
        task.report.question_message = Some(message);
        // The turn ended with a question; the answer starts the next run.
        crate::attempts::close(&mut task, TaskRunOutcome::Asked, None, false);
        if replaces.is_some() {
            self.store_task(&mut task).await?;
        } else {
            self.transition(&mut task, TaskStatus::WaitingAnswer)
                .await?;
        }
        let mut out = json!({ "question_id": message, "next": "End your turn; the answer arrives as a message." });
        if let Some(old) = replaces {
            out["replaces"] = json!(old);
        }
        Ok(out)
    }

    /// The issuer answers the open question (or replies to the message that carried it).
    /// `true` when the worker reads it only after the turn it is in: it waits in its line.
    pub(crate) async fn answer(
        &self,
        caller: &Agent,
        id: TaskId,
        answer: String,
    ) -> Result<bool, CoreError> {
        let (run, _) = self.task_of(id).await?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(id).await?;
        Self::require_issuer(&run, &task, caller)?;
        if task.status != TaskStatus::WaitingAnswer {
            // An answer already given is not lost when the worker seems not to have it: it
            // waits behind the worker's running turn.
            return Err(CoreError::Conflict(format!(
                "#{} has no open question (it is {:?}); an answer you already gave reaches the worker when its current turn ends",
                task.key, task.status
            )));
        }
        let question = task.report.question_message.take();
        task.report.question = None;
        self.transition(&mut task, TaskStatus::Running).await?;
        let mut queued = false;
        if let Some(worker) = task.assignee {
            queued = self.host.is_busy(worker).await;
            // The answer starts the worker's next run.
            let envelope = self.relay_envelope(
                caller.id,
                format!(
                    "{}\n\n---\nanswer about task #{}\ntask_id: {}",
                    answer.trim(),
                    task.key,
                    task.id
                ),
            );
            let envelope = crossagents_core::Envelope {
                reply_to: question,
                ..envelope
            };
            crate::attempts::begin(&mut task, Some(worker), Some(envelope.id));
            self.store_task(&mut task).await?;
            self.send_in_background(worker, envelope);
        }
        Ok(queued)
    }

    /// Closes an open question when the issuer answered with a plain reply to it.
    pub(crate) async fn reply_closes_question(
        &self,
        caller: &Agent,
        reply_to: crossagents_core::MessageId,
    ) {
        let Ok(runs) = self.store.list_runs().await else {
            return;
        };
        for run in runs.into_iter().filter(|r| r.status == RunStatus::Running) {
            let Ok(tasks) = self.store.list_tasks(run.id).await else {
                continue;
            };
            if let Some(task) = tasks.into_iter().find(|t| {
                t.status == TaskStatus::WaitingAnswer && t.report.question_message == Some(reply_to)
            }) {
                let _guard = self.lock(run.id).await;
                let Ok(mut task) = self.store.get_task(task.id).await else {
                    return;
                };
                if task.issuer_or(run.planner) != caller.id
                    || task.status != TaskStatus::WaitingAnswer
                {
                    return;
                }
                task.report.question = None;
                task.report.question_message = None;
                if let Some(worker) = task.assignee {
                    crate::attempts::begin(&mut task, Some(worker), None);
                }
                let _ = self.transition(&mut task, TaskStatus::Running).await;
                return;
            }
        }
    }

    // -----------------------------------------------------------------------------------
    // Checking (issuer, lead, reviewer)

    pub(crate) async fn workspace_diff(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            paths: Vec<String>,
            #[serde(default)]
            stat_only: bool,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_insider(&run, &task, caller)?;
        let a: A = args(input)?;
        let dir = Self::worktree(&task)?;
        let (base, _) = self.base_of(&run, &task).await?;
        if a.stat_only {
            let stat = self.ws_for(&run).diff_stat(&dir, &base).await?;
            return Ok(json!({ "base": base, "stat": stat }));
        }
        let diff = self.ws_for(&run).diff(&dir, &base, &a.paths).await?;
        Ok(json!({ "base": base, "diff": clip(diff, READ_LIMIT) }))
    }

    pub(crate) async fn workspace_read(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            path: String,
            #[serde(default)]
            from_line: Option<usize>,
            #[serde(default)]
            to_line: Option<usize>,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_insider(&run, &task, caller)?;
        let a: A = args(input)?;
        let dir = Self::worktree(&task)?;
        let path = inside(&dir, &a.path)?;
        let text = tokio::fs::read_to_string(&path)
            .await
            .map_err(|e| CoreError::Conflict(format!("cannot read {}: {e}", a.path)))?;
        let from = a.from_line.unwrap_or(1).max(1);
        let lines: Vec<&str> = text.lines().collect();
        let to = a.to_line.unwrap_or(lines.len()).min(lines.len());
        let slice = if from > to {
            String::new()
        } else {
            lines[from - 1..to].join("\n")
        };
        Ok(
            json!({ "path": a.path, "from_line": from, "to_line": to, "lines": lines.len(), "text": clip(slice, READ_LIMIT) }),
        )
    }

    pub(crate) async fn workspace_run(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            command: String,
            #[serde(default)]
            timeout_secs: Option<u64>,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_insider(&run, &task, caller)?;
        if task.assignee == Some(caller.id) && task.issuer_or(run.planner) != caller.id {
            return Err(CoreError::Conflict(
                "run commands in your own shell; workspace_run is for whoever checks the task"
                    .into(),
            ));
        }
        let a: A = args(input)?;
        let dir = Self::worktree(&task)?;
        let limit = a
            .timeout_secs
            .map_or(RUN_DEFAULT, Duration::from_secs)
            .min(RUN_MAX);
        let started = Instant::now();
        let result = self
            .verifier
            .check_within(&dir, std::slice::from_ref(&a.command), limit)
            .await
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                crate::verify::invalid_command(a.command.clone(), "empty command".into())
            });
        let duration_ms = started.elapsed().as_millis() as u64;
        self.publish(EventKind::TaskCommand {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            by: caller.id,
            command: a.command,
            execution_id: result.execution_id,
            outcome: result.outcome,
            duration_ms,
        })
        .await;
        Ok(json!({
            "execution_id": result.execution_id,
            "outcome": result.outcome,
            "exit_code": result.exit_code(),
            "passed": result.passed(),
            "duration_ms": duration_ms,
            "output": result.output,
        }))
    }

    pub(crate) async fn checks_run(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_insider(&run, &task, caller)?;
        let dir = Self::worktree(&task)?;
        let (base, _) = self.base_of(&run, &task).await?;
        let plan = self.task_checks(&run, &task, &dir, &base).await;
        if plan.declared.is_empty() {
            return Err(CoreError::Conflict(format!(
                "#{} has no checks; use workspace_run, or add spec.acceptance with task_update",
                task.key
            )));
        }
        let started = std::time::Instant::now();
        let checks = self
            .verifier
            .check_with(&dir, &plan.declared, plan.timeout, &plan.env)
            .await;
        let check_ms = started.elapsed().as_millis() as u64;
        let passed = CheckResult::matches_commands(&checks, &plan.declared);
        let _guard = self.lock(run.id).await;
        let before = task.updated_at;
        let mut task = self.store.get_task(task.id).await?;
        // A diagnostic invocation has no verification token or verified Git SHA. Its
        // event and response are authoritative about that execution alone; they must
        // never replace results already bound to a formal verification receipt.
        if task.updated_at == before
            && !task.status.is_terminal()
            && task.status != TaskStatus::Verifying
            && task.report.receipt.is_none()
            && task.report.verified_sha.is_none()
        {
            task.report.checks = checks.clone();
            self.store_task(&mut task).await?;
        }
        self.publish(EventKind::TaskCheckTimed {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            duration_ms: check_ms,
        })
        .await;
        self.publish(EventKind::TaskChecked {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            expected_commands: plan.declared,
            checks: checks.clone(),
        })
        .await;
        Ok(json!({ "passed": passed, "summary": brief::checks(&checks), "checks": checks }))
    }
}
