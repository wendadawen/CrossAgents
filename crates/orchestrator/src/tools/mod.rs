//! Collaboration tools: definitions by permission
//! group and dispatch.

pub(crate) mod address;
mod defs_extra;
mod defs_run;
mod schema;

use std::sync::Arc;

use crossagents_core::tool_lifecycle::{
    FailureEvidence, McpFailureReason, RefusalEvidence, SuccessEvidence, ToolOutcome,
    UnknownEvidence,
};
use crossagents_core::{Agent, CoreError, RunStatus, ToolInfo};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::engine::Orchestrator;
use crate::plan;
use defs_extra::TOOLS_EXTRA;
use defs_run::TOOLS_RUN;
use schema::ToolDef;

fn all_tools() -> impl Iterator<Item = &'static ToolDef> {
    TOOLS_RUN.iter().chain(TOOLS_EXTRA.iter())
}

fn tool_result_outcome(result: &Result<Value, CoreError>) -> ToolOutcome {
    match result {
        Ok(_) => ToolOutcome::Succeeded {
            evidence: SuccessEvidence::McpResult,
        },
        Err(error) => tool_error_outcome(error),
    }
}

fn tool_error_outcome(error: &CoreError) -> ToolOutcome {
    let reason = match error {
        CoreError::Conflict(_)
        | CoreError::ConflictFiles { .. }
        | CoreError::Busy(_)
        | CoreError::InvalidTransition { .. }
        | CoreError::Unsupported(_) => {
            return ToolOutcome::Refused {
                evidence: RefusalEvidence::McpBusinessRefused,
            };
        }
        CoreError::Storage(_) | CoreError::OutcomeUnknown(_) => {
            return ToolOutcome::Unknown {
                evidence: UnknownEvidence::McpOutcomeUnconfirmed,
            };
        }
        CoreError::InvalidName(_) => McpFailureReason::InvalidArguments,
        CoreError::NotFound { .. } => McpFailureReason::NotFound,
        CoreError::Agent(_) => McpFailureReason::AgentError,
    };
    ToolOutcome::Failed {
        evidence: FailureEvidence::McpResult { reason },
    }
}

pub(crate) fn args<T: DeserializeOwned>(value: Value) -> Result<T, CoreError> {
    serde_json::from_value(if value.is_null() { json!({}) } else { value })
        .map_err(|e| CoreError::Conflict(format!("invalid arguments: {e}")))
}

fn push_agent(scope: &mut Vec<Agent>, agent: Agent) {
    if scope.iter().all(|known| known.id != agent.id) {
        scope.push(agent);
    }
}

/// Single-use admission, bound to the authenticated caller and registered tool.
/// Constructed only by the existing group and run policy checks.
pub struct AdmittedTool<'a> {
    orchestrator: &'a Arc<Orchestrator>,
    caller: &'a Agent,
    name: &'static str,
}

impl AdmittedTool<'_> {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub async fn execute(self, input: Value) -> (Result<Value, CoreError>, ToolOutcome) {
        let result = self
            .orchestrator
            .dispatch_tool(self.caller, self.name, input)
            .await;
        let outcome = tool_result_outcome(&result);
        (result, outcome)
    }
}

impl Orchestrator {
    /// Resolves `raw` (a display name or an agent id) against `scope` only.
    ///
    /// The lists passed in are the whole permission decision: a name or id outside
    /// them is refused, and a name shared by more than one agent is refused.
    pub(crate) async fn resolve_address(
        &self,
        raw: &str,
        scope: &[Agent],
    ) -> Result<address::Resolved, CoreError> {
        let outside = self
            .store
            .list_agents()
            .await?
            .into_iter()
            .filter(|agent| scope.iter().all(|known| known.id != agent.id))
            .collect::<Vec<_>>();
        Ok(match address::match_address(raw, scope, &outside) {
            address::AddressMatch::One(agent) => address::Resolved::One(agent.clone()),
            address::AddressMatch::OutOfScope { outside } => {
                address::Resolved::OutOfScope(outside.cloned())
            }
            address::AddressMatch::Ambiguous { count } => address::Resolved::Ambiguous(count),
        })
    }

