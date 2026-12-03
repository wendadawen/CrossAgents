//! A child for `tests/exec_tree.rs` and `tests/exec_kill_regression.rs`
//!
//! ```text
//! exec_tree_helper <milliseconds> [--ready]
//! exec_tree_helper --detach <milliseconds> <data>        (Unix)
//! exec_tree_helper --detached-writer <milliseconds> <data>   (Unix)
//! ```
//!
//! As the root, checks the inherited executor context, starts a grandchild, and exits.
//! `--ready` prints a line before starting the grandchild.
//! `--detach` starts a grandchild outside the supervised process group on Unix.

use std::process::Command;

use crossagents_core::exec::HELD_ENV;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        Some("--check-context") => {
            use crossagents_core::exec::{Access, Resource, inherited_holds};
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let access = if arguments[3] == "shared" {
                Access::Shared
            } else {
                Access::Exclusive
            };
            let resources = [Resource::new("nested", &arguments[2], access)];
            let value = std::env::var(HELD_ENV).unwrap();
            if let Some(marker) = arguments.get(5) {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !std::path::Path::new(marker).exists() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "the test never published its marker"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            // Wait for the outer executor to publish its tree after spawning us.
            let checked = runtime.block_on(async {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    let result =
                        inherited_holds(std::path::Path::new(&arguments[1]), &value, &resources);
                    if arguments[4] == "absent"
                        || !matches!(result, Ok(None))
                        || std::time::Instant::now() >= deadline
                    {
                        break result;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            });
            match checked {
                Ok(None) if arguments[4] == "absent" => {}
                Ok(Some(_)) => assert_eq!(arguments[4], "covered"),
                Err(e) => assert!(e.to_string().contains(&arguments[4]), "{e}"),
                Ok(None) => panic!("the context was not recognized"),
            }
            return;
        }
        Some("--sleep") => {
            let millis = arguments
                .get(1)
                .and_then(|argument| argument.parse().ok())
                .unwrap_or(0);
            std::thread::sleep(std::time::Duration::from_millis(millis));
            return;
        }
        Some("--detach") => {
            #[cfg(unix)]
            {
                unix::detach(
                    millis(&arguments, 1),
                    arguments.get(2).map(String::as_str).unwrap_or(""),
                );
                return;
            }
            #[cfg(not(unix))]
            {
                eprintln!("--detach is Unix only");
                std::process::exit(2);
            }
        }
        Some("--detached-writer") => {
            #[cfg(unix)]
            {
                unix::detached_writer(
                    millis(&arguments, 1),
                    arguments.get(2).map(String::as_str).unwrap_or(""),
                );
                return;
            }
            #[cfg(not(unix))]
            {
                eprintln!("--detached-writer is Unix only");
                std::process::exit(2);
            }
        }
        _ => {}
    }
    let millis: u64 = arguments
        .first()
        .and_then(|argument| argument.parse().ok())
        .unwrap_or(0);

    assert_context();
    if arguments.iter().any(|argument| argument == "--ready") {
        println!("context received");
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }

    // The grandchild stays in the same job (Windows) or process group (Unix) and keeps the
    // tree alive after this process is gone.
    let exe = std::env::current_exe().expect("the helper's own path");
    let _ = Command::new(exe)
        .arg("--sleep")
        .arg(millis.to_string())
        .spawn();
}

fn assert_context() {
    let value = std::env::var(HELD_ENV).expect("execution context");
    assert!(crossagents_core::exec::Inherited::parse(&value).is_some());
}

#[cfg(unix)]
fn millis(arguments: &[String], at: usize) -> u64 {
    arguments
        .get(at)
        .and_then(|argument| argument.parse().ok())
        .unwrap_or(0)
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// Starts a `--detached-writer` in a session of its own and exits. That writer is outside the process group the executor watches.
    pub fn detach(millis: u64, data: &str) {
        super::assert_context();
        println!("context received");
        let _ = std::io::stdout().flush();

        let exe = std::env::current_exe().expect("the helper's own path");
        let mut command = Command::new(exe);
        command
            .arg("--detached-writer")
            .arg(millis.to_string())
            .arg(data);
        // SAFETY: `setsid` in the child between fork and exec only leaves the group the
        // executor's tree is made of.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let _ = command.spawn();
    }

    /// Appends a line to `data` until `millis` have passed.
    pub fn detached_writer(millis: u64, data: &str) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(data)
            .expect("open the data file");
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(millis) {
            let _ = writeln!(file, "{}", start.elapsed().as_micros());
            let _ = file.flush();
        }
    }
}
