use super::*;

/// Field by field, what the built-in descriptions say. A change here changes behaviour,
/// not formatting.
#[test]
fn the_built_in_descriptions_say_what_the_functions_said() {
    assert_eq!(builtin::all().len(), 6);

    let claude = builtin::config("claude").unwrap();
    assert_eq!(
        claude.command,
        ["npx", "-y", "@agentclientprotocol/claude-agent-acp"]
    );
    assert!(claude.models.is_empty());
    assert_eq!(claude.efforts, ["low", "medium", "high", "xhigh", "max"]);
    assert_eq!(claude.model_env.as_deref(), Some("ANTHROPIC_MODEL"));
    assert_eq!(claude.driver, Some(DriverKind::ClaudeNative));
    assert!(claude.native_command.is_empty());

    let codex = builtin::config("codex").unwrap();
    assert_eq!(
        codex.command,
        ["npx", "-y", "@agentclientprotocol/codex-acp"]
    );
    assert!(codex.models.is_empty());
    assert_eq!(codex.efforts, ["low", "medium", "high"]);
    assert_eq!(codex.model_env, None);
    assert_eq!(codex.driver, Some(DriverKind::CodexNative));
    assert!(codex.native_command.is_empty());

    let codebuddy = builtin::config("codebuddy").unwrap();
    assert!(codebuddy.command.is_empty());
    assert!(codebuddy.models.is_empty());
    assert_eq!(
        codebuddy.efforts,
        ["minimal", "low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(codebuddy.driver, Some(DriverKind::CodebuddyNative));
    assert!(codebuddy.native_command.is_empty());
    // The copy inside WorkBuddy is never looked for.
    assert_eq!(codebuddy.locate.bundled, Default::default());
}

#[test]
fn builtin_macos_paths_are_platform_specific() {
    for (name, commands) in [
        ("codex", &["codex"][..]),
        ("claude", &["claude"][..]),
        ("codebuddy", &["codebuddy"][..]),
        ("cursor", &["agent", "cursor-agent"][..]),
        ("qoder", &["qodercli"][..]),
    ] {
        let locator = builtin::locator(name).unwrap();
        let macos = locator.paths.get_for("macos").unwrap();
        for command in commands {
            for prefix in ["/opt/homebrew/bin", "/usr/local/bin"] {
                assert!(macos.contains(&format!("{prefix}/{command}")), "{name}");
            }
        }
        for path in locator.paths.get_for("windows").into_iter().flatten() {
            assert!(!path.starts_with("/opt/homebrew/") && !path.starts_with("/usr/local/"));
        }
        #[cfg(windows)]
        for path in locator.searched(&crossagents_drivers::locate::Machine::default()) {
            assert!(!path.contains("/opt/homebrew/") && !path.contains("/usr/local/"));
        }
    }
}

/// What a session gets from a CodeBuddy that is not installed: the description's install
/// hint, how to sign in, and why not WorkBuddy's copy -- the sentence the driver used to
/// hard-code, word for word.
#[test]
fn codebuddy_says_how_to_install_itself() {
    let cli = builtin::cli("codebuddy").unwrap();
    assert_eq!(
        cli.missing_message("codebuddy").unwrap(),
        "the CodeBuddy CLI is not installed: run `npm install -g @tencent-ai/codebuddy-code`, \
         then sign in once with `codebuddy` and `/login` (or set CODEBUDDY_API_KEY). \
         The copy inside WorkBuddy cannot run outside the WorkBuddy app."
    );
}

#[test]
fn the_built_in_descriptions_say_which_versions_they_run() {
    let claude = builtin::config("claude").unwrap();
    assert_eq!(claude.min_version.as_deref(), Some("2.0.0"));
    assert_eq!(claude.verified, ["2.1"]);
    assert!(claude.too_old(Some("1.9.0")));
    assert!(!claude.too_old(Some("2.1.317 (Claude Code)")));
    assert!(!claude.unverified(Some("2.1.317 (Claude Code)")));
    assert!(claude.unverified(Some("2.2.1 (Claude Code)")));

    let codex = builtin::config("codex").unwrap();
    assert_eq!(codex.min_version.as_deref(), Some("0.100.0"));
    assert_eq!(codex.verified, ["0.158", "0.166"]);
    assert!(codex.too_old(Some("0.99.0")));

    // CodeBuddy names a verified series but no floor: no version was ever refused.
    let codebuddy = builtin::config("codebuddy").unwrap();
    assert!(codebuddy.min_version.is_none());
    assert_eq!(codebuddy.verified, ["2.173"]);
    assert!(!codebuddy.too_old(Some("1.0.0")));
    assert!(codebuddy.unverified(Some("2.174.0")));
}

#[test]
fn config_can_replace_the_version_range() {
    let over: PluginConfig =
        toml::from_str("min_version = \"3.0.0\"\nverified = [\"3.0\"]").unwrap();
    let registry = PluginRegistry::with_config(&BTreeMap::from([("claude".to_owned(), over)]));
    let claude = registry.config("claude").unwrap();
    assert_eq!(claude.min_version.as_deref(), Some("3.0.0"));
    assert_eq!(claude.verified, ["3.0"]);
    // Launch commands and empty default models are the built-in's, untouched.
    assert!(claude.models.is_empty());
}

#[test]
fn config_overrides_builtins_and_adds_plugins() {
    let mut configs = BTreeMap::new();
    configs.insert(
        "claude".to_owned(),
        PluginConfig {
            command: vec!["my-claude".into()],
            ..Default::default()
        },
    );
    configs.insert(
        "mock".to_owned(),
        PluginConfig {
            command: vec!["mock-agent".into()],
            ..Default::default()
        },
    );
    let registry = PluginRegistry::with_config(&configs);
    assert_eq!(
        registry.names(),
        [
            "antigravity",
            "claude",
            "codebuddy",
            "codex",
            "cursor",
            "mock",
            "qoder",
        ]
    );
    assert!(registry.get("claude").unwrap().models().is_empty());
    assert_eq!(registry.config("claude").unwrap().command, ["my-claude"]);
    assert!(registry.get("nope").is_none());
}

#[test]
fn drivers_default_to_acp_and_can_be_chosen() {
    let config: PluginConfig = toml::from_str("command = [\"x\"]").unwrap();
    assert_eq!(config.driver, None);
    assert_eq!(config.default_driver(), DriverKind::AcpGeneric);

    let mut configs = BTreeMap::new();
    configs.insert(
        "codex".to_owned(),
        toml::from_str::<PluginConfig>("driver = \"codex-native\"").unwrap(),
    );
    let registry = PluginRegistry::with_config(&configs);
    // The built-in keeps its ACP command, so agents can still pick acp-generic.
    let codex = registry.driver("codex", None).unwrap();
    assert_eq!(codex.driver.kind(), DriverKind::CodexNative);
    assert!(codex.driver.capabilities().resume);
    let acp = registry.driver("codex", Some("acp-generic")).unwrap();
    assert_eq!(acp.driver.kind(), DriverKind::AcpGeneric);
    // The same driver instance is handed out each time (it owns the app-server pool).
    let again = registry.driver("codex", Some("codex-native")).unwrap();
    assert!(Arc::ptr_eq(&codex.driver, &again.driver));

    // Without config the built-in codex is native; config can move it back to ACP.
    let plain = PluginRegistry::with_config(&BTreeMap::new());
    assert_eq!(plain.get("codex").unwrap().kind(), DriverKind::CodexNative);
    configs.insert(
        "codex".to_owned(),
        toml::from_str::<PluginConfig>("driver = \"acp-generic\"").unwrap(),
    );
    let acp = PluginRegistry::with_config(&configs);
    assert_eq!(acp.get("codex").unwrap().kind(), DriverKind::AcpGeneric);
    // So does an entry that only replaces the ACP command.
    configs.insert(
        "codex".to_owned(),
        toml::from_str::<PluginConfig>("command = [\"my-codex-acp\"]").unwrap(),
    );
    let custom = PluginRegistry::with_config(&configs);
    assert_eq!(custom.get("codex").unwrap().kind(), DriverKind::AcpGeneric);
}

#[test]
fn claude_defaults_to_its_native_driver_and_unknown_drivers_fail() {
    let registry = PluginRegistry::with_config(&BTreeMap::new());
    assert_eq!(
        registry.get("claude").unwrap().kind(),
        DriverKind::ClaudeNative
    );
    let acp = registry.driver("claude", Some("acp-generic")).unwrap();
    assert_eq!(acp.driver.kind(), DriverKind::AcpGeneric);
    assert!(acp.warning.is_none());
    assert!(matches!(
        registry.driver("claude", Some("nope")),
        Err(CoreError::Unsupported(_))
    ));
    assert!(toml::from_str::<PluginConfig>("driver = \"nope\"").is_err());
}

#[test]
fn built_ins_declare_their_effort_levels_and_config_can_replace_them() {
    let registry = PluginRegistry::with_config(&BTreeMap::new());
    let efforts = |name: &str| registry.config(name).unwrap().efforts.clone();
    assert_eq!(efforts("claude"), ["low", "medium", "high", "xhigh", "max"]);
    assert_eq!(efforts("codex"), ["low", "medium", "high"]);
    assert_eq!(
        efforts("codebuddy"),
        ["minimal", "low", "medium", "high", "xhigh", "max"]
    );
    let over: PluginConfig = toml::from_str(r#"efforts = ["minimal", "low", "high"]"#).unwrap();
    let registry = PluginRegistry::with_config(&BTreeMap::from([("codex".to_owned(), over)]));
    assert_eq!(
        registry.config("codex").unwrap().efforts,
        ["minimal", "low", "high"]
    );
}

#[test]
fn config_can_replace_a_built_in_model_list() {
    let plain = PluginRegistry::with_config(&BTreeMap::new());
    assert!(!plain.models_pinned("codebuddy"));
    let over: PluginConfig = toml::from_str(r#"models = ["hy3", "glm-5.3"]"#).unwrap();
    let registry =
        PluginRegistry::with_config(&BTreeMap::from([("codebuddy".to_owned(), over)]));
    assert_eq!(
        registry.get("codebuddy").unwrap().models(),
        ["hy3", "glm-5.3"]
    );
    assert!(registry.models_pinned("codebuddy"));
    assert!(!registry.models_pinned("codex"));
}

#[test]
fn codebuddy_is_built_in_and_runs_on_its_native_driver() {
    let registry = PluginRegistry::with_config(&BTreeMap::new());
    let driver = registry.get("codebuddy").unwrap();
    assert_eq!(driver.kind(), DriverKind::CodebuddyNative);
    // The same protocol as Claude Code: sessions stream, resume, fork and ask.
    let capabilities = driver.capabilities();
    assert!(capabilities.streaming && capabilities.resume && capabilities.fork);
    assert!(capabilities.permission_callback && capabilities.mcp);
    assert!(driver.models().is_empty());
    // Without a native command it finds the CLI itself.
    assert!(
        registry
            .config("codebuddy")
            .unwrap()
            .native_command
            .is_empty()
    );
}

#[test]
fn cursor_is_built_in_and_keeps_acp_as_a_fallback() {
    let registry = PluginRegistry::with_config(&BTreeMap::new());
    let driver = registry.get("cursor").unwrap();
    assert_eq!(driver.kind(), DriverKind::CursorNative);
    assert!(driver.capabilities().resume && driver.capabilities().mcp);
    // `result.usage` gives the driver per-turn tokens; per-action permissions do not exist.
    assert!(!driver.capabilities().permission_callback && driver.capabilities().usage);
    assert!(driver.models().is_empty());
    let config = registry.config("cursor").unwrap();
    assert!(config.efforts.is_empty());
    assert_eq!(config.command, ["agent", "acp"]);
    assert_eq!(
        registry
            .driver("cursor", Some("acp-generic"))
            .unwrap()
            .driver
            .kind(),
        DriverKind::AcpGeneric
    );
}

#[test]
fn a_proxy_only_account_without_a_proxy_hands_its_policy_to_the_probe() {
    // With no proxy named anywhere, the probe must still see `proxy_only` and fail, not
    // fall back to a direct connection; an unset or allow_direct account gets no marker.
    let pinned = proxy_env_with_base(vec![], None, Some(EgressPolicy::ProxyOnly));
    assert_eq!(EgressPolicy::from_env(&pinned), Some(EgressPolicy::ProxyOnly));
    let unset = proxy_env_with_base(vec![], None, None);
    assert_eq!(EgressPolicy::from_env(&unset), None);
    let allowed = proxy_env_with_base(vec![], None, Some(EgressPolicy::AllowDirect));
    assert_eq!(EgressPolicy::from_env(&allowed), None);
}

#[test]
fn http_client_for_proxy_rejects_socks_and_invalid_urls_without_direct_fallback() {
    let socks = http_client_for_proxy(
        Some("socks5://127.0.0.1:1080"),
        std::time::Duration::from_secs(5),
        None,
    );
    assert!(socks.is_err(), "SOCKS must fail closed");
    let invalid = http_client_for_proxy(
        Some("://bad"),
        std::time::Duration::from_secs(5),
        None,
    );
    assert!(invalid.is_err(), "invalid proxy URL must fail closed");
    let client = http_client_for_proxy(
        Some("http://127.0.0.1:7890"),
        std::time::Duration::from_secs(5),
        None,
    );
    assert!(client.is_ok());
    assert!(
        http_client_for_proxy(
            Some("direct"),
            std::time::Duration::from_secs(5),
            None,
        )
        .is_ok()
    );
}

#[tokio::test]
async fn http_client_for_proxy_async_bridges_socks5_and_redacts_errors() {
    let client = http_client_for_proxy_async(
        Some("socks5://bob:s3cr3t@127.0.0.1:31080"),
        std::time::Duration::from_secs(5),
        None,
    )
    .await;
    assert!(client.is_ok(), "{client:?}");
    let err = http_client_for_proxy(
        Some("socks5://bob:s3cr3t@127.0.0.1:31080"),
        std::time::Duration::from_secs(5),
        None,
    )
    .unwrap_err();
    assert!(!err.contains("s3cr3t"), "password leaked: {err}");
    assert!(err.contains("bob:***@127.0.0.1:31080"), "{err}");
}

#[tokio::test]
async fn http_client_for_egress_async_fails_closed_for_proxy_only() {
    let direct_err = http_client_for_egress_async(
        Some("direct"),
        EgressPolicy::ProxyOnly,
        std::time::Duration::from_secs(5),
        None,
    )
    .await
    .unwrap_err();
    assert!(direct_err.contains("proxy_only"), "{direct_err}");

    let no_sys_err = resolve_proxy_for_egress_with_system(None, None, EgressPolicy::ProxyOnly)
        .await
        .unwrap_err();
    assert!(no_sys_err.contains("proxy_only"), "{no_sys_err}");

    if crossagents_drivers::process::effective_proxy_url(&[]).is_none() {
        let none_err = http_client_for_egress_async(
            None,
            EgressPolicy::ProxyOnly,
            std::time::Duration::from_secs(5),
            None,
        )
        .await
        .unwrap_err();
        assert!(none_err.contains("proxy_only"), "{none_err}");
    }

    assert!(
        http_client_for_egress_async(
            Some("direct"),
            EgressPolicy::AllowDirect,
            std::time::Duration::from_secs(5),
            None,
        )
        .await
        .is_ok()
    );
    assert!(
        http_client_for_egress_async(
            Some("http://127.0.0.1:7890"),
            EgressPolicy::ProxyOnly,
            std::time::Duration::from_secs(5),
            None,
        )
        .await
        .is_ok()
    );
}

#[test]
fn proxy_env_with_base_marks_explicit_proxy_as_proxy_only() {
    let env = proxy_env_with_base(vec![], Some("http://127.0.0.1:7890"), None);
    assert!(
        env.iter()
            .any(|(k, v)| k == EGRESS_ENV && v == "proxy_only"),
        "{env:?}"
    );
    assert!(
        env.iter()
            .any(|(k, v)| k == "https_proxy" && v == "http://127.0.0.1:7890"),
        "{env:?}"
    );
    let direct = proxy_env_with_base(vec![], Some("direct"), None);
    assert!(
        !direct.iter().any(|(k, _)| k == EGRESS_ENV),
        "direct must not force proxy_only: {direct:?}"
    );
}

#[test]
fn qoder_is_built_in_and_runs_on_its_native_driver() {
    let registry = PluginRegistry::with_config(&BTreeMap::new());
    let driver = registry.get("qoder").unwrap();
    assert_eq!(driver.kind(), DriverKind::QoderNative);
    let caps = driver.capabilities();
    assert!(
        caps.streaming
            && caps.interrupt
            && caps.mcp
            && caps.resume
            && caps.move_cwd
            && caps.fork
            && caps.set_model
            && caps.usage
            && caps.rate_limits
            && caps.permission_callback
            && caps.compaction
    );
    assert!(!caps.steer);
    assert!(driver.models().is_empty());
    let config = registry.config("qoder").unwrap();
    assert_eq!(
        config.efforts,
        ["none", "low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(config.command, ["qodercli", "--acp"]);
    assert_eq!(
        registry
            .driver("qoder", Some("acp-generic"))
            .unwrap()
            .driver
            .kind(),
        DriverKind::AcpGeneric
    );
}

#[test]
fn load_overlays_config_on_top_of_directory_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("custom");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("plugin.toml"),
        r#"
name = "custom"
command = ["custom-agent", "--acp"]
model_env = "CUSTOM_MODEL"
models = ["dir-model"]
efforts = ["low", "high"]
"#,
    )
    .unwrap();

    // Config overrides only `min_version`: manifest command, model_env, models and efforts stay.
    let over: PluginConfig = toml::from_str("min_version = \"1.2.0\"").unwrap();
    let (registry, warnings) =
        PluginRegistry::load(&BTreeMap::from([("custom".to_owned(), over)]), dir.path());
    assert!(warnings.is_empty(), "{warnings:?}");
    let cfg = registry.config("custom").unwrap();
    assert_eq!(cfg.command, ["custom-agent", "--acp"]);
    assert_eq!(cfg.model_env.as_deref(), Some("CUSTOM_MODEL"));
    assert_eq!(cfg.models, ["dir-model"]);
    assert_eq!(cfg.efforts, ["low", "high"]);
    assert_eq!(cfg.min_version.as_deref(), Some("1.2.0"));
    assert!(registry.models_pinned("custom"));

    // Config overrides models: manifest command & model_env still stay.
    let over_models: PluginConfig = toml::from_str("models = [\"cfg-model\"]").unwrap();
    let (registry, warnings) = PluginRegistry::load(
        &BTreeMap::from([("custom".to_owned(), over_models)]),
        dir.path(),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let cfg = registry.config("custom").unwrap();
    assert_eq!(cfg.command, ["custom-agent", "--acp"]);
    assert_eq!(cfg.model_env.as_deref(), Some("CUSTOM_MODEL"));
    assert_eq!(cfg.models, ["cfg-model"]);
    assert!(registry.models_pinned("custom"));
}

#[test]
fn overlay_preserves_and_overrides_model_env() {
    // Built-in `claude` sets `model_env = "ANTHROPIC_MODEL"`: an overlay without `model_env` preserves it.
    let over_without: PluginConfig = toml::from_str("efforts = [\"low\"]").unwrap();
    let reg = PluginRegistry::with_config(&BTreeMap::from([("claude".to_owned(), over_without)]));
    assert_eq!(
        reg.config("claude").unwrap().model_env.as_deref(),
        Some("ANTHROPIC_MODEL")
    );

    // An overlay with `model_env` replaces it.
    let over_with: PluginConfig = toml::from_str("model_env = \"OVERRIDE_MODEL\"").unwrap();
    let reg = PluginRegistry::with_config(&BTreeMap::from([("claude".to_owned(), over_with)]));
    assert_eq!(
        reg.config("claude").unwrap().model_env.as_deref(),
        Some("OVERRIDE_MODEL")
    );
}

#[test]
fn legacy_removed_driver_names_are_rejected() {
    for old in ["gemini-native", "with-native"] {
        assert!(
            toml::from_str::<PluginConfig>(&format!("driver = {old:?}")).is_err(),
            "{old} must be rejected"
        );
    }
}
