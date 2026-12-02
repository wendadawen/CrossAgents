mod attachment_tests;
mod translator_tests;

use std::collections::BTreeMap;

use crossagents_core::{McpServerSpec, OutputStream, SessionEventKind, ToolDetail, ToolStatus};
use serde_json::{Value, json};

use super::tools::{IMAGES_LIMIT, RESULT_LIMIT};
use super::*;

#[test]
fn codebuddy_site_selects_its_own_proxy_probe_host() {
    for (region, host) in [
        ("internal", "www.workbuddy.cn"),
        ("external", "www.codebuddy.ai"),
    ] {
        let env = vec![
            ("ANTHROPIC_BASE_URL".into(), String::new()),
            ("CODEBUDDY_INTERNET_ENVIRONMENT".into(), region.into()),
        ];
        assert_eq!(Flavor::Codebuddy.api_host(&env), host);
        assert_eq!(Flavor::Claude.api_host(&env), "api.anthropic.com");
    }
}

#[test]
fn launch_args_for_new_resumed_and_forked_sessions() {
    let launch = Launch {
        model: Some("haiku".into()),
        effort: Some("high".into()),
        bypass: true,
        permission_mode: None,
        mcp_servers: vec![McpServerSpec {
            name: "crossagents".into(),
            command: "/bin/crossagents".into(),
            args: vec!["mcp".into()],
            env: BTreeMap::from([("TOKEN".into(), "t".into())]),
        }],
        // A config directory with nothing in it: the test does not read the machine's
        // own MCP configuration.
        env: vec![("CLAUDE_CONFIG_DIR".into(), "/nonexistent/claude".into())],
        instructions: Some("You are w1.".into()),
        setting_sources: DEFAULT_SETTING_SOURCES.into(),
        allow_hooks: false,
    };
    let new = args(&launch, &Start::New("s1".into()), Flavor::Claude);
    let after = |flag: &str| {
        let i = new.iter().position(|a| a == flag).expect(flag);
        new[i + 1].clone()
    };
    assert_eq!(after("--input-format"), "stream-json");
    assert_eq!(after("--permission-prompt-tool"), "stdio");
    assert_eq!(after("--setting-sources"), "project,local");
    assert_eq!(after("--model"), "haiku");
    assert_eq!(after("--effort"), "high");
    assert_eq!(after("--append-system-prompt"), "You are w1.");
    assert_eq!(after("--session-id"), "s1");
    assert!(new.contains(&"--dangerously-skip-permissions".to_owned()));
    let mcp: Value = serde_json::from_str(&after("--mcp-config")).unwrap();
    assert_eq!(mcp["mcpServers"]["crossagents"]["env"]["TOKEN"], "t");

    // No servers of the hub's and none in the config directory the test names.
    let bare = Launch {
        env: vec![("CLAUDE_CONFIG_DIR".into(), "/nonexistent/claude".into())],
        ..Launch::default()
    };
    let resumed = args(&bare, &Start::Resume("s1".into()), Flavor::Claude);
    assert!(resumed.windows(2).any(|w| w == ["--resume", "s1"]));
    assert!(!resumed.contains(&"--mcp-config".to_owned()));
    assert!(!resumed.contains(&"--dangerously-skip-permissions".to_owned()));

    let fork = args(
        &bare,
        &Start::Fork {
            from: "s1".into(),
            id: "s2".into(),
            at: Some("m9".into()),
        },
        Flavor::Claude,
    );
    for pair in [
        ["--resume", "s1"],
        ["--session-id", "s2"],
        ["--resume-session-at", "m9"],
    ] {
        assert!(fork.windows(2).any(|w| w == pair), "{pair:?}");
    }
    assert!(fork.contains(&"--fork-session".to_owned()));
}

