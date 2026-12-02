use std::path::Path;
use std::sync::Arc;

use crossagents_core::{Agent, CheckResult, CoreError, TaskId, TaskReport};

use crate::engine::Orchestrator;

use super::{checks_ok, clip, inside, merge_recheck};

impl Orchestrator {
    pub(crate) async fn complete(
        self: &Arc<Self>,
        caller: &Agent,
        id: TaskId,
        summary: String,
    ) -> Result<(), CoreError> {
        self.complete_with_result(caller, id, summary, None, Vec::new())
            .await
    }
}

fn check(command: &str, passed: bool) -> CheckResult {
    CheckResult {
        command: command.into(),
        exit_code: Some(if passed { 0 } else { 1 }),
        passed,
        output: String::new(),
    }
}

#[test]
fn checks_ok_tells_a_failed_verification_from_none() {
    let mut report = TaskReport::default();
    // Nothing ran: nothing to claim either way.
    assert_eq!(checks_ok(&report), None);
    report.checks = vec![check("a", true), check("b", true)];
    assert_eq!(checks_ok(&report), Some(true));
    report.checks[1].passed = false;
    assert_eq!(checks_ok(&report), Some(false));
}

#[test]
fn a_recheck_keeps_the_results_it_did_not_run() {
    let acceptance: Vec<String> = ["a", "b", "c"].iter().map(|s| (*s).to_owned()).collect();
    let previous = vec![check("a", true), check("b", false), check("c", false)];
    // b was rerun and passed; the rerun stopped before reaching c.
    let rerun = vec![check("b", true)];
    let merged = merge_recheck(&acceptance, &previous, &rerun);
    assert_eq!(
        merged
            .iter()
            .map(|c| (c.command.as_str(), c.passed))
            .collect::<Vec<_>>(),
        [("a", true), ("b", true), ("c", false)]
    );
}

#[test]
fn paths_stay_inside() {
    let root = Path::new("/w");
    assert!(inside(root, "src/a.rs").is_ok());
    assert!(inside(root, "../x").is_err());
    assert!(inside(root, "/etc/passwd").is_err());
    assert_eq!(clip("abcdef".into(), 3).lines().next(), Some("abc"));
}
