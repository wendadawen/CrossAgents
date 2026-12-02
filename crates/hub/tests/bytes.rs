use crossagents_hub::{HubConfig, Paths};
use reqwest::{Client, StatusCode};
use serde_json::json;
use std::path::Path;

fn link_dir(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("cmd")
            .raw_arg(format!(
                r#"/C mklink /J "{}" "{}""#,
                link.display(),
                target.display()
            ))
            .output()
            .expect("run mklink");
        assert!(
            output.status.success(),
            "junction: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("create symlink");
}

#[tokio::test]
async fn raw_files() {
    let home = tempfile::tempdir().unwrap();
    let hub = crossagents_hub::start(HubConfig::new(Paths::new(home.path()), 0))
        .await
        .unwrap();
    let base = format!("http://{}", hub.addr);
    let client = Client::new();
    let get = |path: String| {
        client
            .get(format!("{base}{path}"))
            .bearer_auth(&hub.read_token)
    };
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.js"), "secret").unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("中文 空.txt"), [0, 1, 255]).unwrap();
    let response = client.post(format!("{base}/v1/agents")).bearer_auth(&hub.token).json(&json!({"name":"bytes-test", "plugin":"claude", "role":"worker", "cwd":root.path().display().to_string()})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let agent: crossagents_api_types::Agent = response.json().await.unwrap();
    let agent_id = agent.id;
    let r = get(format!("/v1/agents/{agent_id}/files/raw?path=%E4%B8%AD%E6%96%87%20%E7%A9%BA.txt"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.headers()["content-disposition"],
        "attachment; filename*=UTF-8''%E4%B8%AD%E6%96%87%20%E7%A9%BA.txt"
    );
    assert_eq!(&r.bytes().await.unwrap()[..], &[0, 1, 255]);
    assert_eq!(
        get(format!("/v1/agents/{agent_id}/files/raw?path=missing"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let outside_file = outside.path().join("secret.js").display().to_string();
    let encoded: String = outside_file.bytes().map(|b| format!("%{b:02X}")).collect();
    let r = get(format!("/v1/agents/{agent_id}/files/raw?path={encoded}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    link_dir(outside.path(), &root.path().join("escape"));
    assert_eq!(
        get(format!("/v1/agents/{agent_id}/files/raw?path=escape/secret.js"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let big = std::fs::File::create(root.path().join("big")).unwrap();
    big.set_len(crossagents_hub::api_bytes::MAX_RAW_FILE_BYTES + 1)
        .unwrap();
    assert_eq!(
        get(format!("/v1/agents/{agent_id}/files/raw?path=big"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[tokio::test]
async fn raw_reads_run_and_task_by_key_and_id() {
    use crossagents_core::{Task, TaskId, TaskReport, TaskSpec, TaskStatus};
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let task_dir = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("run.bin"), [1, 0, 2]).unwrap();
    std::fs::write(task_dir.path().join("task.bin"), [3, 0, 4]).unwrap();
    let mut config = HubConfig::new(Paths::new(home.path()), 0);
    // The lead's CLI is not there, so its kickoff never starts a process.
    config.plugins.insert(
        "claude".into(),
        crossagents_plugins::PluginConfig {
            native_command: vec!["crossagents-test-no-such-cli".into()],
            ..Default::default()
        },
    );
    let hub = crossagents_hub::start(config).await.unwrap();
    let base = format!("http://{}", hub.addr);
    let client = Client::new();
    let created = client.post(format!("{base}/v1/agents")).bearer_auth(&hub.token)
        .json(&json!({"name":"planner", "plugin":"claude", "role":"worker", "cwd":workspace.path().display().to_string()}))
        .send().await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let planner: crossagents_api_types::Agent = created.json().await.unwrap();
    let created = client
        .post(format!("{base}/v1/runs"))
        .bearer_auth(&hub.token)
        .json(&json!({"request":"read files", "planner": planner.id}))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let run: crossagents_api_types::Run = created.json().await.unwrap();
    let run_id = run.id.to_string().parse().unwrap();
    let now = chrono::Utc::now();
    let task = Task {
        id: TaskId::new(),
        run_id,
        key: "bytes-task".into(),
        title: "Bytes".into(),
        spec: TaskSpec::default(),
        depends_on: vec![],
        issuer: None,
        assignee: None,
        reviewer: None,
        worker_template: None,
        reviewer_template: None,
        worker_fresh: true,
        worker_restore: false,
        worker_session: None,
        reviewer_session: None,
        model: None,
        effort: None,
        reviewer_fresh: true,
        status: TaskStatus::Pending,
        attempts: 0,
        runs: vec![],
        nudges: 0,
        branch: None,
        worktree: Some(task_dir.path().to_path_buf()),
        report: TaskReport::default(),
        parent: None,
        progress: None,
        handoffs: vec![],
        created_at: now,
        updated_at: now,
    };
    hub.bus.store().insert_task(&task).await.unwrap();
    let routes = [
        (
            format!("/v1/runs/{}/files/raw?path=run.bin", run.id),
            &[1, 0, 2][..],
        ),
        (
            format!(
                "/v1/runs/{}/tasks/{}/files/raw?path=task.bin",
                run.id, task.key
            ),
            &[3, 0, 4][..],
        ),
        (
            format!(
                "/v1/runs/{}/tasks/{}/files/raw?path=task.bin",
                run.id, task.id
            ),
            &[3, 0, 4][..],
        ),
    ];
    for (route, expected) in routes {
        let response = client
            .get(format!("{base}{route}"))
            .bearer_auth(&hub.read_token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{route}");
        assert_eq!(&response.bytes().await.unwrap()[..], expected, "{route}");
    }
}