/// Hooks are off unless the agent allows them: the default launch switches them off
/// through `--settings`, and a launch that allows them passes no such settings.
#[test]
fn hooks_are_disabled_unless_the_launch_allows_them() {
    for flavor in [Flavor::Claude, Flavor::Codebuddy, Flavor::Qoder] {
        let off = args(&Launch::default(), &Start::New("s1".into()), flavor);
        let i = off
            .iter()
            .position(|a| a == "--settings")
            .unwrap_or_else(|| panic!("no --settings for {flavor:?}: {off:?}"));
        let settings: Value = serde_json::from_str(&off[i + 1]).unwrap();
        assert_eq!(settings["disableAllHooks"], json!(true), "{flavor:?}");

        let on = args(
            &Launch {
                allow_hooks: true,
                ..Launch::default()
            },
            &Start::New("s1".into()),
            flavor,
        );
        let hooks_on = on
            .iter()
            .position(|a| a == "--settings")
            .map(|i| serde_json::from_str::<Value>(&on[i + 1]).unwrap());
        assert!(
            hooks_on
                .as_ref()
                .is_none_or(|s| s.get("disableAllHooks").is_none()),
            "{flavor:?}: {on:?}"
        );
        // Claude Code signs no commit or pull request, whatever the hooks switch says.
        if flavor == Flavor::Claude {
            for launched in [&off, &on] {
                let i = launched.iter().position(|a| a == "--settings").unwrap();
                let settings: Value = serde_json::from_str(&launched[i + 1]).unwrap();
                assert_eq!(settings["attribution"], json!({ "commit": "", "pr": "" }));
                assert_eq!(settings["includeCoAuthoredBy"], json!(false));
            }
        } else {
            assert!(hooks_on.is_none(), "{flavor:?}: {on:?}");
        }
    }
}

#[test]
fn codebuddy_gets_the_protocol_without_claude_only_flags() {
    let args = args(
        &Launch::default(),
        &Start::New("s1".into()),
        Flavor::Codebuddy,
    );
    assert!(!args.contains(&"--permission-prompt-tool".to_owned()));
    for flag in [
        "--input-format",
        "--output-format",
        "--include-partial-messages",
        "--setting-sources",
        "--session-id",
    ] {
        assert!(args.contains(&flag.to_owned()), "{flag}");
    }
    // CodeBuddy loads its own `mcp.json`; strict mode would hide it, and passing it in
    // `--mcp-config` as well would start those servers twice.
    assert!(!args.contains(&"--strict-mcp-config".to_owned()));
}

/// The tool call, then its result with `content`; the detail that comes of them.
fn detail_of(name: &str, input: Value, content: Value) -> ToolDetail {
    let mut t = Translator::default();
    t.translate(
        &json!({ "type": "assistant", "message": { "id": "m", "role": "assistant",
        "content": [{ "type": "tool_use", "id": "t1", "name": name, "input": input }] } }),
    );
    let events = t.translate(&json!({ "type": "user", "message": { "role": "user",
        "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": content }] } }));
    events
        .into_iter()
        .find_map(|e| match e {
            SessionEventKind::ToolDetail { detail, .. } => Some(detail),
            _ => None,
        })
        .unwrap_or_default()
}

fn image_block(data: &str) -> Value {
    json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } })
}

#[test]
fn a_tool_results_images_are_kept_whole_after_its_text() {
    let long = "x".repeat(RESULT_LIMIT + 100);
    let detail = detail_of(
        "mcp__crossagents__gui_screenshot",
        json!({}),
        json!([{ "type": "text", "text": "saved" }, image_block(&long)]),
    );
    let blocks: Value = serde_json::from_str(&detail.result.unwrap()).unwrap();
    assert_eq!(blocks[0], json!({ "type": "text", "text": "saved" }));
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["data"], long.as_str());
    assert_eq!(blocks[1]["mimeType"], "image/png");
}

#[test]
fn images_over_the_limit_are_left_out_and_the_text_stays() {
    let huge = "x".repeat(IMAGES_LIMIT + 1);
    let detail = detail_of(
        "mcp__crossagents__gui_screenshot",
        json!({}),
        json!([{ "type": "text", "text": "saved" }, image_block(&huge)]),
    );
    assert_eq!(detail.result.as_deref(), Some("saved"));
}

