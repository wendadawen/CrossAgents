use chrono::Utc;
use crossagents_api_types::{Agent, AgentId, AgentStatus};
use crossagents_hub::Paths;

use super::status::{Tally, brief, first_line};
use super::{explanation, log_tail};

#[test]
fn a_reason_is_one_line_and_cut_short() {
    assert_eq!(first_line("boom\nsecond line"), "boom");
    assert_eq!(first_line("  spaced  "), "spaced");
    let long = "x".repeat(200);
    let cut = first_line(&long);
    assert_eq!(cut.chars().count(), 120);
    assert!(cut.ends_with('…'));
}

#[test]
fn many_names_are_summarised() {
    assert_eq!(brief(&["a", "b", "c"]), "a, b, c");
    let many = vec!["n"; 12];
    assert_eq!(brief(&many), "n, n, n, n, n, n, n, n, n, n, and 2 more");
}

#[test]
fn archived_sessions_are_counted_apart() {
    let agents = vec![
        agent("live", AgentStatus::Running, false),
        agent("asleep", AgentStatus::Stopped, false),
        agent("put away", AgentStatus::Stopped, true),
    ];
    let tally = Tally::of(&agents);
    assert_eq!(tally.total, 3);
    assert_eq!(tally.archived, 1);
    // The archived one is stopped too, but is not counted as a state.
    assert_eq!(tally.running, 1);
    assert_eq!(tally.stopped, 1);
}

/// a hub that cannot start says why, in the message the GUI shows.
#[test]
fn a_failed_start_takes_its_reason_from_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    std::fs::create_dir_all(paths.logs()).unwrap();
    let log = paths.logs().join("hub.log.2026-10-29");
    std::fs::write(
        &log,
        "2026-10-29T09:00:00Z  INFO crossagents_hub: older line\n\
         2026-10-29T09:00:01Z ERROR crossagents_cli::cmd::hub: hub could not start: the \
         database comes from a newer CrossAgents (it has migration 11, this build knows up \
         to 10); upgrade CrossAgents to open it\n",
    )
    .unwrap();

    // Only what was written after the mark counts: an older reason is not this attempt's.
    let before = log_tail(&paths).unwrap();
    assert!(explanation(&paths, Some(&before)).contains("see"));
    assert!(!explanation(&paths, Some(&before)).contains("migration"));

    std::fs::write(
        &log,
        format!(
            "{}\n2026-10-29T09:00:02Z ERROR crossagents_cli::cmd::hub: hub could not start: \
             the database comes from a newer CrossAgents (it has migration 11, this build \
             knows up to 10); upgrade CrossAgents to open it\n",
            std::fs::read_to_string(&log).unwrap()
        ),
    )
    .unwrap();
    let reason = explanation(&paths, Some(&before));
    assert!(
        reason.contains("comes from a newer CrossAgents"),
        "{reason}"
    );
    assert!(!reason.contains("older line"), "{reason}");
    assert!(reason.contains("logs"), "{reason}");
    // The module name is dropped: only the reason is worth showing.
    assert!(!reason.contains("crossagents_cli::cmd::hub"), "{reason}");
}

fn agent(name: &str, status: AgentStatus, archived: bool) -> Agent {
    Agent {
        id: AgentId::new(),
        name: name.to_owned(),
        name_source: Default::default(),
        plugin: "claude".into(),
        driver: None,
        model: None,
        home: std::path::PathBuf::new(),
        cwd: std::path::PathBuf::from("."),
        config: serde_json::Value::Null,
        status,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        topic: None,
        archived_at: archived.then(Utc::now),
    }
}
