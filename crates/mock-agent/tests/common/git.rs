//! Git fixtures use the real executable and preserve command diagnostics.

use std::path::Path;
use std::process::{Command, Output};

pub fn output(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

pub fn with_identity(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

pub fn checked(output: Output, args: &[&str]) -> String {
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub fn text(dir: &Path, args: &[&str]) -> String {
    checked(output(dir, args), args)
}

/// Commands can deliberately be unsuccessful, e.g. probing a Git conflict or missing value.
pub fn text_allow_error(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&output(dir, args).stdout)
        .trim()
        .to_owned()
}

pub fn text_with_identity(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&with_identity(dir, args).stdout)
        .trim()
        .to_owned()
}

pub fn checked_with_identity(dir: &Path, args: &[&str]) {
    checked(with_identity(dir, args), args);
}

/// Waits for a restored lead's checkout to be made again and to hold `file`: restoring
/// publishes the agent, and the checkout is built from that event.
pub async fn until_back(repo: &Path, dir: &Path, file: &str) {
    let deadline = tokio::time::Instant::now() + super::wait_limit();
    loop {
        if dir.join(file).exists() {
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!(
                "{} never came back under {} (repo {})",
                file,
                dir.display(),
                repo.display()
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}
