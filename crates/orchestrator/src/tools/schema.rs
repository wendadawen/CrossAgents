use serde_json::{Value, json};

use crate::messaging::Group;
use crate::plan::{KEY_CHARS, KEY_MAX, KEY_MIN, KEY_RESERVED};

pub(super) const ALL: &[Group] = &[Group::Everyone];
/// Browser tools are available to standalone chats and work-group members.
pub(super) const BROWSER: &[Group] = &[Group::Browser, Group::Everyone];
/// Anyone a run holds: tasks, their worktrees and checks exist only in a run.
pub(super) const RUN: &[Group] = &[Group::Lead, Group::Assignee, Group::Reviewer];
pub(super) const PLANNER: &[Group] = &[Group::Lead];
pub(super) const WORKER: &[Group] = &[Group::Assignee];
pub(super) const REVIEWER: &[Group] = &[Group::Reviewer];
pub(super) const RECRUITERS: &[Group] = &[Group::Lead];
pub(super) const NEXT_ROUND: &[Group] = &[Group::ContinueRun];

pub(super) struct ToolDef {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) groups: &'static [Group],
    pub(super) schema: fn() -> Value,
}

pub(super) fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// A task by `task_id`, plus `extra` fields (all required).
pub(super) fn task_id_schema(extra: Value) -> Value {
    task_ref_schema("task_id", "The task_id from your brief.", extra, true)
}

/// A task by key (`auth`, `#auth`) or id, plus optional `extra` fields.
pub(super) fn task_schema(extra: Value) -> Value {
    task_ref_schema("task", TASK_REF_DESCRIPTION, extra, false)
}

const TASK_REF_DESCRIPTION: &str = "Task key (e.g. \"auth\") or task id.";

/// A task by key or id, plus required `extra` fields.
pub(super) fn task_schema_required(extra: Value) -> Value {
    task_ref_schema("task", TASK_REF_DESCRIPTION, extra, true)
}

fn task_ref_schema(key: &str, description: &str, extra: Value, require_extra: bool) -> Value {
    let mut properties = json!({ key: { "type": "string", "description": description } });
    let mut required = vec![json!(key)];
    if let Value::Object(fields) = extra {
        for (name, schema) in fields {
            if require_extra {
                required.push(json!(name));
            }
            properties[&name] = schema;
        }
    }
    json!({ "type": "object", "properties": properties, "required": required })
}

pub(super) fn planned_task_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "key": {
                "type": "string",
                "description": "Short unique task key.",
                "minLength": KEY_MIN,
                "maxLength": KEY_MAX,
                "pattern": format!("^[{KEY_CHARS}]+$"),
                "not": { "const": KEY_RESERVED }
            },
            "title": { "type": "string" },
            "spec": spec_schema(),
            "depends_on": { "type": "array", "items": { "type": "string" } },
            "assignee": { "type": "string", "description": "Name of the teammate who does this task: a member of this run's team (see your kickoff's roster and agent_list), or you yourself. Omit to let the hub automatically choose a teammate when the task can start. The task is handed to that teammate itself." },
            "fresh": { "type": "boolean", "description": "Default true: the assignee opens a new segment of its own on this task — it moves into the task's worktree in a new CLI session, from a clean context, and goes home when the task ends. false: it works on the task in the conversation it has now; refused (with the reason) when it is busy with a person or another run, archived, or cannot move. A teammate does one task at a time: while it is busy the task waits" },
            "restore": { "type": "boolean", "description": "With fresh: false, restore the assignee first if it is archived" },
            "reviewer": { "type": "string", "description": "Name of the teammate to review it (e.g. a security reviewer on your team)" },
            "reviewer_fresh": { "type": "boolean", "description": "Like fresh, for the reviewer: true (default) a new segment in a new session, false its own conversation" }
        },
        "required": ["key", "title", "spec"]
    })
}

pub(super) fn spec_schema() -> Value {
    let strings = json!({ "type": "array", "items": { "type": "string" } });
    json!({
        "type": "object",
        "properties": {
            "goal": { "type": "string", "description": "Short: what to change and why, decisions the worker cannot guess, what done looks like. Point at code by path:line (or in references) instead of pasting it." },
            "scope": {
                "type": "object",
                "properties": { "allow": strings, "deny": strings }
            },
            "interfaces": strings,
            "acceptance": { "type": "array", "items": { "type": "string" }, "description": "Optional shell commands the hub runs when the worker reports done." },
            "references": strings,
            "result_schema": { "type": "object", "description": "JSON Schema for the required structured result." },
            "stage": { "type": "integer", "description": "Optional stage: tasks of a later stage start only once every task of an earlier stage has ended, and you are woken when each stage's batch ends. Omit for no staging." },
            "next": { "type": "string", "description": "Optional: where the work goes when this task is accepted — a task key of this run (released then), or a teammate's name (the hub opens the next step for them). Omit for no routing." },
            "on_reject": { "type": "string", "description": "Optional: where work goes back when it is sent back (task_rework, or a review that fails) — a task key (its worker takes it again) or a teammate's name. Omit to leave it with its own worker." },
            "max_returns": { "type": "integer", "minimum": 0, "description": "Optional: how many times a review may send this task back to its worker before the lead decides. Default 3." }
        },
        "required": ["goal"]
    })
}
