use serde_json::json;

use super::schema::{
    ALL, CONVERSATION, NEXT_ROUND, PLANNER, RUN, ToolDef, object, planned_task_schema,
    spec_schema, task_schema,
};

pub(super) const TOOLS_RUN: &[ToolDef] = &[
    ToolDef {
        name: "whoami",
        description: "Who you are here: role, permission groups, your run, the tasks you work on or issued, and the tools you can use.",
        groups: ALL,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "agent_list",
        description: "Your teammates and the sessions of your workspace: name, role, status, model, current tasks, state (idle, busy with which run's task, archived) and last execution. Archived sessions of your workspace are listed too.",
        groups: ALL,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "agent_get",
        description: "One teammate in detail: model, working directory, status and current tasks.",
        groups: ALL,
        schema: || object(json!({ "name": { "type": "string" } }), &["name"]),
    },
    ToolDef {
        name: "agent_send",
        description: "Send a message. `to` is a name, a list of names, or \"@team\" (everyone in your run). It arrives as a new turn, or after the recipient's current turn (`now: true` interrupts it instead). To answer a message, give `reply_to` with the id from its header (`Message from … (id …):`); `to` may then be left out, and the reply goes to whoever sent it. `task` names the task it is about. Returns the message ids. Retrying the same call is safe: identical messages within a minute, or the same idempotency_key, are sent once.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "to": { "oneOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                    "text": { "type": "string" },
                    "reply_to": { "type": "string", "description": "Id of the message this answers." },
                    "task": { "type": "string", "description": "Task key or id this is about." },
                    "now": { "type": "boolean" },
                    "idempotency_key": { "type": "string" }
                }),
                &["text"],
            )
        },
    },
    ToolDef {
        name: "message_withdraw",
        description: "Take back a message you sent that the recipient has not started on yet.",
        groups: ALL,
        schema: || {
            object(
                json!({ "message_id": { "type": "string" } }),
                &["message_id"],
            )
        },
    },
    ToolDef {
        name: "session_search",
        description: "Full-text search across past conversations of all sessions (user inputs, assistant replies, and conversation topics; supports English and Chinese). Returns snippets with agent_id, agent_name, and message_id so you can inspect full context via session_read.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "query": { "type": "string", "description": "Keywords or phrase to search for." },
                    "agent": { "type": "string", "description": "Optional agent name or id to restrict search to one session." },
                    "cwd": { "type": "string", "description": "Optional workspace path filter (pass \"current\" to restrict to your own workspace)." },
                    "include_archived": { "type": "boolean", "description": "Include archived sessions (default true)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 30, "description": "Maximum matches to return (default 10)." }
                }),
                &["query"],
            )
        },
    },
    ToolDef {
        name: "session_read",
        description: "Read turns from a session's transcript (useful after session_search). Pass `message_id` to center on a specific turn, or omit it to read the latest turns.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "agent": { "type": "string", "description": "Agent name or id." },
                    "message_id": { "type": "string", "description": "Optional message_id from session_search to center around." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Number of turns to return (default 8)." }
                }),
                &["agent"],
            )
        },
    },
    ToolDef {
        name: "remind_set",
        description: "Wake yourself later with a note: after_minutes, or at (RFC 3339). With task and only_if_open, it fires only if that task has not ended by then. A wait is cut to 7 days; when it was, the wake says the thing you waited for did not happen. The reminder arrives in your notices. At most 20 at a time.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "after_minutes": { "type": "number" },
                    "at": { "type": "string" },
                    "note": { "type": "string" },
                    "task": { "type": "string" },
                    "only_if_open": { "type": "boolean" }
                }),
                &["note"],
            )
        },
    },
    ToolDef {
        name: "remind_list",
        description: "Your pending reminders.",
        groups: ALL,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "remind_cancel",
        description: "Cancel one of your reminders by id.",
        groups: ALL,
        schema: || object(json!({ "id": { "type": "string" } }), &["id"]),
    },
    ToolDef {
        name: "watch",
        description: "Hear about a task (by key or id) or a teammate (by name) when something happens: on = done, failed, asked, stalled, idle or any (default any). News arrives in your notices, merged while you are busy. It never wakes you about your own turns or changes, lasts at most 7 days (then wakes you once that the wait ran out), closes when the task or run ends, and pauses itself after 3 triggers in a row with nobody in between or more than 12 in an hour (the person is told). At most 20 at a time.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "task": { "type": "string" },
                    "agent": { "type": "string" },
                    "on": { "type": "array", "items": { "type": "string", "enum": ["done", "failed", "asked", "stalled", "idle", "any"] } }
                }),
                &[],
            )
        },
    },
    ToolDef {
        name: "human_ask",
        description: "Ask the person a question and end your turn; the answer arrives as a message. Give options (and a default) when you can: depending on the run's policy, an unanswered question falls back to its default after a while (you are told when that happens), or asking is not allowed and you must decide yourself.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "text": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "default": { "type": "string", "description": "Used if nobody answers in time; defaults to the first option." },
                    "task": { "type": "string" }
                }),
                &["text"],
            )
        },
    },
    ToolDef {
        name: "human_notify",
        description: "Tell the person something that needs no answer: a milestone, a finished report, a risk.",
        groups: ALL,
        schema: || {
            object(
                json!({ "text": { "type": "string" }, "task": { "type": "string" } }),
                &["text"],
            )
        },
    },
    ToolDef {
        name: "note_write",
        description: "Write a shared note under a key (replacing what was there): conventions, decisions, interfaces, pitfalls. scope \"run\" (default, this run) or \"team\" (lasts across runs). text null deletes it (author or a lead only).",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "key": { "type": "string" },
                    "text": { "type": ["string", "null"] },
                    "scope": { "type": "string", "enum": ["run", "team"] }
                }),
                &["key", "text"],
            )
        },
    },
    ToolDef {
        name: "note_read",
        description: "Read a shared note by key (run notes first, then team notes, unless scope is given).",
        groups: ALL,
        schema: || {
            object(
                json!({ "key": { "type": "string" }, "scope": { "type": "string", "enum": ["run", "team"] } }),
                &["key"],
            )
        },
    },
    ToolDef {
        name: "note_list",
        description: "List shared notes, optionally by key prefix and scope, with the start of each.",
        groups: ALL,
        schema: || {
            object(
                json!({ "prefix": { "type": "string" }, "scope": { "type": "string", "enum": ["run", "team"] } }),
                &[],
            )
        },
    },
    ToolDef {
        name: "usage_get",
        description: "What your run has spent (cost, sessions, by agent), time used, and each account's quota windows.",
        groups: ALL,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "watch_list",
        description: "What you are watching.",
        groups: ALL,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "watch_cancel",
        description: "Stop a watch by id.",
        groups: ALL,
        schema: || object(json!({ "id": { "type": "string" } }), &["id"]),
    },
    ToolDef {
        name: "work_start",
        description: "Propose doing this on a branch of its own (a Work) instead of here: for a change worth reviewing before it lands, or one to split among teammates. The person sees a card and starts it or declines; nothing starts without them. The Work is led by a copy of you in a fresh checkout that cannot see this conversation, so write the request as a complete brief: the goal and everything agreed here.",
        groups: CONVERSATION,
        schema: || {
            object(
                json!({
                    "request": { "type": "string", "description": "The brief for the Work: what to do, and what was agreed in this conversation." },
                    "title": { "type": "string", "description": "A short title for the card and the run." },
                    "separate": { "type": "boolean", "description": "Set this when you already led a round in a work group and the person asked for a separate, independent Work rather than the next round there (which is run_next's job)." }
                }),
                &["request"],
            )
        },
    },
    ToolDef {
        name: "run_next",
        description: "Start the next round in your work group after your run ended. Write the person's request verbatim. Uses this group's plan policy. If moving your session must wait for this turn to end, returns status scheduled instead of a run id; the hub waits up to 120 seconds for you to be idle and notifies you if it fails. Creation then uses the GUI path and its existing bounds; after 120 seconds in creation a notice reports that it is still starting and has not been cancelled. A schedule is not persistent: a hub restart loses it, so call run_next again after restart. Set from to base to leave the previous round's unlanded changes behind.",
        groups: NEXT_ROUND,
        schema: || {
            object(
                json!({
                    "title": { "type": "string" },
                    "request": { "type": "string" },
                    "from": { "type": "string", "enum": ["base"] }
                }),
                &["title", "request"],
            )
        },
    },
    ToolDef {
        name: "plan_submit",
        description: "Submit the plan for your current run: the full list of tasks for workers. A task spec may include result_schema, a JSON Schema the worker must satisfy in task_complete.result. Each task is handed to its assignee, a teammate of your team: by default it opens a new segment on it (fresh: true: a new CLI session in the task's worktree, a clean context); write fresh: false to have it do the task in the conversation it has now. A teammate does one task at a time, so another task for the same teammate waits for it. Depending on the run's policy the person approves it first, or it starts at once. Write spec.scope.allow (the files each task will touch) for tasks that should run in parallel: a task with an empty allow may touch anything, so it runs one after another with every other task.",
        groups: PLANNER,
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "tasks": { "type": "array", "items": planned_task_schema() }
                },
                "required": ["tasks"]
            })
        },
    },
    ToolDef {
        name: "task_create",
        description: "Add tasks to your running run (same fields as plan_submit's tasks); spec.result_schema optionally defines a JSON Schema for the worker's result. They start once their dependencies are merged. Keys already in the run are left as they are. Like plan_submit, each task is handed to its assignee, in a new segment unless it says fresh: false; tasks that could not start (their teammate is busy, or out of quota) are listed in not_started with the reason, and start when it is free.",
        groups: RUN,
        schema: || {
            object(
                json!({ "tasks": { "type": "array", "items": planned_task_schema() } }),
                &["tasks"],
            )
        },
    },
    ToolDef {
        name: "task_list",
        description: "Tasks of your run: key, title, status, checks_ok (false means the checks did not pass; null: none ran), issuer, assignee, progress, open question. Filter with status, or mine (tasks you issued or work on).",
        groups: RUN,
        schema: || {
            object(
                json!({ "status": { "type": "string" }, "mine": { "type": "boolean" } }),
                &[],
            )
        },
    },
    ToolDef {
        name: "task_get",
        description: "One task in full: spec, report (worker summary, checks, diff stat, failure, question, review), branch, worktree, run branch, and handoff (where its work goes next and back, with the brief the receiver would get).",
        groups: RUN,
        schema: || {
            task_schema(
                json!({ "path": { "type": "string", "description": "JSON Pointer into report.result" } }),
            )
        },
    },
    ToolDef {
        name: "task_update",
        description: "Change a task you issued: title, spec, depends_on. Its worker gets the new version.",
        groups: RUN,
        schema: || {
            task_schema(json!({
                "title": { "type": "string" },
                "spec": spec_schema(),
                "depends_on": { "type": "array", "items": { "type": "string" } }
            }))
        },
    },
    ToolDef {
        name: "task_assign",
        description: "Give a task you issued to a teammate of your team (by name). By default `to` opens a new segment on it (fresh: true: a new CLI session in the task's worktree, a clean context); fresh: false has it do the task in the conversation it has now (restore: true brings back an archived one), and is refused with the reason when it cannot take it now. A started task keeps its worktree; the new worker continues from it and gets a handoff card (files changed, last word, rework notes, open questions). reason says why it changes hands.",
        groups: RUN,
        schema: || {
            task_schema(json!({
                "to": { "type": "string" },
                "reason": { "type": "string" },
                "fresh": { "type": "boolean", "description": "Default true: `to` opens a new segment in a new CLI session. false: `to` works on it in the conversation it has now. Left out for a teammate that already has the task, it goes on where it is, in the session it had (this wakes a stalled task); true starts it over in a new session" },
                "restore": { "type": "boolean", "description": "With fresh: false, restore `to` first if it is archived" }
            }))
        },
    },
    ToolDef {
        name: "task_cancel",
        description: "Cancel a task you issued. keep_branch keeps its branch for inspection.",
        groups: RUN,
        schema: || task_schema(json!({ "keep_branch": { "type": "boolean" } })),
    },
    ToolDef {
        name: "task_answer",
        description: "Answer the open question on a task you issued (replying to the question message with agent_send works too).",
        groups: RUN,
        schema: || task_schema(json!({ "answer": { "type": "string" } })),
    },
    ToolDef {
        name: "workspace_diff",
        description: "What a task changed against the run branch, committed or not: a unified diff (paths to narrow it; stat_only for a summary).",
        groups: RUN,
        schema: || {
            task_schema(
                json!({ "paths": { "type": "array", "items": { "type": "string" } }, "stat_only": { "type": "boolean" } }),
            )
        },
    },
    ToolDef {
        name: "workspace_read",
        description: "Read a file in a task's worktree (path relative to it), optionally a line range.",
        groups: RUN,
        schema: || {
            task_schema(
                json!({ "path": { "type": "string" }, "from_line": { "type": "integer" }, "to_line": { "type": "integer" } }),
            )
        },
    },
    ToolDef {
        name: "workspace_run",
        description: "Run a shell command in a task's worktree (tests, builds) and get exit code and output. Default limit 300 s, at most 1800.",
        groups: RUN,
        schema: || {
            task_schema(
                json!({ "command": { "type": "string" }, "timeout_secs": { "type": "integer" } }),
            )
        },
    },
    ToolDef {
        name: "gui_screenshot",
        description: "See the CrossAgents GUI as it looks in your working directory: renders a scenario of the GUI's mock preview (apps/gui/src/dev/scenarios.ts, e.g. \"running\", \"review\", \"solo\") in a hidden window and returns a PNG. For checking GUI changes; add a scenario for a new screen first. For a phone screenshot pass width 390, height 844 and mobile true (width alone gives a narrow desktop, not a phone). Needs `npm --prefix apps/gui ci` once.",
        groups: ALL,
        schema: || {
            object(
                json!({
                    "scenario": { "type": "string", "description": "Scenario key; default \"running\"." },
                    "route": { "type": "string", "description": "Page to open instead of the scenario's own, e.g. \"#/usage\"." },
                    "width": { "type": "integer", "description": "Default 1280." },
                    "height": { "type": "integer", "description": "Default 800, 320–1600." },
                    "mobile": { "type": "boolean", "description": "Phone emulation: mobile viewport with touch, so `pointer: coarse` holds. Default false." },
                    "theme": { "type": "string", "enum": ["light", "dark"] },
                    "wait_ms": { "type": "integer", "description": "How long the page runs before the picture (its script plays meanwhile). Default 1500." }
                }),
                &[],
            )
        },
    },
    ToolDef {
        name: "checks_run",
        description: "Run a task's spec.acceptance commands and get the results.",
        groups: RUN,
        schema: || task_schema(json!({})),
    },
    ToolDef {
        name: "review_request",
        description: "Ask a reviewer (a teammate by name, else the task's or run's reviewer) for a verdict on a task reported done; its verdict comes back to you. The reviewer opens a new segment on the review by default (a new CLI session in the task's worktree); fresh: false has it do it in the conversation it has now. A reviewer that is busy with another task reviews when it is free.",
        groups: RUN,
        schema: || {
            task_schema(json!({
                "reviewer": { "type": "string" },
                "focus": { "type": "string" },
                "fresh": { "type": "boolean", "description": "false: the reviewer works in the conversation it has now (default: a new segment in a new session)" },
                "restore": { "type": "boolean", "description": "With fresh: false, restore the reviewer first if it is archived" }
            }))
        },
    },
    ToolDef {
        name: "task_accept",
        description: "Merge a task you issued into the run branch. Only a verified task is accepted plainly: every check passed, and nothing changed after they ran; only the verified commit is merged (nothing the worker wrote afterwards). Refused while the task is still being verified (force does not bypass that). Accepting without a verification - checks that failed or never ran, a task with no checks, a verification the hub restarted out of, a stalled task, or work done after the checks - takes force: true and a non-empty reason, which is recorded. On a conflict nothing changes and you get the conflicting files and hunks. message is the commit message, written the way the project's rules ask (default: \"<key>: <title>\"). With spec.next set on the task, accepting also releases the next step it names (next_step says which). Give `tasks` (a list of task keys or ids) to accept several at once: each is handled on its own and each result comes back in `results`.",
        groups: RUN,
        schema: || {
            let mut schema = task_schema(json!({
                "message": { "type": "string" },
                "force": { "type": "boolean", "description": "Accept although nothing verified it; needs reason, and is recorded" },
                "reason": { "type": "string", "description": "Why you accept it unverified (required with force)" }
            }));
            // Either one task or several: `task` is not required when `tasks` is given.
            schema["properties"]["tasks"] = json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "Several tasks to accept, one result each. Use instead of task."
            });
            schema["required"] = json!([]);
            schema
        },
    },
    ToolDef {
        name: "task_verify",
        description: "Run a task's acceptance checks again on its current worktree, or for the first time after the hub restarted before they finished; the result comes back to you as a message. For a task whose report is ready (passed). With only_failed: true only the commands that failed or timed out last time run again, and the passing results are kept; it is refused when nothing failed.",
        groups: RUN,
        schema: || {
            task_schema(json!({
                "only_failed": { "type": "boolean", "description": "Rerun only the checks that failed last time (their passing results are kept). Default false: the whole group." }
            }))
        },
    },
    ToolDef {
        name: "task_rework",
        description: "Send a task you issued back to its worker with notes on what to fix.",
        groups: RUN,
        schema: || task_schema(json!({ "notes": { "type": "string" } })),
    },
    ToolDef {
        name: "handoff_preview",
        description: "Preview the workflow handoff a task's spec sets, before it moves: where its work goes when you accept it (spec.next — a step's key, which is released, or a teammate's name, for whom the hub opens the next step), where it goes back when it is sent back (spec.on_reject, by task_rework or a review that fails), who receives it, and the brief that receiver will get. Read-only: nothing moves, nothing is sent, nothing changes.",
        groups: PLANNER,
        schema: || task_schema(json!({})),
    },
    ToolDef {
        name: "task_drop",
        description: "Discard a task's result and branch. requeue starts it over (task_assign first for another worker); otherwise it is cancelled.",
        groups: RUN,
        schema: || {
            task_schema(json!({ "requeue": { "type": "boolean" }, "reason": { "type": "string" } }))
        },
    },
    ToolDef {
        name: "branch_sync",
        description: "Merge the run branch (work merged since the task started) into a task's worktree; returns conflicts if any.",
        groups: RUN,
        schema: || task_schema(json!({})),
    },
];
