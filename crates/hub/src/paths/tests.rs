use std::path::PathBuf;

use crossagents_core::EgressPolicy;
use crossagents_orchestrator::files::FileError;

use super::*;

#[test]
fn config_defaults_and_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let defaults = HubConfig::load(paths.clone()).unwrap();
    assert_eq!(defaults.port, DEFAULT_PORT);
    // One build directory per worktree, and a full test build of this workspace is about
    // 10 GB, so a run at the default parallelism holds ~40 GB.
    assert_eq!(defaults.build_cache_limit, 120 << 30);
    std::fs::write(paths.config(), "[hub]\nport = 0\nbuild_cache_gb = 8\n").unwrap();
    let config = HubConfig::load(paths).unwrap();
    assert_eq!(config.port, 0);
    assert_eq!(config.build_cache_limit, 8 << 30);
}

#[test]
fn egress_overrides_come_from_the_accounts_table() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let defaults = HubConfig::load(paths.clone()).unwrap();
    assert_eq!(defaults.egress_default, None);
    assert!(defaults.egress_by_provider.is_empty());
    assert!(defaults.egress_by_account.is_empty());
    std::fs::write(
        paths.config(),
        r#"
[accounts]
egress_default = "proxy_only"

[accounts.egress_by_provider]
codebuddy = "allow_direct"

[accounts.egress_by_account]
claude-work = "allow_direct"
"#,
    )
    .unwrap();
    let config = HubConfig::load(paths).unwrap();
    assert_eq!(config.egress_default, Some(EgressPolicy::ProxyOnly));
    assert_eq!(
        config.egress_by_provider.get("codebuddy"),
        Some(&EgressPolicy::AllowDirect)
    );
    assert_eq!(
        config.egress_by_account.get("claude-work"),
        Some(&EgressPolicy::AllowDirect)
    );
}

#[test]
fn extra_mcp_servers_come_from_their_own_table() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    std::fs::write(
        paths.config(),
        r#"
[mcp.imagegen]
command = ["node", "C:/tools/imagegen/server.mjs"]
env = { IMAGEGEN_HOME = "C:/tools/imagegen" }

[mcp.broken]
env = { A = "b" }
"#,
    )
    .unwrap();
    let config = HubConfig::load(paths).unwrap();
    // The entry without a command is a mistake in the file, not a failure to start.
    assert_eq!(config.mcp_servers.len(), 1);
    let server = &config.mcp_servers[0];
    assert_eq!(server.name, "imagegen");
    assert_eq!(server.command, PathBuf::from("node"));
    assert_eq!(
        server.args,
        vec!["C:/tools/imagegen/server.mjs".to_owned()]
    );
    assert_eq!(
        server.env.get("IMAGEGEN_HOME").map(String::as_str),
        Some("C:/tools/imagegen")
    );
}

fn workspace() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src").join("a.txt"), "a").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "s").unwrap();
    (dir, root)
}

fn outside(result: Result<Confined, FileError>) -> bool {
    matches!(result, Err(FileError::Outside(_)))
}

#[test]
fn confine_keeps_paths_inside() {
    let (_dir, root) = workspace();
    let inside = confine(&root, "src/a.txt", PathSource::Agent).unwrap();
    assert_eq!(inside.rel.as_deref(), Some("src/a.txt"));
    assert_eq!(inside.source, PathSource::Agent);
    assert_eq!(
        confine(&root, "src\\..\\src\\.\\a.txt", PathSource::Agent)
            .unwrap()
            .rel
            .as_deref(),
        Some("src/a.txt")
    );
    // An absolute path inside the root, written any way, is fine.
    let abs = dunce::canonicalize(&root)
        .unwrap()
        .join("src")
        .join("a.txt");
    let abs = abs.display().to_string();
    assert!(confine(&root, &abs, PathSource::Agent).is_ok());
    assert!(confine(&root, &abs.replace('\\', "/"), PathSource::Agent).is_ok());
    #[cfg(windows)]
    assert!(confine(&root, &abs.to_uppercase(), PathSource::Agent).is_ok());
    assert!(matches!(
        confine(&root, "src/none.txt", PathSource::Agent),
        Err(FileError::NotFound(_))
    ));
    assert!(matches!(
        confine(&root, "a\0b", PathSource::Agent),
        Err(FileError::BadRequest(_))
    ));
}

#[test]
fn confine_refuses_parent_dirs() {
    let (_dir, root) = workspace();
    for input in [
        "../secret.txt",
        "..\\secret.txt",
        "src/../../secret.txt",
        "src\\..\\..\\secret.txt",
        "./../ws/../secret.txt",
        "..",
    ] {
        assert!(outside(confine(&root, input, PathSource::Agent)), "{input}");
        assert!(precheck(&root, input).is_err(), "{input}");
    }
    // Refused before the file system is asked: even a missing target is "outside".
    assert!(outside(confine(&root, "../nope", PathSource::Agent)));
    // Coming back in is fine.
    assert!(precheck(&root, "src/../src/a.txt").is_ok());
}

