use std::path::PathBuf;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, HistoryTask, NameSource, Run, RunConfig, RunHistory, RunId,
    RunMode, RunStatus, TaskStatus,
};

use crate::time_from;

mod accounts;
mod agents_events;
mod host_receipts;
mod migrations_claims;
mod notices;
mod runs_works;

pub(super) fn agent(name: &str) -> Agent {
    let created_at = time_from(&Utc::now().to_rfc3339()).unwrap();
    Agent {
        id: AgentId::new(),
        name_source: NameSource::Chosen,
        topic: None,
        archived_at: None,
        home: PathBuf::from("/tmp/work"),
        name: name.into(),
        plugin: "claude".into(),
        driver: None,
        model: Some("haiku".into()),
        cwd: PathBuf::from("/tmp/work"),
        config: serde_json::json!({ "k": 1 }),
        status: AgentStatus::Stopped,
        created_at,
        updated_at: created_at,
    }
}

pub(super) fn finished_run() -> Run {
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        landed: None,
        lead_note: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        id: RunId::new(),
        title: "登录页改版".into(),
        request: "登录页改版：布局和错误提示文案。".into(),
        planner: AgentId::new(),
        status: RunStatus::Completed,
        config: RunConfig {
            worker: AgentId::new(),
            reviewer: None,
            auto_approve: false,
            max_attempts: 3,
            team: vec![],
            policy: Default::default(),
        },
        repo: PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: "crossagents/login".into(),
        mode: RunMode::worktree(),
        note: None,
        plan: vec![],
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: None,
        pending_since: None,
        created_at: now,
        updated_at: now,
    }
}

pub(super) fn history_of(run: &Run) -> RunHistory {
    RunHistory {
        run_id: run.id,
        work_id: run.work_id,
        repo: run.repo.clone(),
        title: run.title.clone(),
        request: run.request.clone(),
        status: run.status,
        summary: None,
        note: None,
        base_branch: run.base_branch.clone(),
        branch: run.branch.clone(),
        landed: None,
        tasks: vec![HistoryTask {
            key: "a".into(),
            title: "布局与按钮".into(),
            assignee: Some("Rex".into()),
            model: Some("claude-haiku-4-5".into()),
            status: TaskStatus::Merged,
        }],
        merged_commits: vec!["c0ffee1".into()],
        created_at: run.created_at,
        ended_at: Some(run.updated_at),
        deleted: false,
    }
}
