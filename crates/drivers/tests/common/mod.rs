//! Direct driver integration tests use the real protocol fixture binary.

use std::sync::OnceLock;
use std::time::Duration;

/// Cargo builds the fixture before the independent driver test suite in CI.
/// An absent fixture is a hard failure, including on local invocations.
pub fn mock_agent() -> String {
    fixture_bin("crossagents-mock-agent", "crossagents-mock-agent")
}

#[allow(dead_code)] // Only host protocol tests need the runtime-host executable.
pub fn crossagents_bin() -> String {
    fixture_bin("crossagents", "crossagents-cli")
}

fn fixture_bin(binary: &str, package: &str) -> String {
    let executable = std::env::current_exe().expect("locate integration test executable");
    let path = executable
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("{binary}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "missing {}; run cargo build -p {package} --locked first",
        path.display()
    );
    path.into_os_string()
        .into_string()
        .expect("UTF-8 fixture path")
}

/// How long a test waits for something that does come (an event, a status, a process).
///
/// Generous by default (90 s) so that a loaded machine is not a failure; set
/// `CROSSAGENTS_TEST_WAIT_SECS` to change it.
pub fn wait_limit() -> Duration {
    static SECS: OnceLock<u64> = OnceLock::new();
    Duration::from_secs(*SECS.get_or_init(|| {
        std::env::var("CROSSAGENTS_TEST_WAIT_SECS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|&s| s > 0)
            .unwrap_or(90)
    }))
}

#[allow(dead_code)] // ACP does not report its process ID.
pub fn pid_in(output: &str) -> String {
    output
        .split("pid=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no pid in {output}"))
        .to_owned()
}