#[test]
fn confine_refuses_absolute_paths_elsewhere() {
    let (dir, root) = workspace();
    let secret = dir.path().join("secret.txt").display().to_string();
    assert!(outside(confine(&root, &secret, PathSource::Agent)));
    let exe = std::env::current_exe().unwrap().display().to_string();
    assert!(outside(confine(&root, &exe, PathSource::Agent)));
    #[cfg(unix)]
    assert!(outside(confine(&root, "/etc/passwd", PathSource::Agent)));
}

#[cfg(windows)]
#[test]
fn confine_refuses_other_drives_and_half_anchored_paths() {
    let (_dir, root) = workspace();
    let canonical = dunce::canonicalize(&root).unwrap();
    let drive = canonical.display().to_string()[..1].to_ascii_uppercase();
    let other = if drive == "Z" { "Y" } else { "Z" };
    for input in [
        format!("{other}:\\secret.txt"),
        format!("{other}:/secret.txt"),
        format!("\\\\?\\{other}:\\secret.txt"),
        // Drive-relative and root-relative: each has half of the anchor.
        format!("{drive}:secret.txt"),
        "\\Windows\\win.ini".to_owned(),
        "/Windows/win.ini".to_owned(),
    ] {
        assert!(precheck(&root, &input).is_err(), "{input}");
        assert!(
            outside(confine(&root, &input, PathSource::Agent)),
            "{input}"
        );
    }
    // The root's own drive, written verbatim, is judged by its canonical place.
    let verbatim = format!("\\\\?\\{}", canonical.join("src").join("a.txt").display());
    assert!(precheck(&root, &verbatim).is_ok());
}

#[cfg(windows)]
#[test]
fn confine_refuses_unc_and_device_paths_without_asking() {
    let (_dir, root) = workspace();
    // Hosts that do not exist: had the hub asked, it would wait on the network; these
    // return at once, and as "outside".
    for input in [
        "\\\\no-such-host.invalid\\share\\x.png",
        "//no-such-host.invalid/share/x.png",
        "\\\\?\\UNC\\no-such-host.invalid\\share\\x.png",
        "\\\\.\\C:\\Windows\\win.ini",
        "\\\\.\\PhysicalDrive0",
        "\\\\?\\GLOBALROOT\\Device\\HarddiskVolume1\\x",
        "//./pipe/x",
    ] {
        assert!(names_remote(input), "{input}");
        assert!(refuse_remote(&root, input).is_err(), "{input}");
        assert!(outside(confine(&root, input, PathSource::Agent)), "{input}");
    }
    for input in ["src/a.txt", "C:\\x", "\\\\?\\C:\\x", "../x", "\\x"] {
        assert!(!names_remote(input), "{input}");
        assert!(refuse_remote(&root, input).is_ok(), "{input}");
    }
}

#[cfg(not(windows))]
#[test]
fn backslashes_are_separators_and_double_slashes_are_the_root() {
    let (_dir, root) = workspace();
    assert!(!names_remote("//server/share/x"));
    assert!(confine(&root, "\\\\server\\share\\x", PathSource::Agent).is_err());
    assert!(outside(confine(&root, "..\\secret.txt", PathSource::Agent)));
}

#[test]
fn confine_refuses_links_that_lead_out() {
    let (dir, root) = workspace();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("s.txt"), "s").unwrap();
    let link = root.join("link");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&out, &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&out, &link).is_ok()
        || std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&out)
            .output()
            .is_ok_and(|o| o.status.success());
    if !made {
        eprintln!("skipped: cannot create a link or junction here");
        return;
    }
    // Lexically inside, so only the canonical check can see it.
    assert!(precheck(&root, "link/s.txt").is_ok());
    assert!(outside(confine(&root, "link/s.txt", PathSource::Agent)));
    assert!(outside(confine(&root, "link\\s.txt", PathSource::Agent)));
    assert!(outside(confine(&root, "link", PathSource::Agent)));
}

