use std::time::{Duration, Instant};

use super::UpdateState;
use super::idle::{
    CHECK_BACKOFF_MAX, CHECK_EVERY, COUNTDOWN, Countdown, IDLE_AWAY, IDLE_FOCUSED, Moment,
    countdown_step, next_check_delay, should_auto_install,
};
use super::mirror::{
    MirrorConfig, MirrorMode, build_download_urls, mirror_config_view, normalize_mirror_prefix,
};

fn away() -> Moment {
    Moment {
        enabled: true,
        ready: true,
        hold: false,
        snoozed: false,
        focused: false,
        idle: IDLE_AWAY,
        away: IDLE_AWAY,
    }
}

#[test]
fn installs_once_the_person_has_been_away() {
    assert!(should_auto_install(&away()));
    assert!(should_auto_install(&Moment {
        focused: true,
        idle: IDLE_FOCUSED,
        away: Duration::ZERO,
        ..away()
    }));
}

#[test]
fn waits_while_the_person_is_here() {
    // Typing a minute ago, window in front.
    assert!(!should_auto_install(&Moment {
        focused: true,
        idle: Duration::from_secs(60),
        away: Duration::ZERO,
        ..away()
    }));
    // In front and quiet, but not for long enough yet.
    assert!(!should_auto_install(&Moment {
        focused: true,
        idle: IDLE_FOCUSED - Duration::from_secs(1),
        away: Duration::ZERO,
        ..away()
    }));
    // Just switched to another app after typing.
    assert!(!should_auto_install(&Moment {
        away: Duration::from_secs(10),
        ..away()
    }));
    // Out of focus, but input arrived recently (e.g. scrolling over it).
    assert!(!should_auto_install(&Moment {
        idle: Duration::from_secs(30),
        ..away()
    }));
}

#[test]
fn never_without_the_switch_an_update_or_while_something_would_be_lost() {
    assert!(!should_auto_install(&Moment {
        enabled: false,
        ..away()
    }));
    assert!(!should_auto_install(&Moment {
        ready: false,
        ..away()
    }));
    assert!(!should_auto_install(&Moment {
        hold: true,
        ..away()
    }));
    assert!(!should_auto_install(&Moment {
        snoozed: true,
        ..away()
    }));
}

#[test]
fn countdown_installs_unless_the_person_comes_back() {
    let start = Instant::now();
    assert_eq!(
        countdown_step(start, start, None, false, true),
        Countdown::Wait(10)
    );
    assert_eq!(
        countdown_step(
            start,
            start + Duration::from_millis(9_200),
            None,
            false,
            true
        ),
        Countdown::Wait(1)
    );
    assert_eq!(
        countdown_step(
            start,
            start + COUNTDOWN,
            Some(start - Duration::from_secs(1)),
            false,
            true
        ),
        Countdown::Install
    );
    let touched = Some(start + Duration::from_secs(3));
    assert_eq!(
        countdown_step(start, start + Duration::from_secs(4), touched, false, true),
        Countdown::Cancel
    );
    assert_eq!(
        countdown_step(start, start, None, true, true),
        Countdown::Cancel
    );
    assert_eq!(
        countdown_step(start, start, None, false, false),
        Countdown::Cancel
    );
}

#[test]
fn checks_every_twenty_minutes_and_back_off_on_failures() {
    assert_eq!(next_check_delay(0), CHECK_EVERY);
    assert_eq!(next_check_delay(1), CHECK_EVERY * 2);
    assert_eq!(next_check_delay(2), CHECK_EVERY * 4);
    assert_eq!(next_check_delay(4), CHECK_BACKOFF_MAX);
    assert_eq!(next_check_delay(u32::MAX), CHECK_BACKOFF_MAX);
}

