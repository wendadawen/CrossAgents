use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Coarse media classification for inline playback/preview on desktop and mobile clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Pdf,
    Text,
    File,
}

/// `GET /v1/agents/{key}/files/media?path=&offset=&limit=`: any supported media or document
/// referenced in a reply (image, audio, video, PDF, text, file), served as base64 chunks so
/// desktop bridges, remote tunnels, and mobile WebRTC/iroh clients can play or preview it
/// directly without local filesystem access.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaContent {
    /// Canonical path on the machine that owns the file.
    pub path: String,
    /// Base file name for UI display and downloads.
    pub name: String,
    pub mime: String,
    pub kind: MediaKind,
    /// Total file size in bytes.
    #[ts(type = "number")]
    pub size: u64,
    /// Byte offset of `data` inside the file.
    #[ts(type = "number")]
    pub offset: u64,
    /// Chunk bytes, base64 (standard alphabet, padded).
    pub data: String,
    /// `true` once `offset + decoded(data).len() >= size`.
    pub eof: bool,
}

/// `GET /v1/agents/{key}/files/image?path=`: an image a tool call named by a path (a
/// `ViewImage` tool's `image_path`, say), for a client to show as a thumbnail. The bytes are
/// base64, as with attachments, so a page that only carries text (the desktop bridge) can
/// show them as a `data:` URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImageContent {
    /// Where the image is, as the hub read it (absolute).
    pub path: String,
    pub mime: String,
    #[ts(type = "number")]
    pub size: u64,
    /// The bytes, base64 (standard alphabet, padded).
    pub data: String,
}

/// What a path in a workspace is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Dir,
    File,
    Symlink,
}

/// One entry of a directory listing. `path` is relative to the workspace root, with `/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub kind: FileKind,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub size: Option<u64>,
    /// Matched by .gitignore (only listed with `all=true`).
    #[serde(default)]
    pub ignored: bool,
}

/// `GET {scope}/files/tree?path=&ref=&all=`: one directory of a workspace (scope is
/// `/v1/agents/{key}`, `/v1/runs/{key}` or `/v1/runs/{key}/tasks/{task}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileTreeResponse {
    /// The workspace root, absolute.
    pub root: String,
    /// The directory listed, relative to the root ("" for the root).
    pub path: String,
    #[serde(default)]
    #[ts(optional)]
    pub git_ref: Option<String>,
    pub entries: Vec<FileEntry>,
}

/// `GET {scope}/files/content?path=&ref=`: a file, read-only. Text is cut at 1 MiB;
/// a binary file has no `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileContentResponse {
    pub path: String,
    pub abs_path: String,
    #[ts(type = "number")]
    pub size: u64,
    pub binary: bool,
    pub truncated: bool,
    #[serde(default)]
    #[ts(optional)]
    pub text: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub git_ref: Option<String>,
}

/// What git says changed at one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum FileGitChange {
    Added,
    Modified,
    Deleted,
}

/// One changed path in a working copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileStatusEntry {
    /// Relative to the workspace root, with `/`.
    pub path: String,
    pub change: FileGitChange,
}

/// `GET {scope}/files/status`: the working copy's uncommitted changes. `git` is false
/// outside a git repository, where there are no changes to show rather than an error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileStatusResponse {
    /// The workspace root, absolute.
    pub root: String,
    pub git: bool,
    pub entries: Vec<FileStatusEntry>,
}

/// `GET {scope}/files/search?q=&all=`: matching paths across the whole workspace, not
/// just the directories a client has loaded. At most 200; `truncated` says there were more.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileSearchResponse {
    /// The workspace root, absolute.
    pub root: String,
    /// Paths relative to the root, with `/`, sorted.
    pub paths: Vec<String>,
    pub truncated: bool,
}

/// `POST {scope}/files/resolve`: which of these strings (relative or absolute paths,
/// without a `:line` suffix) name something inside the workspace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResolvePathsRequest {
    pub paths: Vec<String>,
}

/// One answer of `files/resolve`: `path` (relative, `/`) is set only when the input names
/// an existing entry inside the workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResolvedPath {
    pub input: String,
    #[serde(default)]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub abs_path: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub kind: Option<FileKind>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResolvePathsResponse {
    pub entries: Vec<ResolvedPath>,
}

/// One subdirectory returned by `GET /v1/dirs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
}

/// `GET /v1/dirs?path=...` (read): browse subdirectories on this host so any client can
/// pick a workspace folder without typing paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListDirsResponse {
    pub os: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<String>,
    pub dirs: Vec<DirEntry>,
    pub truncated: bool,
}
