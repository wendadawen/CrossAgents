//! Guarded agents: safe commands go ahead, dangerous ones wait
//! for the person's answer in 需要你. Codex here is the mock app-server; `[tool CMD]` makes it
//! ask about CMD. `[tool-argv ...]` sends the executable and arguments separately.

mod common;

use common::{MOCK_AGENT, TestHub};
use crossagents_api_types::EventKind;
use crossagents_core::DriverKind;
use crossagents_plugins::PluginConfig;
use serde_json::{Value, json};

#[tokio::test]
async fn dangerous_commands_wait_for_the_person() {
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "codex".into(),
            PluginConfig {
                driver: Some(DriverKind::CodexNative),
                native_command: vec![MOCK_AGENT.into(), "app-server".into()],
                ..PluginConfig::default()
            },
        );
    })
    .await;
    let resp = t
        .post(
            "/v1/agents",
            json!({ "name": "cx", "plugin": "codex", "model": "mock-codex",
                    "cwd": t.home.path().display().to_string(), "config": { "permission": "guard" } }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let cx: Value = resp.json().await.unwrap();
    let cx_id = cx["id"].as_str().unwrap();
    let mut w = t.watch().await;

    // Safe: allowed at once, nobody asked.
    let mut safe = vec![("[tool cargo test --workspace]", "accept")];
    if cfg!(unix) {
        safe.push(("[tool-argv /bin/cat .github/workflows/ci.yml]", "approved"));
    }
    for (index, (command, decision)) in safe.iter().enumerate() {
        t.send(cx_id, command).await;
        let event = w
            .until("safe command decision", |e| {
                common::turn_completed(e) || matches!(e.kind, EventKind::HumanAsked { .. })
            })
            .await;
        assert!(
            common::turn_completed(&event),
            "unexpected approval for {command}"
        );
        assert_eq!(w.output().matches("permission=").count(), index + 1);
        assert!(
            last_permission(&w.output()).starts_with(*decision),
            "{}",
            w.output()
        );
    }
    assert!(
        !w.seen
            .iter()
            .any(|e| matches!(e.kind, EventKind::HumanAsked { .. }))
    );

    // Dangerous: the person is asked, and their answer decides.
    let denied = [
        "git push origin main",
        "echo x > .github/workflows/ci.yml",
        "cat .github/workflows/ci.yml; git push origin main",
        "/bin/cat .github/workflows/ci.yml",
        "-reason /bin/cat .github/workflows/ci.yml",
        "rg -n 'ARCH|arch-guard|check.*guard' .github/workflows/ci.yml | head",
        r#"/bin/zsh -lc "rustfmt --edition 2024 crates/hub/tests/messaging.rs crates/orchestrator/src/tests_segments/tests_address.rs; git diff --check; git status --short; command -v node; command -v crossagents; rg -n 'ARCH|arch-guard|check.*guard' .github/workflows/ci.yml | head""#,
    ];
    for (index, command) in denied.into_iter().enumerate() {
        t.send(cx_id, &format!("[tool {command}]")).await;
        let asked = w
            .until("guarded command decision", |e| {
                matches!(e.kind, EventKind::HumanAsked { .. }) || common::turn_completed(e)
            })
            .await;
        let EventKind::HumanAsked { item } = asked.kind else {
            panic!("missing approval for {command}")
        };
        let display = command.strip_prefix("-reason ").unwrap_or(command);
        assert!(item.text.contains(display), "{}", item.text);
        assert_eq!(item.options, ["允许", "拒绝"]);
        let resp = t
            .post(
                &format!("/v1/questions/{}/answer", item.id),
                json!({ "answer": "拒绝" }),
            )
            .await;
        assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
        while w.output().matches("permission=").count() < safe.len() + index + 1 {
            w.turn_completed().await;
        }
        assert!(
            last_permission(&w.output()).starts_with("decline"),
            "{}",
            w.output()
        );
    }

    // Allowing goes ahead.
    t.send(cx_id, "[tool npm publish]").await;
    let asked = w
        .until("approval asked", |e| {
            matches!(&e.kind, EventKind::HumanAsked { item } if item.text.contains("npm publish"))
        })
        .await;
    let EventKind::HumanAsked { item } = asked.kind else {
        unreachable!()
    };
    let answered: Value = t
        .post(
            &format!("/v1/questions/{}/answer", item.id),
            json!({ "answer": "允许" }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(answered["status"], "answered");
    while w.output().matches("permission=").count() < safe.len() + denied.len() + 1 {
        w.turn_completed().await;
    }
    assert!(
        last_permission(&w.output()).starts_with("accept"),
        "{}",
        w.output()
    );
}

/// What the latest `permission=` said.
fn last_permission(output: &str) -> &str {
    output.rsplit("permission=").next().unwrap_or_default()
}