    /// Who `caller` may name on a collaboration tool: everyone in its workspace,
    /// and the run's teammates when one is in progress (their home may differ).
    pub(crate) async fn collab_scope(&self, caller: &Agent) -> Result<Vec<Agent>, CoreError> {
        let mut scope = Vec::new();
        let Some(work_id) = self.store.team_work(caller.id).await? else {
            return Ok(scope);
        };
        let work = self.store.get_work(work_id).await?;
        for id in std::iter::once(work.lead).chain(work.team) {
            if let Ok(agent) = self.store.get_agent(id).await {
                push_agent(&mut scope, agent);
            }
        }
        if let Some((run, tasks)) = self.run_of(caller.id).await? {
            for agent in self.assignment_scope(&run).await? {
                push_agent(&mut scope, agent);
            }
            for id in tasks
                .iter()
                .flat_map(|task| [task.assignee, task.reviewer].into_iter().flatten())
            {
                if scope.iter().any(|agent| agent.id == id) {
                    continue;
                }
                if let Ok(agent) = self.store.get_agent(id).await {
                    push_agent(&mut scope, agent);
                }
            }
        }
        let mut owned = Vec::new();
        for agent in scope {
            if self.store.team_work(agent.id).await? == Some(work_id) {
                owned.push(agent);
            }
        }
        Ok(owned)
    }

    /// A teammate `caller` may address, by name or id, in [`Self::collab_scope`].
    pub(crate) async fn address_workspace(
        &self,
        caller: &Agent,
        raw: &str,
    ) -> Result<Agent, CoreError> {
        let scope = self.collab_scope(caller).await?;
        self.resolve_address(raw, &scope)
            .await?
            .into_agent(raw, "your work group")
    }

