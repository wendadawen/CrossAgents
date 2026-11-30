use crossagents_hub::data_format::{DATA_FORMAT, ensure_at};

async fn nothing_to_stop() {}

fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join(".crossagents");
    std::fs::create_dir_all(&home).unwrap();
    (dir, home)
}

#[tokio::test]
async fn old_data_without_a_mark_moves_aside_and_the_kept_files_stay() {
    let (dir, home) = setup();
    for file in ["state.db", "token", "accounts/x/login", "runtimes/a.json"] {
        let path = home.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, file).unwrap();
    }
    for file in ["bin/crossagents", "hub.lock", "config.toml", "network.json", "egress-proxies.json"] {
        let path = home.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, file).unwrap();
    }
    let moved = ensure_at(&home, "20261130-120000".into(), nothing_to_stop)
        .await
        .unwrap()
        .expect("old data is moved");
    let backup = dir.path().join(".crossagents-backup-20261130-120000");
    assert_eq!(moved.backup, backup);
    assert!(moved.notice().contains("旧版数据已移到"));
    for file in ["state.db", "token", "accounts/x/login", "runtimes/a.json"] {
        assert!(backup.join(file).is_file(), "{file}");
        assert!(!home.join(file).exists(), "{file}");
    }
    for file in ["bin/crossagents", "hub.lock", "config.toml", "network.json", "egress-proxies.json"] {
        assert!(home.join(file).is_file(), "{file}");
        assert!(!backup.join(file).exists(), "{file}");
    }
    assert_eq!(
        std::fs::read_to_string(home.join("data-format")).unwrap().trim(),
        DATA_FORMAT.to_string()
    );
    // Now current: another start does nothing.
    assert!(ensure_at(&home, "20261130-120001".into(), nothing_to_stop).await.unwrap().is_none());
}

#[tokio::test]
async fn a_mark_of_another_number_is_old_data_too() {
    let (dir, home) = setup();
    std::fs::write(home.join("state.db"), "x").unwrap();
    std::fs::write(home.join("data-format"), format!("{}\n", DATA_FORMAT + 1)).unwrap();
    let moved = ensure_at(&home, "s".into(), nothing_to_stop).await.unwrap();
    assert!(moved.is_some());
    assert!(dir.path().join(".crossagents-backup-s/state.db").is_file());
    assert!(!dir.path().join(".crossagents-backup-s/data-format").exists());
}

#[tokio::test]
async fn an_empty_directory_only_gets_the_mark() {
    let (dir, home) = setup();
    std::fs::write(home.join("hub.lock"), "").unwrap();
    assert!(ensure_at(&home, "s".into(), nothing_to_stop).await.unwrap().is_none());
    assert_eq!(
        std::fs::read_to_string(home.join("data-format")).unwrap().trim(),
        DATA_FORMAT.to_string()
    );
    assert!(!dir.path().join(".crossagents-backup-s").exists());
}

#[tokio::test]
async fn a_matching_mark_leaves_everything_alone() {
    let (dir, home) = setup();
    std::fs::write(home.join("data-format"), format!("{DATA_FORMAT}\n")).unwrap();
    std::fs::write(home.join("state.db"), "x").unwrap();
    assert!(ensure_at(&home, "s".into(), || async { panic!("must not stop anything") })
        .await
        .unwrap()
        .is_none());
    assert!(home.join("state.db").is_file());
    assert!(!dir.path().join(".crossagents-backup-s").exists());
}
