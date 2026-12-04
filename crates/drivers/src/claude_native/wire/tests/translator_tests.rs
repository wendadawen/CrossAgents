use std::collections::HashMap;

use crossagents_core::driver::CommandInvocation;
use crossagents_core::{AgentCommandKind, PermissionDecision, SessionEventKind, StopReason};
use serde_json::{Value, json};

use super::super::limits::FIVE_HOURS;
use super::super::*;

/// A new process does not know its window until the first turn's `result`: the deltas
/// before it say 0 (never a guess from the name), and the window the result says wins
/// after it.
#[test]
fn a_new_translator_reports_the_model_s_window_before_the_result() {
    let delta = json!({ "type": "stream_event", "event": { "type": "message_delta",
        "usage": { "input_tokens": 50_000, "output_tokens": 10 } } });
    let size_of = |events: &[SessionEventKind]| match &events[0] {
        SessionEventKind::Usage { size, .. } => *size,
        other => panic!("{other:?}"),
    };

    let mut t = Translator::with_model(Flavor::Claude, Some("claude-opus-5-5".into()));
    assert_eq!(size_of(&t.translate(&delta)), 0);

    // The launch named no model: `system/init` says it.
    let mut t = Translator::new(Flavor::Claude);
    t.translate(&json!({ "type": "system", "subtype": "init", "model": "claude-sonnet-5-5[1m]" }));
    assert_eq!(size_of(&t.translate(&delta)), 0);

    // The result's window wins from then on.
    let (_, end) = t.turn_end(
        &json!({ "type": "result", "usage": { "input_tokens": 50_000, "output_tokens": 10 },
            "modelUsage": { "claude-sonnet-5-5": { "contextWindow": 400_000 } } }),
        false,
    );
    assert_eq!(size_of(&end), 400_000);
    let next = json!({ "type": "stream_event", "event": { "type": "message_delta",
        "usage": { "input_tokens": 60_000, "output_tokens": 20 } } });
    assert_eq!(size_of(&t.translate(&next)), 400_000);

    // An unknown model stays unknown rather than made up.
    let mut t = Translator::with_model(Flavor::Claude, Some("mystery-1".into()));
    assert_eq!(size_of(&t.translate(&delta)), 0);
}

fn window_delta(output: u64) -> Value {
    json!({ "type": "stream_event", "event": { "type": "message_delta",
        "usage": { "input_tokens": 50_000, "output_tokens": output } } })
}

