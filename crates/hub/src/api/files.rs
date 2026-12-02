use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_api_types::{
    DirEntry, FileContentResponse, FileEntry, FileGitChange, FileKind, FileSearchResponse,
    FileStatusEntry, FileStatusResponse, FileTreeResponse, ImageContent, ListDirsResponse,
    MediaContent, ResolvePathsRequest, ResolvePathsResponse, ResolvedPath,
};
use crossagents_core::CoreError;
use crossagents_orchestrator::{FilesScope, files as workspace_files};
use serde::Deserialize;

use super::runs::resolve_task;
use super::{ApiResult, AppError, AppState, resolve_run};

/// What `GET {scope}/files/*` takes: the directory or file, a git ref to read it at, and
/// whether to list what .gitignore hides too.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FilesQuery {
    #[serde(default)]
    path: Option<String>,
    /// Read at this ref instead of the working copy (`ref` in the query string).
    #[serde(default, rename = "ref")]
    git_ref: Option<String>,
    /// List what .gitignore hides too, marked ignored.
    #[serde(default)]
    all: bool,
}

impl FilesQuery {
    fn path(&self) -> &str {
        self.path.as_deref().unwrap_or("")
    }

    fn git_ref(&self) -> Option<&str> {
        self.git_ref
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }
}

fn file_kind(kind: workspace_files::Kind) -> FileKind {
    match kind {
        workspace_files::Kind::Dir => FileKind::Dir,
        workspace_files::Kind::File => FileKind::File,
        workspace_files::Kind::Symlink => FileKind::Symlink,
    }
}

/// What `GET {scope}/files/search` takes: the name to find, and whether to search what
/// .gitignore hides too.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FileSearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    all: bool,
}