/// Several roots: inside any of them is fine; `..` or a link out of all of them is not.
#[test]
fn confine_any_takes_either_root_and_nothing_between() {
    let (dir, root) = workspace();
    let second = dir.path().join("tmp");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("b.png"), "b").unwrap();
    let roots = [root.as_path(), second.as_path()];
    assert_eq!(
        confine_any(&roots, "src/a.txt").unwrap().rel.as_deref(),
        Some("src/a.txt")
    );
    // A relative path is tried from each root in turn.
    assert_eq!(
        confine_any(&roots, "b.png").unwrap().rel.as_deref(),
        Some("b.png")
    );
    let abs = second.join("b.png").display().to_string();
    assert!(confine_any(&roots, &abs).is_ok());
    // `..` from either root to the parent of both is refused.
    for input in [
        "../secret.txt",
        "../tmp/../secret.txt",
        "src/../../secret.txt",
    ] {
        assert!(
            matches!(confine_any(&roots, input), Err(FileError::Outside(_))),
            "{input}"
        );
    }
    let secret = dir.path().join("secret.txt").display().to_string();
    assert!(matches!(
        confine_any(&roots, &secret),
        Err(FileError::Outside(_))
    ));
    #[cfg(windows)]
    assert!(matches!(
        confine_any(&roots, "\\\\no-such-host.invalid\\share\\x.png"),
        Err(FileError::Outside(_))
    ));
    // A link inside the second root that leads out is refused too.
    let link = second.join("out");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(dir.path(), &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(dir.path(), &link).is_ok()
        || std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(dir.path())
            .output()
            .is_ok_and(|o| o.status.success());
    if made {
        // Refused: the working directory has no `out` (its error comes first, as
        // before), and the second root judges the link as leading out.
        assert!(confine_any(&roots, "out/secret.txt").is_err());
        assert!(matches!(
            confine_any(&[second.as_path()], "out/secret.txt"),
            Err(FileError::Outside(_))
        ));
    } else {
        eprintln!("skipped the link case: cannot create a link or junction here");
    }
    // `.git` stays out of reach, as through `resolve_in_root`.
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/x.png"), "x").unwrap();
    assert!(confine_any(&roots, ".git/x.png").is_err());
    // Missing everywhere: the first root's error, as before.
    assert!(matches!(
        confine_any(&roots, "nowhere.png"),
        Err(FileError::NotFound(what)) if what.starts_with("nowhere.png in ")
    ));
}

/// The one exception: a file the person picked may be anywhere, and says so.
#[test]
fn a_persons_pick_may_be_outside_and_is_marked() {
    let (dir, root) = workspace();
    let secret = dir.path().join("secret.txt").display().to_string();
    let picked = confine(&root, &secret, PathSource::PickedByPerson).unwrap();
    assert_eq!(picked.source, PathSource::PickedByPerson);
    assert_eq!(picked.rel, None);
    assert_eq!(
        picked.abs,
        dunce::canonicalize(dir.path().join("secret.txt")).unwrap()
    );
    let picked = confine(&root, "../secret.txt", PathSource::PickedByPerson).unwrap();
    assert_eq!(picked.rel, None);
    // Inside, it still gets its place.
    let picked = confine(&root, "src/a.txt", PathSource::PickedByPerson).unwrap();
    assert_eq!(picked.rel.as_deref(), Some("src/a.txt"));
    // The same paths for an agent are refused.
    assert!(outside(confine(&root, &secret, PathSource::Agent)));
}

#[test]
fn write_atomic_replaces_the_file_and_leaves_no_temporary() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.json");
    write_atomic(&file, b"{\"a\":1}").unwrap();
    write_atomic(&file, b"{\"a\":2}").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\":2}");
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["hub.json".to_owned()]);
}

/// The race `hub start` hit: a reader polling `hub.json` while the hub writes it must
/// never see an empty or half-written file.
#[test]
fn a_reader_never_sees_a_half_written_hub_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hub.json");
    let big = |n: usize| format!("{{\"n\":{n},\"pad\":\"{}\"}}", "x".repeat(64 * 1024));
    write_atomic(&file, big(0).as_bytes()).unwrap();

    let reader = {
        let file = file.clone();
        std::thread::spawn(move || {
            let mut parsed = 0;
            for _ in 0..2000 {
                // A read can fail while a rename is in flight on Windows; a read that
                // succeeds must be a whole file.
                if let Ok(text) = std::fs::read_to_string(&file) {
                    serde_json::from_str::<serde_json::Value>(&text).expect("a whole hub file");
                    parsed += 1;
                }
            }
            parsed
        })
    };
    for n in 1..300 {
        write_atomic(&file, big(n).as_bytes()).unwrap();
    }
    assert!(reader.join().unwrap() > 0);
}

#[test]
fn concurrent_write_atomic_never_collides_or_leaks_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("concurrent.json");
    let handles: Vec<_> = (0..4)
        .map(|tid| {
            let file = file.clone();
            std::thread::spawn(move || {
                for iter in 0..40 {
                    let payload = format!("{{\"tid\":{tid},\"iter\":{iter}}}");
                    write_atomic(&file, payload.as_bytes()).unwrap();
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let text = std::fs::read_to_string(&file).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(parsed.get("tid").is_some());
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["concurrent.json".to_owned()]);
}