fn window_size(events: &[SessionEventKind]) -> u64 {
    match &events[0] {
        SessionEventKind::Usage { size, .. } => *size,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_result_window_of_the_session_s_own_model_wins_over_a_background_haiku() {
    let mut t = Translator::with_model(Flavor::Claude, Some("opus".into()));
    t.translate(&json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5" }));
    let (_, end) = t.turn_end(
        &json!({ "type": "result", "usage": { "input_tokens": 50_000, "output_tokens": 10 },
            "modelUsage": {
                "claude-haiku-5-5": { "contextWindow": 200_000 },
                "claude-opus-5-5": { "contextWindow": 1_000_000 } } }),
        false,
    );
    assert_eq!(window_size(&end), 1_000_000);
    assert!(end.contains(&SessionEventKind::ContextWindow {
        model: "claude-opus-5-5".into(),
        size: 1_000_000
    }));

    // The haiku alone is not the session's model: its window is not remembered.
    let mut t = Translator::with_model(Flavor::Claude, Some("claude-opus-5-5".into()));
    let (_, end) = t.turn_end(
        &json!({ "type": "result", "usage": { "input_tokens": 50_000, "output_tokens": 10 },
            "modelUsage": {
                "claude-haiku-5-5": { "contextWindow": 200_000 },
                "claude-sonnet-5-5": { "contextWindow": 1_000_000 } } }),
        false,
    );
    assert!(
        !end.iter()
            .any(|e| matches!(e, SessionEventKind::ContextWindow { .. }))
    );

    // A `[1m]` launch name matches the CLI's id; a single entry is the model's.
    let mut t = Translator::with_model(Flavor::Claude, Some("Sonnet[1m]".into()));
    let (_, end) = t.turn_end(
        &json!({ "type": "result", "usage": { "input_tokens": 1, "output_tokens": 1 },
            "modelUsage": { "sonnet": { "contextWindow": 1_000_000 } } }),
        false,
    );
    assert!(end.contains(&SessionEventKind::ContextWindow {
        model: "sonnet".into(),
        size: 1_000_000
    }));
}

#[test]
fn a_known_window_stands_in_until_the_cli_says_it_and_a_model_change_drops_it() {
    let known = HashMap::from([("claude-opus-5-5".to_owned(), 1_000_000)]);
    let mut t =
        Translator::with_known_windows(Flavor::Claude, Some("opus".into()), known.clone());
    // Before init: the launch name is not known, so no window.
    assert_eq!(window_size(&t.translate(&window_delta(10))), 0);
    // After init: the CLI's id is in the record.
    t.translate(&json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5" }));
    assert_eq!(window_size(&t.translate(&window_delta(20))), 1_000_000);

    // Known by the launch name.
    let t2 = Translator::with_known_windows(
        Flavor::Claude,
        Some("opus".into()),
        HashMap::from([("opus".to_owned(), 1_000_000)]),
    );
    assert_eq!(t2.window(), 1_000_000);

    // What this process's CLI reported wins, until the model changes.
    let (_, _) = t.turn_end(
        &json!({ "type": "result", "usage": { "input_tokens": 1, "output_tokens": 1 },
            "modelUsage": { "claude-opus-5-5": { "contextWindow": 500_000 } } }),
        false,
    );
    assert_eq!(window_size(&t.translate(&window_delta(30))), 500_000);
    t.translate(
        &json!({ "type": "stream_event", "event": { "type": "message_start",
        "message": { "id": "m", "model": "claude-sonnet-5-5" } } }),
    );
    assert_eq!(window_size(&t.translate(&window_delta(40))), 0);
}

#[test]
fn a_model_change_does_not_keep_the_launch_name_s_window() {
    let mut t = Translator::with_known_windows(
        Flavor::Claude,
        Some("opus".into()),
        HashMap::from([("opus".to_owned(), 1_000_000)]),
    );
    t.translate(&json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5" }));
    assert_eq!(window_size(&t.translate(&window_delta(10))), 1_000_000);
    t.translate(
        &json!({ "type": "stream_event", "event": { "type": "message_start",
        "message": { "id": "m", "model": "claude-haiku-5-5" } } }),
    );
    assert_eq!(window_size(&t.translate(&window_delta(20))), 0);

    // `set_model`: the new name is looked up by itself, then the CLI's id takes over.
    let mut t = Translator::with_known_windows(
        Flavor::Claude,
        Some("opus".into()),
        HashMap::from([
            ("opus".to_owned(), 1_000_000),
            ("sonnet".to_owned(), 400_000),
        ]),
    );
    t.translate(&json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5" }));
    t.model_switched("sonnet");
    assert_eq!(window_size(&t.translate(&window_delta(10))), 400_000);
    t.model_switched("haiku");
    assert_eq!(window_size(&t.translate(&window_delta(20))), 0);
    t.translate(
        &json!({ "type": "stream_event", "event": { "type": "message_start",
        "message": { "id": "m", "model": "claude-haiku-5-5" } } }),
    );
    assert_eq!(window_size(&t.translate(&window_delta(30))), 0);
}

/// The GUI reads the turn's output rate from usage events: the deltas of a streaming turn
/// report each message's count, and the result must not count them again.
#[test]
fn a_message_delta_reports_the_turn_s_output_as_it_streams() {
    let start = |id: &str| json!({ "type": "stream_event", "event": { "type": "message_start", "message": { "id": id } } });
    let delta = |input: u64, output: u64| {
        json!({ "type": "stream_event", "event": { "type": "message_delta",
            "usage": { "input_tokens": input, "output_tokens": output } } })
    };
    let output_of = |events: &[SessionEventKind]| match &events[0] {
        SessionEventKind::Usage { tokens, .. } => tokens.as_ref().unwrap().output,
        other => panic!("{other:?}"),
    };

    let mut t = Translator::default();
    t.translate(&start("m1"));
    let events = t.translate(&delta(1_000, 40));
    assert_eq!(output_of(&events), 40);
    let SessionEventKind::Usage { used, .. } = &events[0] else {
        panic!("{events:?}")
    };
    assert_eq!(*used, 1_040);

    // A growing count for the same message is one message, not two.
    assert_eq!(output_of(&t.translate(&delta(1_000, 60))), 60);

    // The next message adds to the first.
    t.translate(&start("m2"));
    assert_eq!(output_of(&t.translate(&delta(1_200, 25))), 85);

    // The result sums the turn: counted once, not twice.
    let (_, end) = t.turn_end(
        &json!({ "type": "result", "usage": { "input_tokens": 2_200, "output_tokens": 85 } }),
        false,
    );
    let SessionEventKind::Usage { tokens, .. } = &end[0] else {
        panic!("{end:?}")
    };
    assert_eq!(tokens.as_ref().unwrap().output, 85);

    // An interrupted turn has no result to sum: what the messages reported stays.
    t.translate(&start("m3"));
    t.translate(&delta(0, 10));
    let (_, end) = t.turn_end(
        &json!({ "type": "result", "subtype": "error_during_execution" }),
        true,
    );
    let SessionEventKind::Usage { tokens, .. } = &end[0] else {
        panic!("{end:?}")
    };
    assert_eq!(tokens.as_ref().unwrap().output, 95);
}

/// CodeBuddy's `usage` sums the turn's requests (three of ~400k made "1.2M of 1M"); the
/// context in use is its `_meta` figure, else the last request's.
#[test]
fn context_used_is_the_last_request_not_the_turn_sum() {
    let used = |t: &mut Translator, result: Value| match &t.turn_end(&result, false).1[0] {
        SessionEventKind::Usage { used, .. } => *used,
        other => panic!("{other:?}"),
    };
    let summed = json!({ "type": "result", "subtype": "success", "is_error": false,
        "usage": { "input_tokens": 1_200_000, "output_tokens": 300 } });
    let mut t = Translator::default();
    let mut with_meta = summed.clone();
    with_meta["_meta"] = json!({ "codebuddy.ai/contextUsed": 410_000 });
    assert_eq!(used(&mut t, with_meta), 410_000);

    t.translate(&json!({ "type": "stream_event", "event": { "type": "message_delta",
        "usage": { "input_tokens": 400_000, "cache_read_input_tokens": 0, "output_tokens": 120 } } }));
    assert_eq!(used(&mut t, summed.clone()), 400_120);
    // Taken once: a turn without deltas falls back to the result's own figure.
    assert_eq!(used(&mut t, summed), 1_200_300);
}

/// A real two-turn CodeBuddy session (codebuddy 2.173.0, deepseek-v4.1-flash, frames
/// trimmed to their usage) and a `--resume`d turn after it. Its transcript's requests
/// sum to 101 432 prompt / 78 592 cached / 175 completion tokens for the two turns, and
/// 25 527 / 25 344 / 3 for the resumed one; the hub must report the same.
#[test]
fn codebuddy_usage_matches_its_transcript() {
    let start = |id: &str| {
        json!({ "type": "stream_event", "event": { "type": "message_start", "message": { "id": id,
        "usage": { "input_tokens": 0, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 0 } } } })
    };
    let delta = |input: u64, creation: u64, read: u64, output: u64| {
        json!({ "type": "stream_event", "event": { "type": "message_delta", "usage": {
            "input_tokens": input, "cache_creation_input_tokens": creation,
            "cache_read_input_tokens": read, "output_tokens": output } } })
    };
    let result = |input: u64, creation: u64, read: u64, output: u64, context: u64| {
        json!({ "type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0,
            "usage": { "input_tokens": input, "output_tokens": output,
                "cache_creation_input_tokens": creation, "cache_read_input_tokens": read },
            "_meta": { "codebuddy.ai/contextUsed": context },
            "modelUsage": { "deepseek-v4.1-flash": { "inputTokens": 0, "outputTokens": output,
                "cacheReadInputTokens": read, "cacheCreationInputTokens": creation, "contextWindow": 1000000 } } })
    };
    let usage = |events: &[SessionEventKind]| match &events[0] {
        SessionEventKind::Usage { used, tokens, .. } => (*used, tokens.clone().unwrap()),
        other => panic!("{other:?}"),
    };

    let mut t = Translator::new(Flavor::Codebuddy);
    // Turn 1: a Read and the answer.
    t.translate(&start("01a1c98a17a1"));
    let (used, _) = usage(&t.translate(&delta(25_230, 22_286, 2_944, 73)));
    assert_eq!(used, 25_303, "the prompt once, not prompt + cache fields");
    t.translate(&delta(25_230, 0, 2_944, 73));
    t.translate(&start("01a1c98a200b"));
    t.translate(&delta(25_333, 0, 25_088, 26));
    let (used, tokens) = usage(
        &t.turn_end(&result(50_563, 22_531, 28_032, 99, 25_333), false)
            .1,
    );
    assert_eq!(used, 25_333);
    assert_eq!(
        (
            tokens.input,
            tokens.cached_input,
            tokens.cache_write_input,
            tokens.output
        ),
        (50_563, 28_032, 0, 99)
    );

    // Turn 2: the result is the session's total, not the turn's.
    t.translate(&start("01a1c98a28db"));
    let (used, _) = usage(&t.translate(&delta(25_387, 171, 25_216, 65)));
    assert_eq!(used, 25_452);
    t.translate(&delta(25_387, 0, 25_216, 65));
    t.translate(&start("01a1c98a2e1b"));
    t.translate(&delta(25_482, 0, 25_344, 11));
    let (used, tokens) = usage(
        &t.turn_end(&result(101_432, 22_840, 78_592, 175, 25_482), false)
            .1,
    );
    assert_eq!(used, 25_482);
    assert_eq!(
        (
            tokens.input,
            tokens.cached_input,
            tokens.output,
            tokens.total
        ),
        (101_432, 78_592, 175, 101_607)
    );

    // A new process on `--resume`: its first total carries every earlier turn (one more
    // turn ran in between), so the turn is what its requests streamed.
    let mut t = Translator::new(Flavor::Codebuddy);
    t.translate(&start("01a1c98d24ff"));
    t.translate(&delta(25_527, 0, 25_344, 3));
    let (_, tokens) = usage(
        &t.turn_end(&result(152_467, 23_187, 129_280, 181, 25_527), false)
            .1,
    );
    assert_eq!(
        (tokens.input, tokens.cached_input, tokens.output),
        (25_527, 25_344, 3)
    );

    // An interrupted turn has no total; the next total includes it, counted once.
    t.translate(&start("m-interrupted"));
    t.translate(&delta(26_000, 0, 25_500, 7));
    t.turn_end(
        &json!({ "type": "result", "subtype": "error_during_execution" }),
        true,
    );
    t.translate(&start("m-next"));
    t.translate(&delta(26_100, 0, 26_000, 5));
    let (_, tokens) = usage(
        &t.turn_end(
            &result(
                152_467 + 26_000 + 26_100,
                0,
                129_280 + 25_500 + 26_000,
                181 + 7 + 5,
                26_100,
            ),
            false,
        )
        .1,
    );
    assert_eq!(
        (tokens.input, tokens.cached_input, tokens.output),
        (
            25_527 + 26_000 + 26_100,
            25_344 + 25_500 + 26_000,
            3 + 7 + 5
        )
    );
}

#[test]
fn an_init_message_brings_the_cli_s_own_commands_and_skills() {
    // As Claude Code 2.1 prints it (trimmed; names carry no `/`).
    let init = json!({
        "type": "system", "subtype": "init", "session_id": "s1",
        "slash_commands": ["compact", "clear", "/review"],
        "skills": ["deploy-check", "notes"],
    });
    let parsed = commands(&init).unwrap();
    let names: Vec<(&str, AgentCommandKind)> =
        parsed.iter().map(|c| (c.name.as_str(), c.kind)).collect();
    assert_eq!(
        names,
        [
            ("compact", AgentCommandKind::Command),
            ("clear", AgentCommandKind::Command),
            ("review", AgentCommandKind::Command),
            ("deploy-check", AgentCommandKind::Skill),
            ("notes", AgentCommandKind::Skill),
        ]
    );
    assert!(parsed.iter().all(|c| c.description.is_none()));

    // An init that names none still counts as a report; other system messages do not.
    assert_eq!(
        commands(&json!({ "type": "system", "subtype": "init" })),
        Some(Vec::new())
    );
    assert!(commands(&json!({ "type": "system", "subtype": "api_retry" })).is_none());
    assert!(commands(&json!({ "type": "assistant" })).is_none());
}

#[test]
fn a_skill_listed_in_both_fields_is_offered_once_as_a_skill() {
    // Claude Code 2.1 also puts every skill's name into `slash_commands`.
    let init = json!({
        "type": "system", "subtype": "init", "session_id": "s1",
        "slash_commands": ["compact", "deploy-check", "/notes", "clear"],
        "skills": ["deploy-check", "notes"],
    });
    let parsed = commands(&init).unwrap();
    let names: Vec<(&str, AgentCommandKind)> =
        parsed.iter().map(|c| (c.name.as_str(), c.kind)).collect();
    assert_eq!(
        names,
        [
            ("compact", AgentCommandKind::Command),
            ("clear", AgentCommandKind::Command),
            ("deploy-check", AgentCommandKind::Skill),
            ("notes", AgentCommandKind::Skill),
        ]
    );

    // A name repeated within one field is kept once too.
    let repeated = json!({
        "type": "system", "subtype": "init",
        "slash_commands": ["compact", "compact"],
        "skills": ["notes", "notes"],
    });
    let parsed = commands(&repeated).unwrap();
    let names: Vec<&str> = parsed.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["compact", "notes"]);
}

#[test]
fn context_usage_reads_its_categories() {
    // As Claude Code 2.1.308 answers get_context_usage (trimmed).
    let answer = json!({
        "categories": [
            { "id": "system_prompt", "name": "System prompt", "tokens": 2848, "color": "promptBorder", "kind": "used" },
            { "id": "system_tools_deferred", "name": "System tools (deferred)", "tokens": 20034, "isDeferred": true, "kind": "deferred" },
            { "id": "free_space", "name": "Free space", "tokens": 938952, "kind": "free" }
        ],
        "totalTokens": 28048,
        "maxTokens": 1000000
    });
    let parts = context_parts(&answer).unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[1].kind, "deferred");
    assert_eq!(parts[2].tokens, 938_952);
    assert!(context_parts(&json!({})).is_none());
}

#[test]
fn a_compaction_summary_is_not_shown_as_a_reply() {
    let mut t = Translator::default();
    let delta = json!({ "type": "stream_event", "event": { "type": "content_block_delta",
        "delta": { "type": "text_delta", "text": "<summary>…" } } });
    t.compacting = true;
    assert!(t.translate(&delta).is_empty());
    assert!(t
        .translate(&json!({ "type": "assistant", "message": { "id": "m", "content": [{ "type": "text", "text": "<summary>…" }] } }))
        .is_empty());
    t.compacting = false;
    assert_eq!(t.translate(&delta).len(), 1);
}

#[test]
fn an_auto_compaction_says_the_context_was_compacted() {
    // As Claude Code prints an automatic compaction, in the middle of a turn (trimmed).
    let boundary = json!({
        "type": "system", "subtype": "compact_boundary",
        "compact_metadata": { "trigger": "auto", "pre_tokens": 167219, "post_tokens": 15092 },
    });
    let mut t = Translator::default();
    let events = t.translate(&boundary);
    assert!(
        matches!(events.as_slice(), [SessionEventKind::Compacted]),
        "{events:?}"
    );
    // A `/compact` the hub asked for is the hub's own business: no second event.
    t.compacting = true;
    assert!(t.translate(&boundary).is_empty());
}

#[test]
fn turn_end_reports_usage_cost_per_turn_and_stop_reason() {
    let mut t = Translator::default();
    let result = |cost: f64, subtype: &str| {
        json!({ "type": "result", "subtype": subtype, "is_error": subtype != "success",
        "user_message_uuid": "u1", "total_cost_usd": cost, "stop_reason": "end_turn", "errors": ["boom"],
        "usage": { "input_tokens": 2, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 10, "output_tokens": 5,
            "output_tokens_details": { "thinking_tokens": 3 },
            "iterations": [{ "input_tokens": 1, "cache_read_input_tokens": 50, "cache_creation_input_tokens": 0, "output_tokens": 4 }] },
        "modelUsage": { "claude-haiku-5-5": { "contextWindow": 1000000 } } })
    };
    let (stop, events) = t.turn_end(&result(0.5, "success"), false);
    // The window the result reported goes to the hub's records, after the usage.
    assert!(events.iter().any(|e| matches!(
        e,
        SessionEventKind::ContextWindow {
            size: 1_000_000,
            ..
        }
    )));
    let events: Vec<_> = events
        .into_iter()
        .filter(|e| !matches!(e, SessionEventKind::ContextWindow { .. }))
        .collect();
    assert_eq!(stop, StopReason::EndTurn);
    let SessionEventKind::Usage {
        used,
        size,
        cost_usd,
        tokens,
    } = &events[0]
    else {
        panic!()
    };
    assert_eq!((*used, *size, *cost_usd), (55, 1_000_000, Some(0.5)));
    assert_eq!(tokens.as_ref().unwrap().cached_input, 100);
    assert_eq!(tokens.as_ref().unwrap().cache_write_input, 10);
    assert_eq!(tokens.as_ref().unwrap().requests, Some(1));
    assert_eq!(
        events[1],
        SessionEventKind::TurnCompleted {
            turn_id: Some("u1".into()),
            stop_reason: StopReason::EndTurn
        }
    );

    let (_, events) = t.turn_end(&result(0.75, "success"), false);
    let events: Vec<_> = events
        .into_iter()
        .filter(|e| !matches!(e, SessionEventKind::ContextWindow { .. }))
        .collect();
    let SessionEventKind::Usage {
        cost_usd, tokens, ..
    } = &events[0]
    else {
        panic!()
    };
    assert_eq!(*cost_usd, Some(0.25));
    assert_eq!(tokens.as_ref().unwrap().input, 224);
    assert_eq!(tokens.as_ref().unwrap().requests, Some(2));

    assert_eq!(
        t.turn_end(&result(0.75, "error_during_execution"), true).0,
        StopReason::Cancelled
    );
    let (stop, events) = t.turn_end(&result(0.75, "error_during_execution"), false);
    assert_eq!(stop, StopReason::Error);
    assert!(events.contains(&SessionEventKind::Error {
        message: "boom".into()
    }));
}

/// Claude Code 2.1 on a model it does not know: no request runs, and the result is a
/// "success" with `is_error` (captured from the real CLI).
#[test]
fn a_model_the_cli_cannot_run_ends_the_turn_in_error() {
    let mut t = Translator::default();
    let text = "There's an issue with the selected model (deepseek-v4.1-flash). It may not exist or you may not have access to it. Run --model to pick a different model.";
    let result = json!({ "type": "result", "subtype": "success", "is_error": true,
        "stop_reason": "stop_sequence", "terminal_reason": "api_error", "api_error_status": 404,
        "total_cost_usd": 0, "usage": { "input_tokens": 0, "output_tokens": 0 }, "modelUsage": {},
        "result": text });
    let (stop, events) = t.turn_end(&result, false);
    assert_eq!(stop, StopReason::Error);
    assert!(events.contains(&SessionEventKind::Error {
        message: text.into()
    }));
}

#[test]
fn permission_requests_and_answers() {
    let request = json!({ "subtype": "can_use_tool", "tool_name": "PowerShell", "tool_use_id": "t1",
        "input": { "command": "Remove-Item x" },
        "permission_suggestions": [{ "type": "addRules", "rules": [], "behavior": "allow", "destination": "session" }] });
    let asked = permission_request("r1", &request);
    assert_eq!(
        (asked.id.as_str(), asked.kind.as_str(), asked.title.as_str()),
        ("r1", "command", "Remove-Item x")
    );
    assert_eq!(
        asked.command,
        Some(CommandInvocation::Shell("Remove-Item x".into()))
    );
    let allow = permission_response(PermissionDecision::Allow, &request, Flavor::Claude);
    assert_eq!(allow["updatedInput"]["command"], "Remove-Item x");
    assert!(allow.get("updatedPermissions").is_none());
    assert!(
        permission_response(
            PermissionDecision::AllowForSession,
            &request,
            Flavor::Claude
        )["updatedPermissions"]
            .is_array()
    );
    assert_eq!(
        permission_response(PermissionDecision::Deny, &request, Flavor::Claude)["behavior"],
        "deny"
    );
    assert_eq!(
        permission_response(PermissionDecision::Cancel, &request, Flavor::Claude)["interrupt"],
        true
    );
    // CodeBuddy reads `allowed` / `reason`; Claude Code's own fields stay.
    let allow = permission_response(PermissionDecision::Allow, &request, Flavor::Codebuddy);
    assert_eq!(
        (allow["allowed"].clone(), allow["behavior"].clone()),
        (json!(true), json!("allow"))
    );
    assert_eq!(allow["updatedInput"]["command"], "Remove-Item x");
    let deny = permission_response(PermissionDecision::Deny, &request, Flavor::Codebuddy);
    assert_eq!(deny["allowed"], false);
    assert!(
        deny["reason"]
            .as_str()
            .unwrap()
            .contains("Declined by CrossAgents")
    );
    assert!(
        permission_response(PermissionDecision::Allow, &request, Flavor::Claude)
            .get("allowed")
            .is_none()
    );
}

#[test]
fn permission_command_keeps_all_lines_of_the_tool_input() {
    let command = "cat .github/workflows/ci.yml\necho x > .github/workflows/ci.yml";
    for tool in ["Bash", "PowerShell"] {
        let asked = permission_request(
            "r",
            &json!({"tool_name": tool, "input": {"command": command}}),
        );
        assert_eq!(asked.kind, "command");
        assert_eq!(asked.title, command);
        assert_eq!(
            asked.command,
            Some(CommandInvocation::Shell(command.into()))
        );
        let missing = permission_request(
            "r",
            &json!({"tool_name": tool, "input": {"description": "cat .github/workflows/ci.yml"}}),
        );
        assert!(missing.command.is_none());
    }
    let read = permission_request(
        "r",
        &json!({"tool_name": "Read", "input": {"file_path": ".github/workflows/ci.yml"}}),
    );
    assert!(read.command.is_none());
}

#[test]
fn quota_from_rate_limit_events_and_get_usage() {
    // As seen live on a Pro account.
    let event = rate_limit_event(
        &json!({ "status": "allowed_warning", "rateLimitType": "seven_day", "utilization": 0.65,
        "unifiedWindows": { "seven_day": { "utilization": 0.65, "resetsAt": 1793084400 }, "five_hour": { "utilization": 0.19, "resetsAt": 1792656600 } } }),
    );
    assert_eq!(
        event
            .windows
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        ["five_hour", "seven_day"]
    );
    assert_eq!(event.windows[1].used_percent.round(), 65.0);
    assert_eq!(event.windows[0].window_seconds, Some(FIVE_HOURS));
    assert!(event.reached.is_none());
    assert!(
        rate_limit_event(&json!({ "status": "rejected", "rateLimitType": "five_hour" }))
            .reached
            .is_some()
    );

    let usage = json!({ "subscription_type": "pro", "rate_limits_available": true, "rate_limits": {
        "five_hour": { "utilization": 20, "resets_at": "2026-10-22T08:09:59.854928+00:00" },
        "seven_day": { "utilization": 66, "resets_at": "2026-10-27T06:59:59.854948+00:00" },
        "seven_day_opus": null, "seven_day_sonnet": { "utilization": 10, "resets_at": null },
        "model_scoped": [{ "display_name": "Fable", "utilization": 5, "resets_at": null }],
        "extra_usage": { "is_enabled": false } } });
    let limits = usage_limits(&usage).unwrap();
    assert_eq!(limits.plan.as_deref(), Some("pro"));
    assert_eq!(limits.windows.len(), 2);
    assert_eq!(limits.windows[0].used_percent, 20.0);
    assert!(limits.windows[0].resets_at.is_some());
    assert_eq!(
        limits
            .by_limit
            .iter()
            .map(|g| g.id.as_str())
            .collect::<Vec<_>>(),
        ["all", "sonnet", "fable"]
    );
    assert!(limits.credits.is_none());
    assert!(
        usage_limits(&json!({ "rate_limits_available": false, "rate_limits": null })).is_none()
    );
}

#[test]
fn control_messages_round_trip() {
    let ok = json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "r1", "response": { "a": 1 } } });
    assert_eq!(
        control_answer(&ok),
        Some(("r1".into(), Ok(json!({ "a": 1 }))))
    );
    let err = control_error("r2", "nope");
    assert_eq!(
        control_answer(&err),
        Some(("r2".into(), Err("nope".into())))
    );
    assert_eq!(
        control_success("r3", json!(1))["response"]["request_id"],
        "r3"
    );
    assert_eq!(
        user_message("s", "u", json!("hi"))["message"]["content"],
        "hi"
    );
}