#[test]
fn read_keeps_an_images_path_but_not_a_text_files() {
    let image = detail_of(
        "Read",
        json!({ "file_path": "C:/tmp/Shot.PNG" }),
        json!([image_block("YWJj")]),
    );
    assert!(image.arguments.unwrap().contains("Shot.PNG"));
    assert_eq!(image.result, None);
    let text = detail_of(
        "Read",
        json!({ "file_path": "a.rs" }),
        json!("fn main() {}"),
    );
    assert_eq!(text, ToolDetail::default());
}

#[test]
fn edits_without_a_structured_result_are_read_from_their_input() {
    let write = tool_detail(
        "Write",
        &json!({ "file_path": "/w/note.txt", "content": "v1\nv2" }),
        None,
        "Successfully created and wrote to new file: /w/note.txt",
        false,
    );
    assert_eq!(write.changes[0].kind, "add");
    assert_eq!(write.changes[0].diff, "@@ -0,0 +1,2 @@\n+v1\n+v2\n");
    let edit = tool_detail(
        "MultiEdit",
        &json!({ "file_path": "/w/a.rs", "edits": [
            { "old_string": "a", "new_string": "b" },
            { "old_string": "c", "new_string": "d\ne" },
        ] }),
        None,
        "ok",
        false,
    );
    assert_eq!(edit.changes[0].kind, "update");
    assert_eq!(edit.changes[0].diff, "@@ @@\n-a\n+b\n@@ @@\n-c\n+d\n+e\n");
    // A failed edit changed nothing.
    let failed = tool_detail(
        "Edit",
        &json!({ "file_path": "/w/a.rs", "old_string": "x", "new_string": "y" }),
        None,
        "String not found",
        true,
    );
    assert!(failed.changes.is_empty());
}

#[test]
fn effort_changes_use_each_cli_s_own_request() {
    assert_eq!(
        set_effort(Flavor::Claude, "high"),
        json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": "high" } })
    );
    assert_eq!(
        set_effort(Flavor::Codebuddy, "minimal"),
        json!({ "subtype": "set_config", "config": { "reasoningEffort": "minimal" } })
    );
    assert_eq!(
        set_effort(Flavor::Qoder, "xhigh"),
        json!({ "subtype": "apply_flag_settings", "settings": { "model": { "reasoningEffort": "xhigh" } } })
    );
}

#[test]
fn qoder_launch_args_env_withholding_and_api_host() {
    let launch = Launch {
        model: Some("ultimate".into()),
        effort: Some("high".into()),
        permission_mode: Some("acceptEdits".into()),
        setting_sources: DEFAULT_SETTING_SOURCES.into(),
        env: vec![("QODER_CONFIG_DIR".into(), "/nonexistent/qoder".into())],
        ..Launch::default()
    };
    let argv = args(&launch, &Start::New("s1".into()), Flavor::Qoder);
    assert!(!argv.contains(&"--verbose".to_owned()), "{argv:?}");
    assert!(argv.contains(&"--strict-mcp-config".to_owned()));
    assert!(argv.contains(&"--replay-user-messages".to_owned()));
    assert!(
        !argv
            .windows(2)
            .any(|w| w == ["--permission-prompt-tool", "stdio"]),
        "qodercli 1.1.101+ rejects --permission-prompt-tool stdio with stream-json: {argv:?}"
    );
    assert!(argv.windows(2).any(|w| w == ["--reasoning-effort", "high"]));
    assert!(!argv.contains(&"--effort".to_owned()));
    assert!(
        argv.windows(2)
            .any(|w| w == ["--permission-mode", "accept_edits"])
    );

    assert!(Flavor::Qoder.withholds("QODER_CONFIG_DIR"));
    assert!(Flavor::Qoder.withholds("QODERCLI_SESSION_ID"));
    assert!(Flavor::Qoder.withholds("QODERCN_RUNTIME"));
    // The person's own credentials and routing are withheld too: only the account's own
    // environment, applied after this, reaches the CLI.
    assert!(Flavor::Qoder.withholds("QODER_PERSONAL_ACCESS_TOKEN"));
    assert!(Flavor::Qoder.withholds("QODER_REGION"));
    assert!(Flavor::Qoder.withholds("ANTHROPIC_BASE_URL"));
    assert!(Flavor::Claude.withholds("ANTHROPIC_AUTH_TOKEN"));
    assert!(Flavor::Claude.withholds("CLAUDE_CONFIG_DIR"));
    assert!(!Flavor::Qoder.withholds("HTTPS_PROXY"));

    let unset = vec![
        ("ANTHROPIC_BASE_URL".into(), String::new()),
        ("QODER_REGION".into(), String::new()),
    ];
    assert_eq!(Flavor::Qoder.api_host(&unset), "api.qoder.sh");
    assert_eq!(
        Flavor::Qoder.api_host(&[
            ("ANTHROPIC_BASE_URL".into(), String::new()),
            ("QODER_REGION".into(), "cn".into()),
        ]),
        "gateway.qoder.com.cn"
    );
}

