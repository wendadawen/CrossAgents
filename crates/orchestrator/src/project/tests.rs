use super::*;

fn changed(files: &[&str]) -> Vec<String> {
    files.iter().map(|f| (*f).to_owned()).collect()
}

#[test]
fn reads_the_run_checks() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run_checks(dir.path()).unwrap().checks.is_empty());

    let file = dir.path().join(FILE);
    std::fs::write(
        &file,
        "[run]\nchecks = [\"cargo test\", \" \"]\ntimeout_secs = 5\n",
    )
    .unwrap();
    let checks = run_checks(dir.path()).unwrap();
    assert_eq!(checks.commands_for(&[]), ["cargo test"]);
    assert_eq!(checks.timeout, Duration::from_secs(5));

    // A misspelt key is an error, not "no checks".
    std::fs::write(&file, "[run]\ncheck = [\"cargo test\"]\n").unwrap();
    assert!(run_checks(dir.path()).unwrap_err().contains(FILE));
}

#[test]
fn a_check_with_paths_runs_only_when_one_of_them_changed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    std::fs::write(
        &file,
        r#"[run]
checks = [
"npm run lint",
{ command = "cargo test", paths = ["./crates/", "Cargo.toml"] },
]
"#,
    )
    .unwrap();
    let checks = run_checks(dir.path()).unwrap();
    assert_eq!(checks.checks[1].paths, ["crates", "Cargo.toml"]);

    // Only the GUI changed: no cargo.
    assert_eq!(
        checks.commands_for(&changed(&["apps/gui/src/App.tsx"])),
        ["npm run lint"]
    );
    // A file under a listed directory, or a listed file itself.
    for files in [&["crates/hub/src/api.rs"][..], &["Cargo.toml"]] {
        assert_eq!(
            checks.commands_for(&changed(files)),
            ["npm run lint", "cargo test"]
        );
    }
    // A name that only starts like a listed one is not under it.
    assert_eq!(
        checks.commands_for(&changed(&["crates-old/x.rs", "Cargo.toml.bak"])),
        ["npm run lint"]
    );
    // Not knowing what changed runs everything.
    assert_eq!(checks.commands_for(&[]), ["npm run lint", "cargo test"]);

    // Empty paths would mean "always" by accident.
    std::fs::write(
        &file,
        "[run]\nchecks = [{ command = \"cargo test\", paths = [] }]\n",
    )
    .unwrap();
    assert!(run_checks(dir.path()).unwrap_err().contains("no paths"));
    // So would a misspelt `paths`.
    std::fs::write(
        &file,
        "[run]\nchecks = [{ command = \"cargo test\", path = [\"crates\"] }]\n",
    )
    .unwrap();
    assert!(run_checks(dir.path()).is_err());
}

#[test]
fn a_check_says_when_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    std::fs::write(
        &file,
        r#"[run]
checks = [
{ command = "unit", level = "task" },
{ command = "lint", level = "task", paths = ["apps"] },
{ command = "e2e", paths = ["crates"] },
{ command = "smoke" },
"all",
]
"#,
    )
    .unwrap();
    let checks = run_checks(dir.path()).unwrap();
    let levels: Vec<CheckLevel> = checks.checks.iter().map(|c| c.level).collect();
    assert_eq!(
        levels,
        [
            CheckLevel::Task,
            CheckLevel::Task,
            CheckLevel::Land,
            CheckLevel::Land,
            CheckLevel::Land
        ]
    );
    let crates = changed(&["crates/x.rs"]);
    // A task runs only its level's, scoped by its changes.
    assert_eq!(checks.task_commands_for(&crates), ["unit"]);
    assert_eq!(checks.task_commands_for(&[]), ["unit", "lint"]);
    // Landing runs them all: the task checks hold on the merged result too.
    assert_eq!(
        checks.commands_for(&crates),
        ["unit", "e2e", "smoke", "all"]
    );
    // A level nobody knows is an error, not a quiet default.
    std::fs::write(
        &file,
        "[run]\nchecks = [{ command = \"x\", level = \"ci\" }]\n",
    )
    .unwrap();
    assert!(run_checks(dir.path()).is_err());
}

#[test]
fn a_check_is_told_what_changed() {
    let files = changed(&["crates/a.rs", "apps/gui/b.ts"]);
    let env = check_env(CheckLevel::Land, "main", Some(&files));
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get(CHECK_LEVEL_ENV), Some("land"));
    assert_eq!(get(BASE_ENV), Some("main"));
    assert_eq!(get(CHANGED_FILES_ENV), Some("crates/a.rs\napps/gui/b.ts"));
    // Not known, or too long for the environment: unset, so the check tests everything.
    let env = check_env(CheckLevel::Task, "", None);
    assert_eq!(env, [(CHECK_LEVEL_ENV.to_owned(), "task".to_owned())]);
    let many: Vec<String> = (0..10_000)
        .map(|i| format!("crates/x/src/file{i}.rs"))
        .collect();
    let env = check_env(CheckLevel::Land, "main", Some(&many));
    assert!(env.iter().all(|(n, _)| n != CHANGED_FILES_ENV));
}

#[test]
fn this_repository_declares_no_checks() {
    // The person chose to run no checks before landing (crossagents.toml).
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(run_checks(&root).unwrap().checks.is_empty());
}

