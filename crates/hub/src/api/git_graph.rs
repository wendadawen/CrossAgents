use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use crossagents_api_types::{
    ChangesResponse, CommitGraph, GitBranch, GitBranchesResponse, GitCommitResponse, GitFileState,
    GitGraph, GitGraphRef, GitRefKind, GitStatusEntry, GitStatusResponse, GraphCommit, GraphRef,
    GraphRefKind,
};
use crossagents_core::AgentKey;
use crossagents_orchestrator::gitview;
use serde::Deserialize;

use super::runs::changes_response;
use super::{ApiResult, AppError, AppState, resolve_run};

/// What `GET .../graph` takes: how many commits to hand out (200 when absent, at most 500).
#[derive(Debug, Default, Deserialize)]
pub(super) struct GraphQuery {
    #[serde(default)]
    limit: Option<usize>,
}

fn graph_kind(kind: crossagents_orchestrator::graph::RefKind) -> GraphRefKind {
    use crossagents_orchestrator::graph::RefKind;
    match kind {
        RefKind::Base => GraphRefKind::Base,
        RefKind::Run => GraphRefKind::Run,
        RefKind::Task => GraphRefKind::Task,
        RefKind::Head => GraphRefKind::Head,
        RefKind::Other => GraphRefKind::Other,
    }
}

fn graph_response(graph: crossagents_orchestrator::Graph) -> Json<CommitGraph> {
    Json(CommitGraph {
        base_branch: graph.base_branch,
        run_branch: graph.run_branch,
        refs: graph
            .refs
            .into_iter()
            .map(|entry| GraphRef {
                name: entry.name,
                kind: graph_kind(entry.kind),
                sha: entry.sha,
                task_key: entry.task_key,
                task_title: entry.task_title,
            })
            .collect(),
        commits: graph
            .commits
            .into_iter()
            .map(|commit| GraphCommit {
                sha: commit.sha,
                parents: commit.parents,
                subject: commit.subject,
                author: commit.author,
                time: commit.time,
                refs: commit.refs,
            })
            .collect(),
        truncated: graph.truncated,
    })
}

/// The commits of a run's base, run and task branches.
pub(super) async fn run_graph(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<GraphQuery>,
) -> ApiResult<Json<CommitGraph>> {
    let run = resolve_run(&state, &key).await?;
    Ok(graph_response(
        state
            .orchestrator
            .run_graph(run, q.limit.unwrap_or(0))
            .await?,
    ))
}

/// The commits of the repository an agent works in: its HEAD and local branches.
pub(super) async fn agent_graph(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<GraphQuery>,
) -> ApiResult<Json<CommitGraph>> {
    let agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
    Ok(graph_response(
        state
            .orchestrator
            .agent_graph(&agent, q.limit.unwrap_or(0))
            .await?,
    ))
}

/// A commit sha as the route carries it; anything else is refused before git sees it.
fn commit_sha(sha: &str) -> ApiResult<&str> {
    if !crossagents_orchestrator::graph::valid_sha(sha) {
        return Err(AppError::bad_request(format!(
            "{sha:?} is not a commit sha (4 to 40 lowercase hex digits)"
        )));
    }
    Ok(sha)
}

/// What one commit of a run changed.
pub(super) async fn run_commit_diff(
    State(state): State<Arc<AppState>>,
    Path((key, sha)): Path<(String, String)>,
) -> ApiResult<Json<ChangesResponse>> {
    let run = resolve_run(&state, &key).await?;
    let sha = commit_sha(&sha)?;
    Ok(changes_response(
        state.orchestrator.run_commit_diff(run, sha).await?,
    ))
}

/// What one commit of an agent's repository changed.
pub(super) async fn agent_commit_diff(
    State(state): State<Arc<AppState>>,
    Path((key, sha)): Path<(String, String)>,
) -> ApiResult<Json<ChangesResponse>> {
    let agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
    let sha = commit_sha(&sha)?;
    Ok(changes_response(
        state.orchestrator.agent_commit_diff(&agent, sha).await?,
    ))
}

/// What `GET /v1/git/*` takes: the project directory, and the graph's limit.
#[derive(Debug, Default, Deserialize)]
pub(super) struct GitQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

impl GitQuery {
    fn path(&self) -> &str {
        self.path.as_deref().unwrap_or("")
    }
}