#[test]
fn qoder_recovers_context_window_from_ratio_and_parses_breakdown_and_quota() {
    let mut t = Translator::new(Flavor::Qoder);
    // Step 1: 10,000 input at 5% of a 200k window.
    t.translate(&stream(json!({
        "type": "message_start",
        "message": { "id": "m1", "usage": { "input_tokens": 10_000, "context_usage_ratio": 0.05 } }
    })));
    let mid = t.translate(&stream(json!({
        "type": "message_delta",
        "usage": { "input_tokens": 10_000, "cache_read_input_tokens": 6_000, "output_tokens": 200, "context_usage_ratio": 0.05 }
    })));
    let SessionEventKind::Usage { used, size, .. } = &mid[0] else {
        panic!("{mid:?}");
    };
    assert_eq!((*used, *size), (10_200, 200_000));

    // Step 2: 16,000 input at 8% of the same 200k window.
    t.translate(&stream(json!({
        "type": "message_start",
        "message": { "id": "m2" }
    })));
    t.translate(&stream(json!({
        "type": "message_delta",
        "usage": { "input_tokens": 16_000, "cache_read_input_tokens": 10_000, "output_tokens": 100, "context_usage_ratio": 0.08 }
    })));
    // Result sums both steps (26k input) and hardcodes `contextWindow: 0`.
    // Context size must still recover 200k (16k / 0.08), not 26k / 0.08.
    let (_, end) = t.turn_end(
        &json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "usage": {
                "input_tokens": 26_000,
                "cache_read_input_tokens": 16_000,
                "cache_creation_input_tokens": 0,
                "output_tokens": 300,
                "context_usage_ratio": 0.08
            },
            "modelUsage": { "auto": { "contextWindow": 0 } }
        }),
        false,
    );
    let SessionEventKind::Usage {
        used, size, tokens, ..
    } = &end[0]
    else {
        panic!("{end:?}");
    };
    assert_eq!((*used, *size), (16_100, 200_000));
    assert_eq!(t.context_size(), 200_000);
    let tokens = tokens.as_ref().unwrap();
    assert_eq!(
        (tokens.input, tokens.cached_input, tokens.output),
        (26_000, 16_000, 300)
    );

    // Qoder `get_context_usage` returns percentages; convert using recovered window.
    let ctx_answer = json!({
        "model": "auto",
        "contextWindow": { "usedPercentage": 8.0 },
        "categories": [
            { "type": "system_prompt", "percentage": 2.0 },
            { "type": "system_tools", "percentage": 3.0 },
            { "type": "messages", "percentage": 3.0 },
            { "type": "free_space", "percentage": 72.0 },
            { "type": "auto_compact", "percentage": 20.0 }
        ]
    });
    let parts = context_parts_for_window(&ctx_answer, t.context_size()).unwrap();
    assert_eq!(parts.len(), 5);
    assert_eq!(parts[0].id, "system_prompt");
    assert_eq!(parts[0].tokens, 4_000);
    assert_eq!(parts[3].id, "free_space");
    assert_eq!(parts[3].kind, "free");
    assert_eq!(parts[4].id, "autocompact_buffer");
    assert_eq!(parts[4].kind, "buffer");
    assert_eq!(parts[4].tokens, 40_000);

    // Qoder `get_usage_info` returns `{ usage: { ... }, session: { ... } }`.
    let quota = qoder_usage_limits(&json!({
        "usage": {
            "userId": "u1",
            "userType": "pro",
            "totalUsagePercentage": 42.5,
            "expiresAt": 1793084400,
            "isQuotaExceeded": false,
            "usageType": "credits",
            "userQuota": { "total": 2000, "used": 850, "remaining": 1150, "percentage": 42.5, "unit": "credits" },
            "addOnQuota": { "total": 500, "used": 100, "remaining": 400, "percentage": 20.0, "unit": "credits" }
        },
        "session": { "total_credits": 1.5, "model_usage": {} }
    }))
    .unwrap();
    assert_eq!(quota.plan.as_deref(), Some("pro"));
    assert_eq!(quota.windows.len(), 2);
    assert_eq!(quota.windows[0].used_percent, 42.5);
    assert_eq!(quota.windows[0].remaining, Some(1150.0));
    assert_eq!(quota.windows[0].total, Some(2000.0));
    assert!(quota.windows[0].resets_at.is_some());
    assert_eq!(
        quota.credits.as_ref().and_then(|c| c.balance.as_deref()),
        Some("1550.00")
    );
    assert!(quota.reached.is_none());
}

