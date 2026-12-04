use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_api_types::{
    ChangesResponse, CommitGraph, FileContentResponse, FileKind, FileSearchResponse,
    FileStatusResponse, FileTreeResponse, GraphRefKind, ImageContent, ResolvePathsResponse, Run,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

use super::TestHub;

/// a valid credential below the route's level
/// gets 403 naming the level it lacks; an invalid one still 401.
/// the file API reads a workspace without changing it — relative or
/// absolute paths, and nothing outside the root.
#[tokio::test]
async fn files_are_read_inside_a_workspace() {
    let t = TestHub::start().await;
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("src")).unwrap();
    std::fs::write(ws.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(ws.path().join("bin.dat"), [0u8, 1, 2, 3]).unwrap();
    let created = t
        .post("/v1/agents")
        .json(&json!({
            "name": "reader", "plugin": "claude",
            "cwd": ws.path().display().to_string(),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let reader: crossagents_api_types::Agent = created.json().await.unwrap();
    let reader_id = reader.id;

    // The root: directories first, then by name.
    let tree: FileTreeResponse = t
        .get(&format!("/v1/agents/{reader_id}/files/tree"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tree.path, "");
    let names: Vec<&str> = tree.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["src", "bin.dat"]);
    assert_eq!(tree.entries[0].kind, FileKind::Dir);
    assert_eq!(tree.entries[1].kind, FileKind::File);
    assert_eq!(tree.entries[1].size, Some(4));

    // One directory of it, with paths relative to the root.
    let src: FileTreeResponse = t
        .get(&format!("/v1/agents/{reader_id}/files/tree?path=src"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(src.path, "src");
    assert_eq!(src.entries[0].path, "src/main.rs");

    // A text file comes with its text, a binary one without.
    let text: FileContentResponse = t
        .get(&format!("/v1/agents/{reader_id}/files/content?path=src/main.rs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(text.text.as_deref(), Some("fn main() {}\n"));
    assert!(!text.binary && !text.truncated);
    assert_eq!(text.size, 13);
    assert!(text.abs_path.ends_with("main.rs"), "{}", text.abs_path);

    let binary: FileContentResponse = t
        .get(&format!("/v1/agents/{reader_id}/files/content?path=bin.dat"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(binary.binary);
    assert_eq!(binary.text, None);
    assert_eq!(binary.size, 4);

    // Which strings name something inside the workspace: one answer per input, in order.
    let abs = ws.path().join("bin.dat").display().to_string();
    let resolved: ResolvePathsResponse = t
        .post(&format!("/v1/agents/{reader_id}/files/resolve"))
        .json(&json!({ "paths": ["src/main.rs", abs, "../escape", "nope.txt"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let paths: Vec<Option<&str>> = resolved.entries.iter().map(|e| e.path.as_deref()).collect();
    assert_eq!(paths, [Some("src/main.rs"), Some("bin.dat"), None, None]);
    assert_eq!(resolved.entries[1].kind, Some(FileKind::File));
    assert_eq!(resolved.entries[3].input, "nope.txt");

    // No git repository: no status to show, and no error either.
    let status: FileStatusResponse = t
        .get(&format!("/v1/agents/{reader_id}/files/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!status.git);
    assert!(status.entries.is_empty());

    // Name search reaches every folder, not only what a client loaded.
    let found: FileSearchResponse = t
        .get(&format!("/v1/agents/{reader_id}/files/search?q=MAIN"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(found.paths, ["src/main.rs"]);
    assert!(!found.truncated);
    assert_eq!(
        t.get(&format!("/v1/agents/{reader_id}/files/search?q="))
            .send()
            .await
            .unwrap()
            .json::<FileSearchResponse>()
            .await
            .unwrap()
            .paths,
        Vec::<String>::new()
    );

    // Out of the workspace is refused; missing is not found; a bad ref is the caller's.
    let escape = t
        .get(&format!("/v1/agents/{reader_id}/files/tree?path=../"))
        .send()
        .await
        .unwrap();
    assert_eq!(escape.status(), StatusCode::FORBIDDEN);
    let body: Value = escape.json().await.unwrap();
    assert_eq!(body["error"]["code"], "forbidden");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("outside the workspace"),
        "{body}"
    );
    assert_eq!(
        t.get(&format!("/v1/agents/{reader_id}/files/content?path=nope.txt"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        t.get(&format!("/v1/agents/{reader_id}/files/tree?ref=--output=x"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
}

/// The same API on a run (its checkout) and a task (its worktree, which a task may not have).
/// the commit graph of a run (its base, its own branch and its tasks')
/// and of an agent's repository, and what one commit changed.
#[tokio::test]
async fn commit_graph_and_commit_diff() {
    // The run's lead is a real plugin agent, so the run gets a checkout; its CLI is not
    // there, so the kickoff it is handed never starts a process.
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "claude".into(),
            crossagents_plugins::PluginConfig {
                native_command: vec!["crossagents-test-no-such-cli".into()],
                ..Default::default()
            },
        );
    })
    .await;
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("a.txt"), "one\n").unwrap();
    let root = commit(repo.path(), "one");
    let cwd = repo.path().display().to_string();

    let mut planner_id = None;
    let mut watcher_id = None;
    for name in ["planner", "watcher"] {
        let created = t
            .post("/v1/team-agents")
            .json(&json!({
                "name": name, "plugin": "claude", "cwd": cwd,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let created: crossagents_api_types::Agent = created.json().await.unwrap();
        if name == "planner" {
            planner_id = Some(created.id);
        } else {
            watcher_id = Some(created.id);
        }
    }
    let planner_id = planner_id.unwrap();
    let watcher_id = watcher_id.unwrap();

    // A run in a repository gets its own branch, in a checkout of its own.
    let created = t
        .post("/v1/works")
        .json(&json!({ "request": "look at the history", "planner": planner_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        created.status(),
        StatusCode::CREATED,
        "{}",
        created.text().await.unwrap()
    );
    let run: Run = created.json().await.unwrap();
    assert!(run.works_in_checkout());

    let graph: CommitGraph = t
        .get(&format!("/v1/runs/{}/graph", run.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(graph.base_branch.as_deref(), Some("main"));
    assert_eq!(graph.run_branch.as_deref(), Some(run.branch.as_str()));
    let refs: Vec<(&str, GraphRefKind)> = graph
        .refs
        .iter()
        .map(|entry| (entry.name.as_str(), entry.kind))
        .collect();
    assert!(refs.contains(&("main", GraphRefKind::Base)), "{refs:?}");
    assert!(
        refs.contains(&(run.branch.as_str(), GraphRefKind::Run)),
        "{refs:?}"
    );
    let base = graph
        .refs
        .iter()
        .find(|entry| entry.kind == GraphRefKind::Base)
        .unwrap();
    assert_eq!(base.sha, root);
    // The run branch has no commit of its own yet: both refs name the base commit.
    let commit = graph
        .commits
        .iter()
        .find(|commit| commit.sha == root)
        .expect("the base commit is in the graph");
    let mut named = commit.refs.clone();
    named.sort();
    let mut expected = vec!["main".to_owned(), run.branch.clone()];
    expected.sort();
    assert_eq!(named, expected);
    assert!(commit.parents.is_empty());
    assert!(!graph.truncated);

    // An agent's own repository: its HEAD and its local branches.
    let agent: CommitGraph = t
        .get(&format!("/v1/agents/{watcher_id}/graph"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(agent.base_branch.is_none() && agent.run_branch.is_none());
    assert!(
        agent
            .refs
            .iter()
            .any(|entry| entry.kind == GraphRefKind::Head && entry.sha == root),
        "{:?}",
        agent.refs
    );
    assert!(
        agent
            .refs
            .iter()
            .any(|entry| entry.kind == GraphRefKind::Other && entry.name == "main"),
        "{:?}",
        agent.refs
    );
    assert_eq!(agent.commits[0].sha, root);

    // One commit's diff: a root commit against the empty tree, in both scopes.
    let changes: ChangesResponse = t
        .get(&format!("/v1/runs/{}/commits/{root}/diff", run.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(changes.base, "");
    assert_eq!(changes.head, root);
    assert!(changes.diff.contains("+one"), "{}", changes.diff);
    assert!(!changes.truncated);
    let changes: ChangesResponse = t
        .get(&format!("/v1/agents/{watcher_id}/commits/{root}/diff"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(changes.diff.contains("+one"), "{}", changes.diff);

    // A sha that is not one is refused before git sees it; one that names nothing is 404.
    for bad in ["abc", "HEAD", "not-a-sha", "ABCDEF"] {
        let resp = t
            .get(&format!("/v1/runs/{}/commits/{bad}/diff", run.id))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(
        t.get(&format!("/v1/runs/{}/commits/deadbeef/diff", run.id))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let limited: CommitGraph = t
        .get(&format!("/v1/runs/{}/graph?limit=1", run.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(limited.commits.len(), 1);
    // An unknown run or agent has no graph.
    assert_eq!(
        t.get("/v1/runs/0000/graph").send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        t.get("/v1/agents/nobody/graph")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

/// Runs git in `dir`, returning its trimmed stdout; panics when git says no.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Commits everything in `dir` as `message`, returning the commit's sha.
fn commit(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(
        dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
    git(dir, &["rev-parse", "HEAD"])
}

// ---------------------------------------------------------------------------------------
// Images of a tool call's parameters

/// A png's first bytes, which is all the API reads to tell a png from a file named `.png`.
const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
];

/// An svg's opening, declaration and comment included.
const SVG: &[u8] = b"<?xml version=\"1.0\"?>\n<!-- a screenshot's artwork -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";

/// A hub with one agent named `painter` whose working directory is `ws`.
async fn painter(t: &TestHub, ws: &Path) -> crossagents_core::AgentId {
    let created = t
        .post("/v1/agents")
        .json(&json!({
            "name": "painter", "plugin": "claude",
            "cwd": ws.display().to_string(),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    created.json::<crossagents_api_types::Agent>().await.unwrap().id
}

/// The API's refusal of an image request, as the error body carries it.
async fn refusal(response: reqwest::Response) -> (StatusCode, String) {
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    let message = body["error"]["message"].as_str().unwrap().to_owned();
    assert!(body["error"]["code"].is_string(), "no error code: {body}");
    (status, message)
}

/// `GET /v1/agents/{key}/files/image`: the bytes of an image a tool call named, from the
/// agent's working directory or the system temp directory, png/jpg/gif/webp/bmp/svg only.
#[tokio::test]
async fn an_image_is_served_from_the_working_directory_or_the_temp_directory() {
    let t = TestHub::start().await;
    let base = tempfile::tempdir().unwrap();
    let ws = base.path().join("ws");
    std::fs::create_dir_all(ws.join("renders")).unwrap();
    std::fs::write(ws.join("shot.png"), PNG).unwrap();
    std::fs::write(ws.join("renders/icon.svg"), SVG).unwrap();
    let painter_id = painter(&t, &ws).await;

    // A relative path, from the working directory.
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path=shot.png"))
        .send()
        .await
        .unwrap();
    let image = an_image(response, "image/png", PNG).await;
    assert!(image.path.ends_with("shot.png"), "{}", image.path);

    // An absolute path names the same file.
    let abs = ws.join("shot.png").display().to_string();
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path={abs}"))
        .send()
        .await
        .unwrap();
    an_image(response, "image/png", PNG).await;

    // An svg comes back too, as a `data:` URL a page shows without running its script.
    let response = t
        .get(&format!(
            "/v1/agents/{painter_id}/files/image?path=renders/icon.svg"
        ))
        .send()
        .await
        .unwrap();
    an_image(response, "image/svg+xml", SVG).await;

    // A screenshot a tool wrote to the temp directory, by its absolute path.
    let temp = tempfile::tempdir_in(std::env::temp_dir()).unwrap();
    let pasted = temp.path().join("paste.png");
    std::fs::write(&pasted, PNG).unwrap();
    let response = t
        .get(&format!(
            "/v1/agents/{painter_id}/files/image?path={}",
            pasted.display()
        ))
        .send()
        .await
        .unwrap();
    an_image(response, "image/png", PNG).await;
}

/// The image a response carries, checked: JSON with its type, size and the same bytes,
/// base64 (what a page turns into `data:${mime};base64,${data}`).
async fn an_image(response: reqwest::Response, mime: &str, bytes: &[u8]) -> ImageContent {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    let image: ImageContent = response.json().await.unwrap();
    assert_eq!(image.mime, mime);
    assert_eq!(image.size, bytes.len() as u64);
    assert_eq!(STANDARD.decode(&image.data).unwrap(), bytes);
    image
}

/// Everything the image API does not serve: a path out of the allowed directories (through
/// `..` or a symlink), a file that is not an image, an extension that lies, a file too big,
/// nothing at all.
#[tokio::test]
async fn what_is_not_an_allowed_image_is_refused_with_the_reason() {
    let t = TestHub::start().await;
    let base = tempfile::tempdir().unwrap();
    let ws = base.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let outside = base.path().join("secret.png");
    std::fs::write(&outside, PNG).unwrap();
    std::fs::write(ws.join("shot.png"), PNG).unwrap();
    std::fs::write(ws.join("notes.txt"), "just words\n").unwrap();
    std::fs::write(ws.join("fake.png"), "not a png at all").unwrap();
    // 10 MB + 1 byte, spread out rather than written: only its size matters here.
    let big = std::fs::File::create(ws.join("big.png")).unwrap();
    big.set_len(10 * 1024 * 1024 + 1).unwrap();
    drop(big);
    let painter_id = painter(&t, &ws).await;

    // `..` climbs out of the working directory, and the temp directory is entered by
    // absolute path only, so the file next to it is out of reach by that name.
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path=../secret.png"))
        .send()
        .await
        .unwrap();
    let (status, message) = refusal(response).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.contains("outside"), "{message}");

    // A path that leaves both directories, named absolutely.
    let response = t
        .get(&format!(
            "/v1/agents/{painter_id}/files/image?path={}",
            std::env::current_exe().unwrap().display()
        ))
        .send()
        .await
        .unwrap();
    let (status, message) = refusal(response).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.contains("outside"), "{message}");

    // A symlink that leads out is judged by where it leads.
    match symlink(&std::env::current_exe().unwrap(), &ws.join("link.png")) {
        Ok(()) => {
            let response = t
                .get(&format!("/v1/agents/{painter_id}/files/image?path=link.png"))
                .send()
                .await
                .unwrap();
            let (status, message) = refusal(response).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{message}");
            assert!(message.contains("outside"), "{message}");
        }
        // Windows without the privilege to make one (no Developer Mode): nothing to test.
        Err(err) => eprintln!("skipping the symlink case: cannot create one here ({err})"),
    }

    // Not an image at all.
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path=notes.txt"))
        .send()
        .await
        .unwrap();
    let (status, message) = refusal(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("is not an image"), "{message}");

    // An extension that does not match the bytes.
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path=fake.png"))
        .send()
        .await
        .unwrap();
    let (status, message) = refusal(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("does not start like a png"), "{message}");

    // Too big.
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path=big.png"))
        .send()
        .await
        .unwrap();
    let (status, message) = refusal(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("at most 10 MB"), "{message}");

    // Nothing there, and nothing named.
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image?path=nope.png"))
        .send()
        .await
        .unwrap();
    assert_eq!(refusal(response).await.0, StatusCode::NOT_FOUND);
    let response = t
        .get(&format!("/v1/agents/{painter_id}/files/image"))
        .send()
        .await
        .unwrap();
    let (status, message) = refusal(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("path is missing"), "{message}");
}

/// A symlink at `link` pointing to `target`, where the platform allows one.
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        Err(std::io::Error::other("no symlinks here"))
    }
}

/// A query value with everything but letters and digits percent-encoded.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Paths an agent names (an image a tool call showed, a path in its output) are read only
/// inside its working directory: `..`, absolute paths elsewhere, other drives and shares are
/// refused at every entry, while attachments are read by id only.
#[tokio::test]
async fn paths_an_agent_names_stay_in_its_working_directory() {
    let t = TestHub::start().await;
    let outer = tempfile::tempdir().unwrap();
    let ws = outer.path().join("ws");
    std::fs::create_dir_all(ws.join("sub")).unwrap();
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    std::fs::write(ws.join("shot.png"), PNG).unwrap();
    std::fs::write(ws.join("notes.txt"), "notes").unwrap();
    std::fs::write(outer.path().join("secret.png"), PNG).unwrap();
    std::fs::write(outer.path().join("secret.txt"), "secret").unwrap();
    let vera_id = painter(&t, &ws).await;

    let secret_txt = outer.path().join("secret.txt").display().to_string();
    let mut refused = vec![
        "../secret.png".to_owned(),
        "..\\secret.png".to_owned(),
        "sub/../../secret.png".to_owned(),
    ];
    if cfg!(windows) {
        refused.extend(
            [
                "\\\\no-such-host.invalid\\share\\x.png",
                "//no-such-host.invalid/share/x.png",
                "\\\\?\\UNC\\no-such-host.invalid\\share\\x.png",
                "\\\\.\\C:\\Windows\\x.png",
                "\\\\?\\GLOBALROOT\\Device\\x.png",
            ]
            .map(str::to_owned),
        );
    }

    // The image a tool call named: inside is read, everything else is 403.
    let ok = t
        .get(&format!(
            "/v1/agents/{vera_id}/files/image?path={}",
            encode("shot.png")
        )).send().await.unwrap();
    assert_eq!(ok.status(), 200, "{}", ok.text().await.unwrap());
    // An image may also be in the system temp directory (where tools leave screenshots, and
    // where this test's directories are), so the absolute path out is the executable's.
    let exe = std::env::current_exe().unwrap().display().to_string();
    let mut refused_image = refused.clone();
    refused_image.push(exe.clone());
    refused_image.push(exe.replace('\\', "/"));
    for path in &refused_image {
        let resp = t
            .get(&format!(
                "/v1/agents/{vera_id}/files/image?path={}",
                encode(path)
            )).send().await.unwrap();
        assert_eq!(resp.status(), 403, "{path}: {}", resp.text().await.unwrap());
    }

    // The file browser's reads: the same.
    let ok = t
        .get(&format!(
            "/v1/agents/{vera_id}/files/content?path={}",
            encode("notes.txt")
        )).send().await.unwrap();
    assert_eq!(ok.status(), 200, "{}", ok.text().await.unwrap());
    let mut refused_text: Vec<String> = refused.iter().map(|p| p.replace(".png", ".txt")).collect();
    refused_text.push(secret_txt.clone());
    refused_text.push(secret_txt.replace('\\', "/"));
    refused_text.push(exe);
    for path in &refused_text {
        let resp = t
            .get(&format!(
                "/v1/agents/{vera_id}/files/content?path={}",
                encode(path)
            )).send().await.unwrap();
        assert_eq!(resp.status(), 403, "{path}: {}", resp.text().await.unwrap());
        let resp = t
            .get(&format!("/v1/agents/{vera_id}/files/tree?path={}", encode(path))).send().await.unwrap();
        assert_eq!(resp.status(), 403, "{path}: {}", resp.text().await.unwrap());
    }

    // Paths in an agent's output are made links only inside; the rest answer nothing.
    let mut inputs = vec!["notes.txt".to_owned()];
    inputs.extend(refused_text.iter().cloned());
    let resolved: Value = t.post_json(&format!("/v1/agents/{vera_id}/files/resolve"), json!({ "paths": inputs })).await;
    let entries = resolved["entries"].as_array().unwrap();
    assert_eq!(entries.len(), inputs.len());
    assert_eq!(entries[0]["path"], "notes.txt", "{resolved}");
    for (entry, input) in entries.iter().zip(&inputs).skip(1) {
        assert!(entry["path"].is_null(), "{input}: {entry}");
        // The answer names the input as it was sent.
        assert_eq!(entry["input"], input.as_str());
    }

    // Attachments are read by id only: a path in its place is not found.
    for id in [
        "..%2Ftoken",
        "..%5Ctoken",
        "C%3A%5Cx",
        "%5C%5Cs%5Cshare%5Cx",
    ] {
        assert_eq!(
            t.get(&format!("/v1/agents/{vera_id}/attachments/{id}"))
                .send().await.unwrap()
                .status(),
            404,
            "{id}"
        );
    }
}
