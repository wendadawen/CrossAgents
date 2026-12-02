use super::FileState;
use super::read::{is_absolute, parse_status, parse_track};

#[test]
fn a_track_field_reads_ahead_and_behind() {
    assert_eq!(parse_track(""), (0, 0));
    assert_eq!(parse_track(" "), (0, 0));
    assert_eq!(parse_track("[ahead 1]"), (1, 0));
    assert_eq!(parse_track("[behind 2]"), (0, 2));
    assert_eq!(parse_track("[ahead 3, behind 4]"), (3, 4));
    assert_eq!(parse_track("[gone]"), (0, 0));
}

#[test]
fn porcelain_v2_records_are_parsed() {
    let output = concat!(
        "# branch.oid 1111111111111111111111111111111111111111\0",
        "# branch.head main\0",
        "# branch.upstream origin/main\0",
        "# branch.ab +2 -3\0",
        "1 .M N... 100644 100644 100644 aaa bbb src/a.txt\0",
        "2 R. N... 100644 100644 100644 aaa bbb R100 src/b.txt\0src/old.txt\0",
        "u UU N... 100644 100644 100644 100644 aaa bbb ccc src/c.txt\0",
        "? new file.txt\0",
        "! ignored.txt\0",
    );
    let status = parse_status(output);
    assert_eq!(
        status.head.as_deref(),
        Some("1111111111111111111111111111111111111111")
    );
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.upstream.as_deref(), Some("origin/main"));
    assert_eq!((status.ahead, status.behind), (2, 3));
    assert_eq!(status.entries.len(), 4);

    let modified = &status.entries[0];
    assert_eq!(modified.path, "src/a.txt");
    assert_eq!(modified.index, FileState::Unchanged);
    assert_eq!(modified.worktree, FileState::Modified);

    let renamed = &status.entries[1];
    assert_eq!(renamed.path, "src/b.txt");
    assert_eq!(renamed.orig_path.as_deref(), Some("src/old.txt"));
    assert_eq!(renamed.index, FileState::Renamed);
    assert_eq!(renamed.worktree, FileState::Unchanged);

    let conflicted = &status.entries[2];
    assert!(conflicted.conflicted);
    assert_eq!(conflicted.index, FileState::Unmerged);

    let untracked = &status.entries[3];
    assert_eq!(untracked.path, "new file.txt");
    assert!(untracked.untracked);
}

#[test]
fn an_empty_or_header_only_status_is_clean() {
    let status = parse_status("");
    assert!(status.entries.is_empty() && status.head.is_none());
    let status = parse_status("# branch.oid (initial)\0# branch.head main\0");
    assert!(status.head.is_none() && status.branch.as_deref() == Some("main"));
}

#[test]
fn only_absolute_paths_are_project_paths() {
    assert!(is_absolute("/tmp/repo"));
    assert!(!is_absolute("repo"));
    assert!(!is_absolute("./repo"));
    if cfg!(windows) {
        assert!(is_absolute("C:/repo"));
        assert!(!is_absolute("1:/repo"));
    }
}