#[test]
fn codebuddy_withholds_an_enclosing_session_but_keeps_sign_in() {
    for key in [
        "CODEBUDDY_MCP_CONFIG",
        "CODEBUDDY_SESSION_ID",
        "CODEBUDDY_HOST",
        "CODEBUDDY_SERVICE_PROXY_URL",
        "codebuddy_force_lite_wb_bundle",
    ] {
        assert!(Flavor::Codebuddy.withholds(key), "{key}");
    }
    for key in [
        "CODEBUDDY_API_KEY",
        "CODEBUDDY_INTERNET_ENVIRONMENT",
        "HTTPS_PROXY",
    ] {
        assert!(!Flavor::Codebuddy.withholds(key), "{key}");
    }
    assert!(!Flavor::Claude.withholds("CODEBUDDY_MCP_CONFIG"));
}

#[test]
fn the_api_host_follows_the_gateway_an_agent_points_the_cli_at() {
    // An empty value keeps the process environment out of these: it means "unset".
    let unset = vec![
        ("ANTHROPIC_BASE_URL".to_owned(), String::new()),
        ("CODEBUDDY_INTERNET_ENVIRONMENT".to_owned(), String::new()),
    ];
    assert_eq!(Flavor::Claude.api_host(&unset), "api.anthropic.com");
    assert_eq!(Flavor::Codebuddy.api_host(&unset), "www.codebuddy.ai");

    let gateway = |url: &str| {
        Flavor::Claude.api_host(&[("ANTHROPIC_BASE_URL".to_owned(), url.to_owned())])
    };
    assert_eq!(
        gateway("https://api.deepseek.com/anthropic"),
        "api.deepseek.com"
    );
    assert_eq!(gateway("http://gateway.corp:8443/v1"), "gateway.corp");
    assert_eq!(gateway("api.deepseek.com"), "api.deepseek.com");
    assert_eq!(gateway("http://user:pass@10.0.0.9:8080"), "10.0.0.9");
}

fn stream(event: Value) -> Value {
    json!({ "type": "stream_event", "event": event, "parent_tool_use_id": null })
}