fn vars(env: &RunEnv) -> Vec<(&str, &str)> {
    env.vars
        .iter()
        .map(|v| (v.name.as_str(), v.value.as_str()))
        .collect()
}

#[test]
fn project_markers_never_change_execution_defaults() {
    let dir = tempfile::tempdir().unwrap();
    for marker in ["package.json", "Cargo.toml", "pyproject.toml"] {
        std::fs::write(dir.path().join(marker), "").unwrap();
        assert_eq!(run_env(dir.path()).unwrap(), RunEnv::default(), "{marker}");
    }
}

#[test]
fn explicit_environment_is_validated() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    std::fs::write(dir.path().join("package.json"), "{}").unwrap();
    std::fs::write(
        &file,
        "[run.env]\nOUTPUT_DIR = \"{checkout}/out\"\nPYTHONDONTWRITEBYTECODE = \"1\"\n",
    )
    .unwrap();
    let env = run_env(dir.path()).unwrap();
    assert_eq!(
        vars(&env),
        [
            ("OUTPUT_DIR", "{checkout}/out"),
            ("PYTHONDONTWRITEBYTECODE", "1")
        ]
    );
    for text in [
        "[run]\npresets = []\n",
        "[run]\nshims = []\n",
        "[run.env]\nX = true\n",
        "[run.env]\nX = false\n",
        "[run.env]\nX = 3\n",
        "[run.env]\nX = \"{cache}/x\"\n",
        "[run.env]\nCROSSAGENTS_HELD = \"forged\"\n",
        "[run.env]\nCROSSAGENTS_RESOURCES = \"[]\"\n",
        "[run.env]\ncrossagents_executable = \"other\"\n",
        "[run.env]\nCROSSAGENTS_HUB_HOME = \"elsewhere\"\n",
    ] {
        std::fs::write(&file, text).unwrap();
        assert!(run_env(dir.path()).unwrap_err().contains(FILE), "{text}");
    }
}

fn resources(list: &[ResolvedResource]) -> Vec<(&str, &str, Access)> {
    list.iter()
        .map(|r| (r.name.as_str(), r.path.as_str(), r.access))
        .collect()
}

#[test]
fn resources_are_only_the_projects_explicit_declarations() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    assert!(run_resources(dir.path()).unwrap().is_empty());
    let file = dir.path().join(FILE);
    std::fs::write(
        &file,
        r#"[resources]
assets = { path = "{checkout}/assets" }
ui = { path = "{build}/ui", access = "shared" }
"#,
    )
    .unwrap();
    assert_eq!(
        resources(&run_resources(dir.path()).unwrap()),
        [
            ("assets", "{checkout}/assets", Access::Exclusive),
            ("ui", "{build}/ui", Access::Shared),
        ]
    );
    assert_eq!(
        run_env(dir.path()).unwrap().resources,
        run_resources(dir.path()).unwrap()
    );
}

#[test]
fn a_resource_that_makes_no_sense_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    // A resource several machines share is not this version's.
    std::fs::write(
        &file,
        "[resources]\ndb = { path = \"//nas/db\", scope = \"shared\" }\n",
    )
    .unwrap();
    let err = run_resources(dir.path()).unwrap_err();
    assert!(err.contains("scope"), "{err}");
    // So is anything else but `local`.
    std::fs::write(
        &file,
        "[resources]\ndb = { path = \"//nas/db\", scope = \"remote\" }\n",
    )
    .unwrap();
    assert!(run_resources(dir.path()).is_err());

    // Placeholders, missing paths and unknown keys are mistakes, never quietly nothing.
    for text in [
        "[resources]\nx = { path = \"{cache}/x\" }\n",
        "[resources]\nx = { path = \"\" }\n",
        "[resources]\nx = { path = \"{build}/x\", acces = \"shared\" }\n",
    ] {
        std::fs::write(&file, text).unwrap();
        assert!(
            run_resources(dir.path()).unwrap_err().contains(FILE),
            "{text}"
        );
    }
}

#[test]
fn resources_are_filled_in_and_serialized_for_the_environment() {
    let mut list = vec![
        ResolvedResource {
            name: "build".into(),
            path: "{build}/cargo".into(),
            access: Access::Exclusive,
        },
        ResolvedResource {
            name: "ui".into(),
            path: "node_modules".into(),
            access: Access::Shared,
        },
    ];
    let dir = tempfile::tempdir().unwrap();
    let build_dir = dir.path().join("targets/integration");
    let checkout_dir = dir.path().join("integration");
    let (build, checkout) = (build_dir.as_path(), checkout_dir.as_path());
    fill_resources(&mut list, build, checkout);
    assert_eq!(list[0].path, fill("{build}/cargo", build, checkout));
    assert_eq!(
        list[1].path,
        fill("{checkout}/node_modules", build, checkout)
    );

    let json: serde_json::Value = serde_json::from_str(&resources_json(&list)).unwrap();
    assert_eq!(json[0]["name"], "build");
    assert_eq!(json[0]["path"], list[0].path.as_str());
    assert_eq!(json[0]["access"], "exclusive");
    assert_eq!(json[1]["access"], "shared");
    assert_eq!(json.as_array().unwrap().len(), 2);
    assert_eq!(resources_json(&[]), "[]");
}
