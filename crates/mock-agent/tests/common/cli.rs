//! End-to-end CLI subprocess and background Hub fixture shared across CLI scenarios.
use assert_cmd::Command;

pub struct Home(pub tempfile::TempDir);

impl Home {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // TOML literal strings ('...') keep Windows backslashes as they are.
        let config = format!(
            "[hub]\nport = 0\n\n[plugins.mock]\ncommand = ['{}']\n",
            super::MOCK_AGENT
        );
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
        Self(dir)
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::cargo_bin("crossagents").expect("build the workspace first");
        cmd.env("CROSSAGENTS_HOME", self.0.path()).args(args);
        cmd
    }

    pub fn stdout(&self, args: &[&str]) -> String {
        let out = self
            .cmd(args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out).unwrap()
    }
    pub fn add_agent(&self, name: &str, model: &str, cwd: &str) -> String {
        let mut args = vec![
            "agent", "add", name, "--plugin", "mock", "--model", model, "--cwd", cwd, "--json",
        ];
        if name == "boss" || name == "coder" {
            args.push("--team");
        }
        let out = self.stdout(&args);
        let agent: serde_json::Value = serde_json::from_str(&out).unwrap();
        agent["id"].as_str().unwrap().to_owned()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.cmd(&["hub", "stop"]).output();
    }
}

/// Polls the real CLI's run detail using the same deadline and cadence for run and task checks.
fn wait_detail(
    home: &Home,
    id: &str,
    status: &str,
    observed: impl Fn(&serde_json::Value) -> &serde_json::Value,
    kind: &str,
) -> serde_json::Value {
    let deadline = std::time::Instant::now() + super::wait_limit();
    loop {
        let detail: serde_json::Value =
            serde_json::from_str(&home.stdout(&["run", "show", id, "--json"])).unwrap();
        if observed(&detail).as_str() == Some(status) {
            return detail;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{kind} never reached {status}: {detail:#}"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

pub fn wait_task(home: &Home, id: &str, status: &str) {
    wait_detail(
        home,
        id,
        status,
        |detail| &detail["tasks"][0]["status"],
        "task",
    );
}

pub fn wait_run(home: &Home, id: &str, status: &str) -> serde_json::Value {
    wait_detail(home, id, status, |detail| &detail["run"]["status"], "run")
}
