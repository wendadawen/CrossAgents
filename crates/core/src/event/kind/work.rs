// Rust cannot expand a macro in enum-variant position. Compose the work and task
// variants into the single EventKind declaration, in their wire order.
macro_rules! with_work_events {
    (
        $(#[$attr:meta])*
        $vis:vis enum $name:ident {
            before { $($before:tt)* }
            after { $($after:tt)* }
        }
    ) => {
        $(#[$attr])*
        $vis enum $name {
            $($before)*
            #[serde(rename = "work.created")]
            WorkCreated { work: crate::Work },
            #[serde(rename = "work.updated")]
            WorkUpdated { work: crate::Work },
            #[serde(rename = "run.created")]
            RunCreated { run: Box<Run> },
            #[serde(rename = "run.continuation_changed")]
            RunContinuationChanged {
                id: RunId,
                state: crate::model::ContinuationState,
            },
            #[serde(rename = "run.status_changed")]
            RunStatusChanged {
                id: RunId,
                from: RunStatus,
                to: RunStatus,
                note: Option<String>,
            },
            /// The planner submitted a plan; `tasks` are the task keys in plan order.
            #[serde(rename = "run.plan_submitted")]
            RunPlanSubmitted { id: RunId, tasks: Vec<String> },
            #[serde(rename = "task.status_changed")]
            TaskStatusChanged {
                run_id: RunId,
                id: TaskId,
                key: String,
                from: TaskStatus,
                to: TaskStatus,
                assignee: Option<AgentId>,
            },
            /// The assignee's one-line progress (`task_progress`).
            #[serde(rename = "task.progress")]
            TaskProgress {
                run_id: RunId,
                id: TaskId,
                key: String,
                text: String,
            },
            /// The task went to another account or teammate than planned, because of quota. `to` is the worker that now has it.
            #[serde(rename = "task.rerouted")]
            TaskRerouted {
                run_id: RunId,
                id: TaskId,
                key: String,
                to: AgentId,
                reason: String,
            },
            /// A worker was dispatched for the task: the same-vendor accounts weighed, best first,
            /// and the one it got. Sent for every dispatch, not only when quota moved it.
            #[serde(rename = "task.routed")]
            TaskRouted {
                run_id: RunId,
                id: TaskId,
                key: String,
                /// The account the worker runs on; `None` when routing knew no account.
                #[serde(default)]
                account: Option<String>,
                #[serde(default)]
                candidates: Vec<AccountCandidate>,
            },
            /// The task changed hands; `handoff` is the card, also stored on the task. Published
            /// before the new worker gets its first message.
            #[serde(rename = "task.handed_off")]
            TaskHandedOff {
                run_id: RunId,
                handoff: crate::handoff::Handoff,
            },
            /// An attempt to run a command in the task's worktree (`workspace_run`), on behalf of `by`.
            #[serde(rename = "task.command")]
            TaskCommand {
                run_id: RunId,
                id: TaskId,
                key: String,
                by: AgentId,
                command: String,
                #[serde(default)]
                execution_id: Option<crate::exec::ExecutionId>,
                #[serde(default)]
                outcome: crate::exec::ExecutionOutcome,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                duration_ms: u64,
            },
            /// Acceptance check attempt, including checks that did not start.
            #[serde(rename = "task.checked")]
            TaskChecked {
                run_id: RunId,
                id: TaskId,
                key: String,
                /// The complete effective command list. Empty for historical events without
                /// coverage evidence, which cannot establish that the group passed.
                #[serde(default)]
                expected_commands: Vec<String>,
                checks: Vec<CheckResult>,
            },
            $($after)*
        }
    };
}

pub(super) use with_work_events;