    /// The tools `agent` may call, by its permission groups.
    pub async fn tools_for(&self, agent: &Agent) -> Vec<ToolInfo> {
        let groups = self.groups(agent).await;
        all_tools()
            .filter(|t| t.groups.iter().any(|g| groups.contains(g)))
            .map(|t| ToolInfo {
                name: t.name.to_owned(),
                description: t.description.to_owned(),
                input_schema: (t.schema)(),
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) async fn call_tool(
        self: &Arc<Self>,
        caller: &Agent,
        name: &str,
        input: Value,
    ) -> Result<Value, CoreError> {
        let admitted = self
            .admit_tool(caller, name)
            .await
            .map_err(|(error, _)| error)?;
        admitted.execute(input).await.0
    }

    /// Only registered names may be used as audit labels. The route segment for an
    /// unknown tool is arbitrary caller-controlled text.
    pub fn canonical_tool_name(name: &str) -> Option<&'static str> {
        all_tools()
            .find(|tool| tool.name == name)
            .map(|tool| tool.name)
    }

    /// Evaluate the existing policy prior to the execution owner's durable start.
    pub async fn admit_tool<'a>(
        self: &'a Arc<Self>,
        caller: &'a Agent,
        name: &str,
    ) -> Result<AdmittedTool<'a>, (CoreError, ToolOutcome)> {
        let tool = all_tools().find(|t| t.name == name).ok_or_else(|| {
            (
                CoreError::NotFound {
                    kind: "tool",
                    id: name.to_owned(),
                },
                ToolOutcome::Failed {
                    evidence: FailureEvidence::McpResult {
                        reason: McpFailureReason::UnknownTool,
                    },
                },
            )
        })?;
        let groups = self.groups(caller).await;
        if !tool.groups.iter().any(|g| groups.contains(g)) {
            return Err((
                CoreError::Conflict(format!(
                    "{name} is not available to you (your groups: {})",
                    groups
                        .iter()
                        .map(|g| g.name())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                ToolOutcome::Refused {
                    evidence: RefusalEvidence::McpAdmissionDenied,
                },
            ));
        }
        if matches!(name, "plan_submit" | "task_create")
            && let Some((run, _)) = self.run_of(caller.id).await.map_err(|error| {
                let outcome = tool_error_outcome(&error);
                (error, outcome)
            })?
            && run.planner == caller.id
            && run.is_waiting_for_user()
        {
            return Err((CoreError::Conflict("the person asked to keep this round open for discussion; call run_resume when instructed to continue work".into()), ToolOutcome::Refused { evidence: RefusalEvidence::McpAdmissionDenied }));
        }
        Ok(AdmittedTool {
            orchestrator: self,
            caller,
            name: tool.name,
        })
    }

    async fn dispatch_tool(
        self: &Arc<Self>,
        caller: &Agent,
        name: &str,
        input: Value,
    ) -> Result<Value, CoreError> {
        match name {
            "whoami" => {
                let tools = self
                    .tools_for(caller)
                    .await
                    .into_iter()
                    .map(|t| t.name)
                    .collect();
                self.whoami(caller, tools).await
            }
            "agent_list" => self.agent_list(caller).await,
            "agent_get" => {
                #[derive(Deserialize)]
                struct A {
                    name: String,
                }
                let a: A = args(input)?;
                self.agent_get(caller, &a.name).await
            }
            "agent_send" => self.agent_send(caller, input).await,
            "message_withdraw" => self.message_withdraw(caller, input).await,
            "remind_set" => self.remind_set(caller, input).await,
            "remind_list" => self.remind_list(caller).await,
            "remind_cancel" => self.remind_cancel(caller, input).await,
            "watch" => self.watch_add(caller, input).await,
            "watch_list" => self.watch_list(caller).await,
            "watch_cancel" => self.watch_cancel(caller, input).await,
            "note_write" => self.note_write(caller, input).await,
            "note_read" => self.note_read(caller, input).await,
            "note_list" => self.note_list(caller, input).await,
            "usage_get" => self.usage_get(caller).await,
            "human_ask" => self.human_ask(caller, input).await,
            "human_notify" => self.human_notify(caller, input).await,
            "run_next" => self.run_next(caller, input).await,
            "plan_submit" => {
                #[derive(Deserialize)]
                struct A {
                    tasks: Vec<crate::plan::PlannedTaskInput>,
                }
                let a: A = args(input)?;
                let run = self.submit_plan(caller, a.tasks).await?;
                let next = if run.status == RunStatus::AwaitingApproval {
                    "The plan waits for the person's approval. End your turn now."
                } else {
                    "The plan started at once (the run's policy). End your turn now."
                };
                let mut out = json!({ "run_id": run.id, "status": run.status, "tasks": run.plan.len(), "next": next });
                let empty = plan::empty_scope_keys(&run.plan);
                if !empty.is_empty() {
                    let keys = empty
                        .iter()
                        .map(|k| format!("#{k}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let verb = if empty.len() == 1 { "has" } else { "have" };
                    out["scope_warning"] = json!(format!(
                        "{keys} {verb} an empty spec.scope.allow: the scheduler treats that as \"may touch any file\", so each of them runs one after another with every other task. To let them run in parallel, list the files each will change in spec.scope.allow, with no overlap between tasks."
                    ));
                }
                Ok(out)
            }
            "task_create" => self.task_create(caller, input).await,
            "task_list" => self.task_list(caller, input).await,
            "task_get" => self.task_get(caller, input).await,
            "task_update" => self.task_update(caller, input).await,
            "task_assign" => self.task_assign(caller, input).await,
            "task_cancel" => self.task_cancel(caller, input).await,
            "task_answer" => {
                #[derive(Deserialize)]
                struct A {
                    answer: String,
                }
                let task = self.task_ref(caller, &input).await?;
                let a: A = args(input)?;
                if self.answer(caller, task, a.answer).await? {
                    Ok(json!({
                        "delivered": true,
                        "read": "after_current_turn",
                        "note": "The worker is in a turn: your answer waits in its line and is read when that turn ends. Interrupting it (agent_send now) puts other messages ahead of the answer."
                    }))
                } else {
                    Ok(json!({ "delivered": true, "read": "now" }))
                }
            }
            "workspace_diff" => self.workspace_diff(caller, input).await,
            "workspace_read" => self.workspace_read(caller, input).await,
            "workspace_run" => self.workspace_run(caller, input).await,
            "checks_run" => self.checks_run(caller, input).await,
            "gui_screenshot" => self.gui_screenshot(caller, input).await,
            "review_request" => self.review_request(caller, input).await,
            "task_accept" => self.task_accept_all(caller, input).await,
            "task_verify" => self.task_verify(caller, input).await,
            "task_rework" => self.task_rework(caller, input).await,
            "handoff_preview" => self.handoff_preview_tool(caller, input).await,
            "task_drop" => self.task_drop(caller, input).await,
            "branch_sync" => self.branch_sync(caller, input).await,
            "task_progress" => self.task_progress(caller, input).await,
            "run_wait" => self.run_wait_tool(caller, input).await,
            "run_resume" => self.run_resume_tool(caller).await,
            "run_land" => self.run_land_tool(caller, input).await,
            "agent_spawn" => self.agent_spawn(caller, input).await,
            "agent_retire" => self.agent_retire(caller, input).await,
            "agent_set_model" => self.agent_set_model(caller, input).await,
            "agent_interrupt" => self.agent_interrupt(caller, input).await,
            "run_finish" => self.run_finish_tool(caller, input).await,
            "run_apply" => self.run_apply_tool(caller, input).await,
            "task_complete" => {
                #[derive(Deserialize)]
                struct A {
                    #[serde(default)]
                    summary: String,
                    /// Where the worker stands on each finding of the last review.
                    #[serde(default)]
                    answers: Vec<crossagents_core::FindingAnswer>,
                }
                let task = self.task_id_ref(caller, &input).await?;
                let result = input.get("result").cloned();
                let a: A = args(input)?;
                self.complete_with_result(caller, task, a.summary, result, a.answers)
                    .await?;
                Ok(json!({
                    "status": "verifying",
                    "next": "The hub commits your work and runs the task's checks; your summary reaches the task's issuer once they are done. End your turn; if it comes back with notes, continue and report again."
                }))
            }
            "task_fail" => {
                #[derive(Deserialize)]
                struct A {
                    reason: String,
                }
                let task = self.task_id_ref(caller, &input).await?;
                let a: A = args(input)?;
                self.give_up(caller, task, a.reason).await?;
                Ok(json!({ "status": "stalled", "next": "End your turn." }))
            }
            "task_ask" => {
                #[derive(Deserialize)]
                struct A {
                    question: String,
                }
                let task = self.task_id_ref(caller, &input).await?;
                let a: A = args(input)?;
                self.ask(caller, task, a.question).await
            }
            "review_submit" => {
                #[derive(Deserialize)]
                struct A {
                    approve: bool,
                    #[serde(default)]
                    notes: String,
                    #[serde(default)]
                    findings: Vec<crate::review::FindingInput>,
                    #[serde(default)]
                    verdict: Option<crossagents_core::model::ReviewVerdict>,
                    reviewed_sha: String,
                    review_attempt: u32,
                }
                let id = self.task_id_ref(caller, &input).await?;
                let a: A = args(input)?;
                // The hub checks the verdict, binds it to the round it is for, numbers the
                // findings and records everything under the run's lock; a refused call changes
                // nothing (review.rs).
                self.review(
                    caller,
                    id,
                    crate::review::Submission {
                        approve: a.approve,
                        notes: a.notes,
                        findings: a.findings.into_iter().map(|f| f.into_finding()).collect(),
                        verdict: a.verdict,
                        reviewed_sha: Some(a.reviewed_sha),
                        review_attempt: a.review_attempt,
                    },
                )
                .await?;
                Ok(json!({
                    "recorded": true,
                    "next": "End your turn."
                }))
            }
            "session_search" => self.session_search_tool(caller, input).await,
            "session_read" => self.session_read_tool(caller, input).await,
            browser if crate::browser::is_browser_tool(browser) => {
                self.browser_tool(caller, browser, input).await
            }
            _ => unreachable!("every tool in TOOLS is handled"),
        }
    }

    async fn session_search_tool(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            query: String,
            #[serde(default)]
            agent: Option<String>,
            #[serde(default)]
            cwd: Option<String>,
            #[serde(default = "default_true")]
            include_archived: bool,
            #[serde(default)]
            limit: Option<usize>,
        }
        fn default_true() -> bool {
            true
        }
        let a: A = args(input)?;
        let query = a.query.trim().to_owned();
        if query.is_empty() {
            return Err(CoreError::InvalidName("query cannot be empty".into()));
        }
        let agent = match a.agent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(key) => Some(self.address_workspace(caller, key).await?.id),
            None => None,
        };
        let cwd = a
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.eq_ignore_ascii_case("current") {
                    caller.cwd.to_string_lossy().into_owned()
                } else {
                    s.to_owned()
                }
            });
        let limit = a.limit.unwrap_or(10).clamp(1, 30);
        let mut hits = Vec::new();
        let scope = self.collab_scope(caller).await?;
        for member in scope.iter().filter(|member| agent.is_none_or(|id| id == member.id)) {
            hits.extend(self.store.search_sessions(&crossagents_core::SessionSearchQuery {
                query: query.clone(),
                agent: Some(member.id),
                cwd: cwd.clone(),
                include_archived: a.include_archived,
                limit,
            }).await?);
        }
        hits.sort_by_key(|hit| std::cmp::Reverse(hit.seq));
        hits.truncate(limit);
        Ok(json!({
            "query": query,
            "count": hits.len(),
            "hits": hits,
        }))
    }

    async fn session_read_tool(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            agent: String,
            #[serde(default)]
            message_id: Option<String>,
            #[serde(default)]
            limit: Option<usize>,
        }
        let a: A = args(input)?;
        let agent = self.address_workspace(caller, &a.agent).await?;
        let target_msg: Option<crossagents_core::MessageId> = match a
            .message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(
                raw.parse()
                    .map_err(|_| CoreError::InvalidName(format!("invalid message_id: {raw:?}")))?,
            ),
            None => None,
        };
        let limit = a.limit.unwrap_or(8).clamp(1, 20);

        struct TurnBuf {
            message_id: crossagents_core::MessageId,
            sent_at: chrono::DateTime<chrono::Utc>,
            input: String,
            output: String,
        }
        let mut turns: Vec<TurnBuf> = Vec::new();
        let mut by_msg: std::collections::HashMap<crossagents_core::MessageId, usize> =
            std::collections::HashMap::new();
        let mut active: Option<usize> = None;

        let mut after = 0u64;
        loop {
            let batch = self.store.agent_events(agent.id, after, 1000).await?;
            if batch.is_empty() {
                break;
            }
            for ev in &batch {
                after = ev.seq;
                match &ev.kind {
                    crossagents_core::EventKind::AgentInput {
                        message_id, text, ..
                    } => {
                        let idx = turns.len();
                        turns.push(TurnBuf {
                            message_id: *message_id,
                            sent_at: ev.ts,
                            input: text.clone(),
                            output: String::new(),
                        });
                        by_msg.insert(*message_id, idx);
                        active.get_or_insert(idx);
                    }
                    crossagents_core::EventKind::AgentTurnStarted { message_id, .. } => {
                        if let Some(&idx) = by_msg.get(message_id) {
                            active = Some(idx);
                        }
                    }
                    crossagents_core::EventKind::AgentOutput {
                        stream: crossagents_core::OutputStream::Text,
                        text,
                        ..
                    } => {
                        if let Some(idx) = active
                            && let Some(turn) = turns.get_mut(idx)
                        {
                            turn.output.push_str(text);
                        }
                    }
                    _ => {}
                }
            }
            if batch.len() < 1000 {
                break;
            }
        }

        let total_turns = turns.len();
        let slice_range = if let Some(mid) = target_msg {
            if let Some(&pos) = by_msg.get(&mid) {
                let half = limit / 2;
                let start = pos.saturating_sub(half);
                let end = (start + limit).min(total_turns);
                let start = end.saturating_sub(limit);
                start..end
            } else {
                total_turns.saturating_sub(limit)..total_turns
            }
        } else {
            total_turns.saturating_sub(limit)..total_turns
        };

        const MAX_TOTAL_CHARS: usize = 12_000;
        let per_turn_cap = (MAX_TOTAL_CHARS / limit.max(1)).max(800);
        let clip = |s: &str, max_chars: usize| -> String {
            if s.chars().count() <= max_chars {
                s.to_owned()
            } else {
                let head: String = s.chars().take(max_chars).collect();
                format!("{head}… (truncated)")
            }
        };

        let out_turns: Vec<Value> = turns[slice_range.clone()]
            .iter()
            .map(|t| {
                json!({
                    "message_id": t.message_id,
                    "sent_at": t.sent_at,
                    "input": clip(&t.input, per_turn_cap / 2),
                    "output": clip(&t.output, per_turn_cap),
                })
            })
            .collect();

        Ok(json!({
            "agent_id": agent.id,
            "agent_name": agent.name,
            "topic": agent.topic,
            "cwd": agent.cwd,
            "archived": agent.archived_at.is_some(),
            "total_turns": total_turns,
            "showing_range": [slice_range.start, slice_range.end],
            "turns": out_turns,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::Group;

    #[test]
    fn tools_are_filtered_by_group() {
        let names = |group: Group| -> Vec<&str> {
            all_tools()
                .filter(|t| t.groups.contains(&Group::Everyone) || t.groups.contains(&group))
                .map(|t| t.name)
                .collect()
        };
        assert!(names(Group::Lead).contains(&"plan_submit"));
        for name in ["run_wait", "run_resume"] {
            assert!(names(Group::Lead).contains(&name));
            assert!(!names(Group::Assignee).contains(&name));
            assert!(!names(Group::Reviewer).contains(&name));
            assert!(!names(Group::ContinueRun).contains(&name));
        }
        assert!(!names(Group::Assignee).contains(&"plan_submit"));
        assert!(names(Group::Assignee).contains(&"task_complete"));
        let reviewer = names(Group::Reviewer);
        assert!(reviewer.contains(&"review_submit") && reviewer.contains(&"whoami"));
        assert!(!reviewer.contains(&"task_complete"));
        let continuation = names(Group::ContinueRun);
        assert!(continuation.contains(&"run_next"));
        assert!(!continuation.contains(&"plan_submit"));
        assert!(!continuation.contains(&"agent_spawn"));
        // The built-in browser is for every agent.
        for name in crate::browser::TOOLS {
            assert!(names(Group::Assignee).contains(name), "{name}");
            assert!(names(Group::Lead).contains(name), "{name}");
            assert!(names(Group::Reviewer).contains(name), "{name}");
        }
        for tool in all_tools() {
            assert_eq!(tool.groups.contains(&Group::Browser), crate::browser::is_browser_tool(tool.name), "{}", tool.name);
            let schema = (tool.schema)();
            assert_eq!(schema["type"], "object", "{}", tool.name);
        }
    }

    #[test]
    fn review_submit_requires_commit_and_round_identity() {
        let tool = all_tools()
            .find(|tool| tool.name == "review_submit")
            .unwrap();
        let schema = (tool.schema)();
        let required = schema["required"].as_array().unwrap();
        assert!(required.contains(&json!("reviewed_sha")));
        assert!(required.contains(&json!("review_attempt")));
        assert_eq!(schema["properties"]["review_attempt"]["type"], "integer");
        assert_eq!(schema["properties"]["review_attempt"]["minimum"], 1);
    }

    #[test]
    fn task_schema_keeps_extra_fields_optional_while_task_id_schema_requires_them() {
        let optional = schema::task_schema(json!({ "notes": { "type": "string" } }));
        assert_eq!(optional["required"], json!(["task"]));
        assert!(optional["properties"].get("notes").is_some());

        let required = schema::task_id_schema(json!({ "reason": { "type": "string" } }));
        assert_eq!(required["required"], json!(["task_id", "reason"]));
        assert!(required["properties"].get("reason").is_some());
    }

    #[test]
    fn documented_mcp_tools_still_take_a_teammate_name() {
        let tool = |name: &str| all_tools().find(|tool| tool.name == name).unwrap();
        assert!(tool("agent_send").description.contains("name"));
        assert!(tool("task_assign").description.contains("by name"));
        assert!(tool("review_request").description.contains("by name"));
        assert!(tool("watch").description.contains("by name"));
        let read = (tool("session_read").schema)();
        assert_eq!(
            read["properties"]["agent"]["description"],
            "Agent name or id."
        );
        let search = (tool("session_search").schema)();
        assert!(
            search["properties"]["agent"]["description"]
                .as_str()
                .unwrap()
                .contains("name or id")
        );
        let plan = (schema::planned_task_schema)();
        assert!(
            plan["properties"]["assignee"]["description"]
                .as_str()
                .unwrap()
                .contains("Name of the teammate")
        );
    }
}
