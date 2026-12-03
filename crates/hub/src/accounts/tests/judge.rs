use chrono::Utc;
use crossagents_core::{Credits, LimitGroup, RateWindow};

use crate::accounts::Health;
use crate::accounts::judge::{ModelJudgeInput, judge, judge_for_model, judge_for_model_with_top};

fn window(name: &str, used: f64) -> RateWindow {
    RateWindow {
        name: name.into(),
        used_percent: used,
        window_seconds: None,
        resets_at: None,
        remaining: None,
        total: None,
    }
}

fn cursor_group(id: &str, name: Option<&str>, used: f64) -> LimitGroup {
    LimitGroup {
        id: id.into(),
        name: name.map(str::to_owned),
        model: None,
        windows: vec![window("primary", used)],
        reached: used >= 100.0,
    }
}

#[test]
fn cursor_api_pool_full_leaves_other_models_usable() {
    let windows = [window("primary", 71.0)];
    let groups = [
        cursor_group("all", None, 71.0),
        cursor_group("auto", Some("Auto"), 65.0),
        cursor_group("api", Some("API"), 100.0),
        cursor_group("pooled", Some("团队共享池"), 94.0),
    ];
    let health = |model| {
        judge_for_model_with_top(ModelJudgeInput {
            windows: &windows,
            groups: &groups,
            model: Some(model),
            reached: None,
            credits: None,
            top_group: Some("all"),
            refusal: None,
            provider: "cursor",
        })
    };
    assert!(!matches!(
        health("grok-4.7-xhigh-fast"),
        Health::Exhausted(_)
    ));
    assert!(!matches!(health("auto"), Health::Exhausted(_)));
}

#[test]
fn cursor_all_pool_full_blocks_the_account() {
    let windows = [window("primary", 100.0)];
    let groups = [
        cursor_group("all", None, 100.0),
        cursor_group("api", Some("API"), 20.0),
    ];
    let health = judge_for_model_with_top(ModelJudgeInput {
        windows: &windows,
        groups: &groups,
        model: Some("grok-4.7-xhigh-fast"),
        reached: Some("limit reached"),
        credits: None,
        top_group: Some("all"),
        refusal: None,
        provider: "cursor",
    });
    assert!(matches!(health, Health::Exhausted(why) if why.contains("limit group all")));
}

#[test]
fn cursor_auto_pool_full_only_blocks_auto() {
    let windows = [window("primary", 50.0)];
    let groups = [
        cursor_group("all", None, 50.0),
        cursor_group("auto", Some("Auto"), 100.0),
    ];
    let health = |model| {
        judge_for_model_with_top(ModelJudgeInput {
            windows: &windows,
            groups: &groups,
            model: Some(model),
            reached: None,
            credits: None,
            top_group: Some("all"),
            refusal: None,
            provider: "cursor",
        })
    };
    assert!(matches!(health("auto"), Health::Exhausted(why) if why.contains("limit group auto (Auto)")));
    assert!(!matches!(
        health("grok-4.7-xhigh-fast"),
        Health::Exhausted(_)
    ));
}

#[test]
fn expired_window_is_not_exhausted() {
    let mut old = window("primary", 100.0);
    old.resets_at = Some(Utc::now() - chrono::Duration::seconds(1));
    assert_eq!(judge(&[old], None, None), Health::Ok);
}

#[test]
fn model_groups_only_affect_the_matching_model() {
    let group = LimitGroup {
        id: "luna-limit".into(),
        name: None,
        model: Some("luna".into()),
        windows: vec![window("primary", 100.0)],
        reached: false,
    };
    let groups = [group];
    assert_eq!(
        judge_for_model(
            &[window("primary", 0.0)],
            &groups,
            Some("other"),
            None,
            None
        ),
        Health::Ok
    );
    assert!(
        matches!(judge_for_model(&[window("primary", 0.0)], &groups, Some("luna"), None, None), Health::Exhausted(reason) if reason.contains("luna-limit"))
    );
}

#[test]
fn scoped_limits_do_not_block_unrelated_explicit_models() {
    for scope in ["fable", "opus", "sonnet", "haiku"] {
        for scoped_model in [None, Some(scope)] {
            let group = LimitGroup {
                id: scope.into(),
                name: Some(scope.into()),
                model: scoped_model.map(str::to_owned),
                windows: vec![window("primary", 100.0)],
                reached: true,
            };
            for model in ["hy3", "gpt-6"] {
                assert_eq!(
                    judge_for_model_with_top(ModelJudgeInput {
                        windows: &[],
                        groups: std::slice::from_ref(&group),
                        model: Some(model),
                        reached: None,
                        credits: None,
                        top_group: None,
                        refusal: None,
                        provider: "claude",
                    }),
                    Health::Ok,
                    "{scope} must not block {model}"
                );
            }
            assert!(
                matches!(
                    judge_for_model_with_top(ModelJudgeInput {
                        windows: &[],
                        groups: std::slice::from_ref(&group),
                        model: Some(&format!("claude-{scope}-4")),
                        reached: None,
                        credits: None,
                        top_group: None,
                        refusal: None,
                        provider: "claude",
                    }),
                    Health::Exhausted(_)
                ),
                "matching family must remain exhausted for {scope}"
            );
            assert!(
                matches!(
                    judge_for_model_with_top(ModelJudgeInput {
                        windows: &[],
                        groups: &[group],
                        model: None,
                        reached: None,
                        credits: None,
                        top_group: None,
                        refusal: None,
                        provider: "claude",
                    }),
                    Health::Exhausted(_)
                ),
                "unresolved default must remain conservative for {scope}"
            );
        }
    }
}