fn file_change(change: workspace_files::Change) -> FileGitChange {
    match change {
        workspace_files::Change::Added => FileGitChange::Added,
        workspace_files::Change::Modified => FileGitChange::Modified,
        workspace_files::Change::Deleted => FileGitChange::Deleted,
    }
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct DirsQuery {
    #[serde(default)]
    path: String,
}

const DRIVES_SENTINEL: &str = "__drives__";

/// `GET /v1/dirs?path=...`: browse subdirectories on this host so remote clients can pick
/// a workspace folder without typing paths.
pub(super) async fn list_dirs(Query(q): Query<DirsQuery>) -> ApiResult<Json<ListDirsResponse>> {
    let requested = q.path.trim().to_owned();
    let resp = tokio::task::spawn_blocking(move || list_local_dirs(&requested))
        .await
        .map_err(|e| CoreError::Agent(format!("dir listing task failed: {e}")))??;
    Ok(Json(resp))
}

fn sort_dir_entries(dirs: &mut [DirEntry]) {
    dirs.sort_by(|a, b| {
        a.name
            .starts_with('.')
            .cmp(&b.name.starts_with('.'))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

fn list_local_dirs(requested: &str) -> Result<ListDirsResponse, CoreError> {
    let os = std::env::consts::OS.to_owned();
    if cfg!(windows) && requested == DRIVES_SENTINEL {
        let mut dirs = Vec::new();
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if std::path::Path::new(&root).is_dir() {
                dirs.push(DirEntry {
                    name: root.clone(),
                    path: root,
                });
            }
        }
        return Ok(ListDirsResponse {
            os,
            path: String::new(),
            parent: None,
            dirs,
            truncated: false,
        });
    }

    let dir = if requested.is_empty() {
        dirs::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."))
    } else {
        std::path::PathBuf::from(requested)
    };
    let rd = std::fs::read_dir(&dir)
        .map_err(|e| CoreError::Agent(format!("无法读取目录 {}: {e}", dir.display())))?;
    let mut dirs = Vec::new();
    for entry in rd.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path().to_string_lossy().into_owned();
        dirs.push(DirEntry { name, path });
    }
    sort_dir_entries(&mut dirs);
    let truncated = dirs.len() > 500;
    dirs.truncate(500);
    let path_str = dir.to_string_lossy().into_owned();
    let parent = match dir.parent() {
        Some(p) if !p.as_os_str().is_empty() && p != dir => {
            Some(p.to_string_lossy().into_owned())
        }
        _ if cfg!(windows) => Some(DRIVES_SENTINEL.into()),
        _ => None,
    };
    Ok(ListDirsResponse {
        os,
        path: path_str,
        parent,
        dirs,
        truncated,
    })
}

pub(super) async fn agent_files_tree(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<FileTreeResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    files_tree(&state, FilesScope::Agent(&agent), q).await
}

pub(super) async fn run_files_tree(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<FileTreeResponse>> {
    let run = resolve_run(&state, &key).await?;
    files_tree(&state, FilesScope::Run(run), q).await
}

pub(super) async fn task_files_tree(
    State(state): State<Arc<AppState>>,
    Path((key, task)): Path<(String, String)>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<FileTreeResponse>> {
    let run = resolve_run(&state, &key).await?;
    let task = resolve_task(&state, run, &task).await?;
    files_tree(&state, FilesScope::Task { run, task }, q).await
}

pub(super) async fn agent_files_content(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<FileContentResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    files_content(&state, FilesScope::Agent(&agent), q).await
}

/// `GET /v1/agents/{key}/files/image?path=`: an image a tool call named by path, base64 like
/// an attachment, so a client can show it as a `data:` URL (`crate::workspace::image` says what is
/// allowed; anything else is the usual error body with the reason).
pub(super) async fn agent_files_image(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<ImageContent>> {
    let agent = super::agent_by_key(&state, &key).await?;
    let input = q.path();
    if input.trim().is_empty() {
        return Err(AppError::bad_request(
            "path is missing: `?path=<an image inside the agent's working directory or the system temp directory>`",
        ));
    }
    let root = state
        .orchestrator
        .files_root(FilesScope::Agent(&agent))
        .await?;
    crate::paths::refuse_remote(&root, input)?;
    let root_for_locate = root;
    let input_for_locate = input.to_owned();
    let abs = tokio::task::spawn_blocking(move || {
        crate::workspace::image::locate(&root_for_locate, &input_for_locate)
    })
    .await
    .map_err(|e| AppError::from(CoreError::Agent(format!("image locate failed: {e}"))))??;
    let (kind, bytes) = crate::workspace::image::load(&abs, input).await?;
    Ok(Json(ImageContent {
        path: abs.display().to_string(),
        mime: kind.content_type().to_owned(),
        size: bytes.len() as u64,
        data: STANDARD.encode(&bytes),
    }))
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct MediaQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    offset: Option<u64>,
    #[serde(default)]
    limit: Option<u64>,
}

/// `GET /v1/agents/{key}/files/media?path=&offset=&limit=`: serves images, audio
/// (mp3/wav/m4a/ogg/flac), video (mp4/webm/mov), PDFs, text files, and common documents
/// referenced in an agent reply, with chunked streaming support for mobile iroh and
/// remote desktop clients.
pub(super) async fn agent_files_media(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<MediaQuery>,
) -> ApiResult<Json<MediaContent>> {
    let agent = super::agent_by_key(&state, &key).await?;
    let input = q.path.unwrap_or_default();
    if input.trim().is_empty() {
        return Err(AppError::bad_request(
            "path is missing: `?path=<a media or document path inside the agent's working directory or temp directory>`",
        ));
    }
    let root = state
        .orchestrator
        .files_root(FilesScope::Agent(&agent))
        .await?;
    let normalized = crate::workspace::media::normalize_input_path(&input);
    crate::paths::refuse_remote(&root, &normalized)?;
    let attachments_dir = state.home.join("attachments").join(agent.id.to_string());
    let offset = q.offset;
    let limit = q.limit;
    let content = tokio::task::spawn_blocking(move || {
        let abs = crate::workspace::media::locate(&root, Some(&attachments_dir), &input)?;
        crate::workspace::media::load_chunk(&abs, &input, offset, limit)
    })
    .await
    .map_err(|e| AppError::from(CoreError::Agent(format!("media read failed: {e}"))))??;
    Ok(Json(content))
}

pub(super) async fn run_files_content(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<FileContentResponse>> {
    let run = resolve_run(&state, &key).await?;
    files_content(&state, FilesScope::Run(run), q).await
}

pub(super) async fn task_files_content(
    State(state): State<Arc<AppState>>,
    Path((key, task)): Path<(String, String)>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<FileContentResponse>> {
    let run = resolve_run(&state, &key).await?;
    let task = resolve_task(&state, run, &task).await?;
    files_content(&state, FilesScope::Task { run, task }, q).await
}

pub(super) async fn agent_files_status(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<FileStatusResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    files_status(&state, FilesScope::Agent(&agent)).await
}

pub(super) async fn run_files_status(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<FileStatusResponse>> {
    let run = resolve_run(&state, &key).await?;
    files_status(&state, FilesScope::Run(run)).await
}

pub(super) async fn task_files_status(
    State(state): State<Arc<AppState>>,
    Path((key, task)): Path<(String, String)>,
) -> ApiResult<Json<FileStatusResponse>> {
    let run = resolve_run(&state, &key).await?;
    let task = resolve_task(&state, run, &task).await?;
    files_status(&state, FilesScope::Task { run, task }).await
}

pub(super) async fn agent_files_search(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FileSearchQuery>,
) -> ApiResult<Json<FileSearchResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    files_search(&state, FilesScope::Agent(&agent), q).await
}

pub(super) async fn run_files_search(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<FileSearchQuery>,
) -> ApiResult<Json<FileSearchResponse>> {
    let run = resolve_run(&state, &key).await?;
    files_search(&state, FilesScope::Run(run), q).await
}

pub(super) async fn task_files_search(
    State(state): State<Arc<AppState>>,
    Path((key, task)): Path<(String, String)>,
    Query(q): Query<FileSearchQuery>,
) -> ApiResult<Json<FileSearchResponse>> {
    let run = resolve_run(&state, &key).await?;
    let task = resolve_task(&state, run, &task).await?;
    files_search(&state, FilesScope::Task { run, task }, q).await
}

pub(super) async fn agent_files_resolve(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<ResolvePathsRequest>,
) -> ApiResult<Json<ResolvePathsResponse>> {
    let agent = super::agent_by_key(&state, &key).await?;
    files_resolve(&state, FilesScope::Agent(&agent), req).await
}

pub(super) async fn run_files_resolve(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<ResolvePathsRequest>,
) -> ApiResult<Json<ResolvePathsResponse>> {
    let run = resolve_run(&state, &key).await?;
    files_resolve(&state, FilesScope::Run(run), req).await
}

pub(super) async fn task_files_resolve(
    State(state): State<Arc<AppState>>,
    Path((key, task)): Path<(String, String)>,
    Json(req): Json<ResolvePathsRequest>,
) -> ApiResult<Json<ResolvePathsResponse>> {
    let run = resolve_run(&state, &key).await?;
    let task = resolve_task(&state, run, &task).await?;
    files_resolve(&state, FilesScope::Task { run, task }, req).await
}

async fn files_tree(
    state: &AppState,
    scope: FilesScope<'_>,
    q: FilesQuery,
) -> ApiResult<Json<FileTreeResponse>> {
    crate::paths::refuse_remote_in(&state.orchestrator, scope, q.path()).await?;
    let git_ref = q.git_ref().map(str::to_owned);
    let tree = state
        .orchestrator
        .files_tree(scope, q.path(), git_ref.as_deref(), q.all)
        .await?;
    Ok(Json(FileTreeResponse {
        root: tree.root.display().to_string(),
        path: tree.path,
        git_ref,
        entries: tree
            .entries
            .into_iter()
            .map(|entry| FileEntry {
                name: entry.name,
                path: entry.path,
                kind: file_kind(entry.kind),
                size: entry.size,
                ignored: entry.ignored,
            })
            .collect(),
    }))
}

async fn files_status(
    state: &AppState,
    scope: FilesScope<'_>,
) -> ApiResult<Json<FileStatusResponse>> {
    let (root, changes) = state.orchestrator.files_status(scope).await?;
    let git = changes.is_some();
    Ok(Json(FileStatusResponse {
        root: root.display().to_string(),
        git,
        entries: changes
            .unwrap_or_default()
            .into_iter()
            .map(|entry| FileStatusEntry {
                path: entry.path,
                change: file_change(entry.change),
            })
            .collect(),
    }))
}

async fn files_search(
    state: &AppState,
    scope: FilesScope<'_>,
    q: FileSearchQuery,
) -> ApiResult<Json<FileSearchResponse>> {
    let (root, found) = state.orchestrator.files_search(scope, &q.q, q.all).await?;
    Ok(Json(FileSearchResponse {
        root: root.display().to_string(),
        paths: found.paths,
        truncated: found.truncated,
    }))
}

async fn files_content(
    state: &AppState,
    scope: FilesScope<'_>,
    q: FilesQuery,
) -> ApiResult<Json<FileContentResponse>> {
    crate::paths::refuse_remote_in(&state.orchestrator, scope, q.path()).await?;
    let git_ref = q.git_ref().map(str::to_owned);
    let file = state
        .orchestrator
        .files_content(scope, q.path(), git_ref.as_deref())
        .await?;
    Ok(Json(FileContentResponse {
        path: file.path,
        abs_path: file.abs_path.display().to_string(),
        size: file.contents.size,
        binary: file.contents.binary,
        truncated: file.contents.truncated,
        text: file.contents.text,
        git_ref,
    }))
}

/// Which of the strings name something inside the workspace: missing and outside paths are
/// `None`, in their order, and the call itself does not fail for them.
async fn files_resolve(
    state: &AppState,
    scope: FilesScope<'_>,
    req: ResolvePathsRequest,
) -> ApiResult<Json<ResolvePathsResponse>> {
    let inputs = crate::paths::without_remote(&state.orchestrator, scope, &req.paths).await?;
    let found = state.orchestrator.files_resolve(scope, &inputs).await?;
    Ok(Json(ResolvePathsResponse {
        entries: req
            .paths
            .into_iter()
            .zip(found)
            .map(|(input, hit)| ResolvedPath {
                input,
                path: hit.as_ref().map(|found| found.path.clone()),
                abs_path: hit
                    .as_ref()
                    .map(|found| found.abs_path.display().to_string()),
                kind: hit.map(|found| file_kind(found.kind)),
            })
            .collect(),
    }))
}