#[test]
fn streamed_text_is_not_repeated_and_tools_come_with_details() {
    let mut t = Translator::default();
    assert!(
        t.translate(&stream(
            json!({ "type": "message_start", "message": { "id": "m1" } })
        ))
        .is_empty()
    );
    assert_eq!(
        t.translate(&stream(json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": "Hel" } }))),
        [SessionEventKind::Output { stream: OutputStream::Text, text: "Hel".into() }]
    );
    let assistant = json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1", "content": [
        { "type": "text", "text": "Hello" },
        { "type": "tool_use", "id": "t1", "name": "PowerShell", "input": { "command": "git status\nmore" } },
    ]}});
    assert_eq!(
        t.translate(&assistant),
        [SessionEventKind::ToolCall {
            tool_call_id: "t1".into(),
            title: "git status".into(),
            kind: Some("execute".into()),
            status: ToolStatus::InProgress,
        }]
    );
    let result = json!({ "type": "user", "parent_tool_use_id": null,
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "fatal: nope\nExit code 128", "is_error": true }] },
        "tool_use_result": "Error: Exit code 128" });
    let events = t.translate(&result);
    let SessionEventKind::ToolDetail { detail, .. } = &events[0] else {
        panic!("{events:?}")
    };
    assert_eq!(detail.exit_code, Some(128));
    assert_eq!(detail.command.as_deref(), Some("git status\nmore"));
    assert_eq!(
        events[1],
        SessionEventKind::ToolCallUpdated {
            tool_call_id: "t1".into(),
            title: None,
            status: Some(ToolStatus::Failed)
        }
    );

    // A message that was not streamed shows its text; a subagent's steps are skipped.
    let plain = json!({ "type": "assistant", "message": { "id": "m2", "content": [{ "type": "text", "text": "Done" }] }});
    assert_eq!(
        t.translate(&plain),
        [SessionEventKind::Output {
            stream: OutputStream::Text,
            text: "Done".into()
        }]
    );
    let sub = json!({ "type": "assistant", "parent_tool_use_id": "t9", "message": { "id": "m3", "content": [{ "type": "text", "text": "x" }] }});
    assert!(t.translate(&sub).is_empty());
}

#[test]
fn shell_output_and_file_diffs_from_structured_results() {
    let shell = tool_detail(
        "Bash",
        &json!({ "command": "echo hi" }),
        Some(&json!({ "stdout": "hi", "stderr": "", "interrupted": false })),
        "hi",
        false,
    );
    assert_eq!(
        (shell.output.as_deref(), shell.exit_code),
        (Some("hi"), Some(0))
    );

    let edit = tool_detail(
        "Edit",
        &json!({ "file_path": "/w/a.txt" }),
        Some(&json!({ "filePath": "/w/a.txt", "structuredPatch": [
            { "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1, "lines": ["-v1", "+v2"] }] })),
        "ok",
        false,
    );
    assert_eq!(edit.changes[0].kind, "update");
    assert_eq!(edit.changes[0].diff, "@@ -1,1 +1,1 @@\n-v1\n+v2\n");

    let create = tool_detail(
        "Write",
        &json!({ "file_path": "/w/n.txt" }),
        Some(&json!({ "type": "create", "filePath": "/w/n.txt", "content": "a\nb" })),
        "ok",
        false,
    );
    assert_eq!(
        (
            create.changes[0].kind.as_str(),
            create.changes[0].diff.as_str()
        ),
        ("add", "@@ -0,0 +1,2 @@\n+a\n+b\n")
    );

    let mcp = tool_detail(
        "mcp__crossagents__task_list",
        &json!({ "all": true }),
        None,
        "[]",
        false,
    );
    assert_eq!(
        tool_call("mcp__crossagents__task_list", &json!({})),
        ("crossagents.task_list".into(), "mcp")
    );
    assert_eq!(mcp.result.as_deref(), Some("[]"));
    assert!(mcp.arguments.unwrap().contains("\"all\": true"));
}
