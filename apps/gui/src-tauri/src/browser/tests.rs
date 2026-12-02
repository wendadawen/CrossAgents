use super::*;

#[test]
fn action_serializes_new_fields_and_defaults_clear_to_true() {
    let typed: Action = serde_json::from_value(serde_json::json!({
        "action": "type",
        "reference": 2,
        "text": "hello",
        "submit": true
    }))
    .unwrap();
    let json = serde_json::to_value(typed).unwrap();
    assert_eq!(json["action"], "type");
    assert_eq!(json["clear"], true);

    let selected: Action = serde_json::from_value(serde_json::json!({
        "action": "select",
        "reference": 3,
        "value": "pro"
    }))
    .unwrap();
    assert_eq!(serde_json::to_value(selected).unwrap()["action"], "select");

    let probe: Action = serde_json::from_value(serde_json::json!({
        "action": "probe",
        "text": "Done",
        "selector": "#app"
    }))
    .unwrap();
    let probe_json = serde_json::to_value(probe).unwrap();
    assert_eq!(probe_json["action"], "probe");
    assert_eq!(probe_json["text"], "Done");
    assert_eq!(probe_json["selector"], "#app");
}

#[test]
fn parse_allows_http_https_blank_and_rejects_internal_hosts() {
    assert!(parse("https://example.com/a").is_ok());
    assert!(parse("about:blank").is_ok());
    assert!(parse("http://tauri.localhost/index.html").is_err());
    assert!(parse("http://127.0.0.1:7422/poll").is_err());
    assert!(parse("http://localhost:7422/reply").is_err());
    assert!(parse("http://[::1]:7422/poll").is_err());
    assert!(parse("http://user:pass@example.com/a").is_err());
    assert!(parse("file:///C:/Windows/win.ini").is_err());
    assert!(parse("file:///etc/passwd").is_err());
    assert!(parse("javascript:alert(1)").is_err());
}

#[test]
fn tab_registry_isolates_and_clears_tabs_on_host_switch() {
    let mut registry = TabRegistry::default();
    assert!(registry.bind_tab(1, None).is_err());
    assert!(registry.bind_tab(1, Some("")).is_err());
    assert_eq!(registry.bind_tab(1, Some("host-a")).unwrap(), "host-a");
    assert_eq!(registry.bind_tab(2, Some("host-a")).unwrap(), "host-a");

    assert_eq!(
        registry.authorize_tab(1, Some("host-a")),
        Ok(TabOwner {
            host_id: "host-a".into()
        })
    );

    // Cross-host access is rejected and evicts the mismatched tab.
    assert_eq!(
        registry.authorize_tab(1, Some("host-b")),
        Err(TabAuthError::HostMismatch)
    );
    assert_eq!(
        registry.authorize_tab(1, Some("host-a")),
        Err(TabAuthError::NotFound)
    );

    // Switching active host clears remaining stale tabs from the old host.
    assert_eq!(registry.sync_active_host(Some("host-b")), vec![2]);
    assert_eq!(
        registry.authorize_tab(2, Some("host-b")),
        Err(TabAuthError::NotFound)
    );

    // Switching to no active host rejects and clears everything.
    assert_eq!(registry.bind_tab(3, Some("host-b")).unwrap(), "host-b");
    assert_eq!(
        registry.authorize_tab(3, None),
        Err(TabAuthError::NoActiveHost)
    );
    assert!(registry.tabs.is_empty());
}