fn git_file_state(state: gitview::FileState) -> GitFileState {
    use gitview::FileState;
    match state {
        FileState::Unchanged => GitFileState::Unchanged,
        FileState::Modified => GitFileState::Modified,
        FileState::Added => GitFileState::Added,
        FileState::Deleted => GitFileState::Deleted,
        FileState::Renamed => GitFileState::Renamed,
        FileState::Copied => GitFileState::Copied,
        FileState::TypeChanged => GitFileState::TypeChanged,
        FileState::Unmerged => GitFileState::Unmerged,
        FileState::Unknown => GitFileState::Unknown,
    }
}

fn git_ref_kind(kind: gitview::RepoRefKind) -> GitRefKind {
    use gitview::RepoRefKind;
    match kind {
        RepoRefKind::Head => GitRefKind::Head,
        RepoRefKind::Local => GitRefKind::Local,
        RepoRefKind::Remote => GitRefKind::Remote,
        RepoRefKind::Tag => GitRefKind::Tag,
    }
}

/// The local and remote-tracking branches of a project, with their upstreams.
pub(super) async fn git_branches(
    State(state): State<Arc<AppState>>,
    Query(q): Query<GitQuery>,
) -> ApiResult<Json<GitBranchesResponse>> {
    let branches = state.orchestrator.git_branches(q.path()).await?;
    Ok(Json(GitBranchesResponse {
        root: branches.root.display().to_string(),
        branches: branches
            .entries
            .into_iter()
            .map(|branch| GitBranch {
                name: branch.name,
                remote: branch.remote,
                sha: branch.sha,
                upstream: branch.upstream,
                ahead: branch.ahead,
                behind: branch.behind,
                current: branch.current,
            })
            .collect(),
        head: branches.head,
        head_sha: branches.head_sha,
    }))
}

/// The working copy status of a project.
pub(super) async fn git_status(
    State(state): State<Arc<AppState>>,
    Query(q): Query<GitQuery>,
) -> ApiResult<Json<GitStatusResponse>> {
    let status = state.orchestrator.git_status(q.path()).await?;
    Ok(Json(GitStatusResponse {
        root: status.root.display().to_string(),
        head: status.head,
        branch: status.branch,
        upstream: status.upstream,
        ahead: status.ahead,
        behind: status.behind,
        entries: status
            .entries
            .into_iter()
            .map(|entry| GitStatusEntry {
                path: entry.path,
                orig_path: entry.orig_path,
                index: git_file_state(entry.index),
                worktree: git_file_state(entry.worktree),
                untracked: entry.untracked,
                conflicted: entry.conflicted,
            })
            .collect(),
    }))
}

/// One commit of a project.
pub(super) async fn git_commit(
    State(state): State<Arc<AppState>>,
    Path(sha): Path<String>,
    Query(q): Query<GitQuery>,
) -> ApiResult<Json<GitCommitResponse>> {
    let sha = commit_sha(&sha)?;
    let commit = state.orchestrator.git_commit(q.path(), sha).await?;
    Ok(Json(GitCommitResponse {
        root: commit.root.display().to_string(),
        sha: commit.sha,
        parents: commit.parents,
        author: commit.author,
        author_email: commit.author_email,
        time: commit.time,
        subject: commit.subject,
        message: commit.message,
    }))
}

/// What one commit of a project changed, against its first parent.
pub(super) async fn git_commit_diff(
    State(state): State<Arc<AppState>>,
    Path(sha): Path<String>,
    Query(q): Query<GitQuery>,
) -> ApiResult<Json<ChangesResponse>> {
    let sha = commit_sha(&sha)?;
    let root = state.orchestrator.git_repo(q.path()).await?;
    Ok(changes_response(
        crossagents_orchestrator::graph::commit_diff(&root, sha).await?,
    ))
}

/// The whole repository's graph (`git log --all`).
pub(super) async fn git_graph(
    State(state): State<Arc<AppState>>,
    Query(q): Query<GitQuery>,
) -> ApiResult<Json<GitGraph>> {
    let graph = state
        .orchestrator
        .git_graph(q.path(), q.limit.unwrap_or(0))
        .await?;
    Ok(Json(GitGraph {
        root: graph.root.display().to_string(),
        refs: graph
            .refs
            .into_iter()
            .map(|entry| GitGraphRef {
                name: entry.name,
                kind: git_ref_kind(entry.kind),
                sha: entry.sha,
            })
            .collect(),
        commits: graph
            .commits
            .into_iter()
            .map(|commit| GraphCommit {
                sha: commit.sha,
                parents: commit.parents,
                subject: commit.subject,
                author: commit.author,
                time: commit.time,
                refs: commit.refs,
            })
            .collect(),
        truncated: graph.truncated,
    }))
}
