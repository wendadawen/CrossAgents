use std::path::Path;
use std::time::Duration;

use super::*;

#[test]
fn identity_of_a_missing_path_keeps_its_parent() {
    let dir = std::env::temp_dir().join("crossagents-identity-missing");
    std::fs::create_dir_all(&dir).expect("create the directory");
    let deep = dir.join("build").join("cargo");
    let identity = identity(&deep);
    assert!(identity.is_absolute());
    assert!(
        identity.ends_with(Path::new("build").join("cargo")),
        "{}",
        identity.display()
    );
}

#[test]
fn identity_ignores_dots_and_separators() {
    let dir = std::env::temp_dir().join("crossagents-identity-dots");
    std::fs::create_dir_all(&dir).expect("create the directory");
    let plain = identity(&dir);
    let dotted = identity(&dir.join(".").join("build").join(".."));
    assert_eq!(plain, dotted);
}

#[test]
fn lock_names_are_32_hex_digits() {
    let name = lock_name(Path::new("/tmp/whatever"));
    assert_eq!(name.len(), 32);
    assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn durations_read_like_a_person_wrote_them() {
    assert_eq!(human(Duration::from_secs(12)), "12s");
    assert_eq!(human(Duration::from_secs(252)), "4m 12s");
    assert_eq!(human(Duration::from_secs(3780)), "1h 03m");
}