#[test]
fn universal_and_family_limits_are_not_lost() {
    let group = |id: &str, model: Option<&str>| LimitGroup {
        id: id.into(),
        name: Some(id.into()),
        model: model.map(str::to_owned),
        windows: vec![window("primary", 100.0)],
        reached: false,
    };
    for (g, model) in [
        (group("codex", None), Some("gpt-6")),
        (group("sonnet", Some("sonnet")), Some("claude-sonnet-4-5")),
        (group("fable", None), Some("fable")),
        (group("luna", Some("luna")), None),
    ] {
        assert!(matches!(
            judge_for_model(&[], &[g], model, None, None),
            Health::Exhausted(_)
        ));
    }
}

#[test]
fn group_reached_and_expired_reached() {
    let g = LimitGroup {
        id: "codex".into(),
        name: Some("Codex".into()),
        model: None,
        windows: vec![window("primary", 4.0)],
        reached: true,
    };
    assert!(
        matches!(judge_for_model(&[], &[g], Some("x"), None, None), Health::Exhausted(reason) if reason.contains("codex") && reason.contains("Codex"))
    );
    let mut expired = window("primary", 100.0);
    expired.resets_at = Some(Utc::now() - chrono::Duration::seconds(1));
    assert_eq!(judge(&[expired], Some("rate_limited"), None), Health::Ok);
}

#[test]
fn scoped_groups_and_top_level_ownership() {
    let make = |id: &str, model: Option<&str>, used: f64, reached: bool| LimitGroup {
        id: id.into(),
        name: Some(format!("{id} plan")),
        model: model.map(str::to_owned),
        windows: vec![window("primary", used)],
        reached,
    };
    let groups = [
        make("luna", Some("gpt-6-luna"), 100.0, true),
        make("other", Some("gpt-6"), 0.0, false),
    ];
    let top = &groups[0].windows;
    assert_eq!(
        judge_for_model_with_top(ModelJudgeInput {
            windows: top,
            groups: &groups,
            model: Some("gpt-6"),
            reached: Some("rate_limited"),
            credits: None,
            top_group: Some("luna"),
            refusal: None,
            provider: "codex",
        }),
        Health::Ok
    );
    assert!(
        matches!(judge_for_model_with_top(ModelJudgeInput {
            windows: top,
            groups: &groups,
            model: Some("gpt-6-luna"),
            reached: Some("rate_limited"),
            credits: None,
            top_group: Some("luna"),
            refusal: None,
            provider: "codex",
        }), Health::Exhausted(reason) if reason.contains("luna") && reason.contains("luna plan"))
    );
    assert!(matches!(
        judge_for_model_with_top(ModelJudgeInput {
            windows: top,
            groups: &groups,
            model: Some("gpt-6"),
            reached: Some("rate_limited"),
            credits: None,
            top_group: Some("luna"),
            refusal: Some("refused"),
            provider: "codex",
        }),
        Health::Exhausted(_)
    ));
    let provider = "claude";
    let group = make("fable", None, 100.0, true);
    assert!(matches!(
        judge_for_model_with_top(ModelJudgeInput {
            windows: &[],
            groups: std::slice::from_ref(&group),
            model: Some("claude-fable-4"),
            reached: None,
            credits: None,
            top_group: None,
            refusal: None,
            provider,
        }),
        Health::Exhausted(_)
    ));
    assert_eq!(
        judge_for_model_with_top(ModelJudgeInput {
            windows: &[],
            groups: &[group],
            model: Some("claude-sonnet-4"),
            reached: None,
            credits: None,
            top_group: None,
            refusal: None,
            provider,
        }),
        Health::Ok
    );
}

#[test]
fn reached_lives_until_all_known_windows_reset() {
    let mut old = window("primary", 100.0);
    old.resets_at = Some(Utc::now() - chrono::Duration::seconds(1));
    let mut group = LimitGroup {
        id: "codex".into(),
        name: Some("Codex".into()),
        model: None,
        windows: vec![old.clone()],
        reached: true,
    };
    assert_eq!(
        judge_for_model(&[], &[group.clone()], Some("gpt"), None, None),
        Health::Ok
    );
    group.windows.push(window("secondary", 1.0));
    group.id = "all".into();
    assert_eq!(
        judge_for_model_with_top(ModelJudgeInput {
            windows: &[],
            groups: &[group.clone()],
            model: Some("gpt"),
            reached: None,
            credits: None,
            top_group: None,
            refusal: None,
            provider: "claude",
        }),
        Health::Ok
    );
    assert!(matches!(
        judge_for_model(&[], &[group.clone()], Some("gpt"), None, None),
        Health::Exhausted(_)
    ));
    group.windows[1].used_percent = 100.0;
    assert!(matches!(
        judge_for_model(&[], &[group], Some("gpt"), None, None),
        Health::Exhausted(_)
    ));
    assert!(matches!(
        judge(&[window("primary", 100.0)], Some("reached"), None),
        Health::Exhausted(_)
    ));
}

#[test]
fn judges_windows_limits_and_credits() {
    assert_eq!(judge(&[window("5h", 40.0)], None, None), Health::Ok);
    assert!(
        matches!(judge(&[window("5h", 40.0), window("weekly", 93.0)], None, None), Health::Low(why) if why.contains("weekly"))
    );
    assert!(matches!(
        judge(&[window("5h", 100.0)], None, None),
        Health::Exhausted(_)
    ));
    assert!(matches!(
        judge(&[], Some("rate_limited"), None),
        Health::Exhausted(_)
    ));
    let empty = Credits {
        has_credits: false,
        unlimited: false,
        balance: Some("0".into()),
    };
    assert!(matches!(
        judge(&[], None, Some(&empty)),
        Health::Exhausted(_)
    ));
    let unlimited = Credits {
        unlimited: true,
        ..empty
    };
    assert_eq!(judge(&[], None, Some(&unlimited)), Health::Ok);
}