#[test]
fn auto_install_defaults_on_and_survives_older_config_files() {
    assert!(MirrorConfig::default().auto_install);
    let old: MirrorConfig = serde_json::from_str(r#"{"mode":"direct","custom_url":""}"#).unwrap();
    assert!(old.auto_install);
    let off: MirrorConfig = serde_json::from_str(r#"{"auto_install":false}"#).unwrap();
    assert!(!off.auto_install);
}

#[test]
fn build_download_urls_prioritizes_direct_when_direct_won_check() {
    let original = reqwest::Url::parse(
        "https://github.com/wendadawen/CrossAgents/releases/download/v0.6.3/CrossAgents.dmg",
    )
    .unwrap();

    let auto_cfg = MirrorConfig {
        mode: MirrorMode::Auto,
        custom_url: String::new(),
        auto_install: true,
    };
    let auto_direct_won = build_download_urls(None, &auto_cfg, &original);
    assert_eq!(auto_direct_won.first(), Some(&original));

    let custom_cfg = MirrorConfig {
        mode: MirrorMode::Custom,
        custom_url: "https://mirror.example.com/".into(),
        auto_install: true,
    };
    let custom_direct_won = build_download_urls(None, &custom_cfg, &original);
    assert_eq!(custom_direct_won.first(), Some(&original));

    let mirror_won = build_download_urls(Some("https://gh-proxy.org/"), &auto_cfg, &original);
    assert_eq!(
        mirror_won.first().map(reqwest::Url::as_str),
        Some("https://gh-proxy.org/https://github.com/wendadawen/CrossAgents/releases/download/v0.6.3/CrossAgents.dmg")
    );
    assert_eq!(mirror_won.last(), Some(&original));
}

#[test]
fn normalize_mirror_prefix_rejects_userinfo_query_and_fragment() {
    assert_eq!(
        normalize_mirror_prefix(" https://mirror.example.com/prefix/ ").as_deref(),
        Some("https://mirror.example.com/prefix/")
    );
    assert_eq!(
        normalize_mirror_prefix("https://mirror.example.com").as_deref(),
        Some("https://mirror.example.com/")
    );
    for invalid in [
        "",
        "http://mirror.example.com/",
        "https://user@mirror.example.com/",
        "https://user:pass@mirror.example.com/",
        "https://@mirror.example.com/",
        "https://mirror.example.com/?token=1",
        "https://mirror.example.com/?",
        "https://mirror.example.com/#frag",
        "https://mirror.example.com/#",
    ] {
        assert_eq!(
            normalize_mirror_prefix(invalid),
            None,
            "expected mirror prefix {invalid:?} to be rejected"
        );
    }
}

#[test]
fn update_state_and_mirror_view_preserve_wire_shapes() {
    let ready = UpdateState::Ready {
        current: "0.6.4".into(),
        version: "0.6.5".into(),
        permission_needed: None,
        auto_install: Some(true),
        restart_in: Some(9),
    };
    assert_eq!(
        serde_json::to_value(&ready).unwrap(),
        serde_json::json!({
            "state": "ready",
            "current": "0.6.4",
            "version": "0.6.5",
            "auto_install": true,
            "restart_in": 9,
        })
    );

    let view = mirror_config_view(&MirrorConfig::default());
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["mode"], "auto");
    assert_eq!(json["customUrl"], "");
    assert!(json["builtinMirrors"].is_array());
}

#[test]
fn mirror_mode_rejects_unknown_variants_instead_of_coercing_to_auto() {
    assert_eq!(serde_json::from_str::<MirrorMode>(r#""auto""#).unwrap(), MirrorMode::Auto);
    assert_eq!(serde_json::from_str::<MirrorMode>(r#""direct""#).unwrap(), MirrorMode::Direct);
    assert_eq!(serde_json::from_str::<MirrorMode>(r#""custom""#).unwrap(), MirrorMode::Custom);
    assert!(serde_json::from_str::<MirrorMode>(r#""bogus""#).is_err());
    assert!(serde_json::from_str::<MirrorMode>(r#""""#).is_err());
}
