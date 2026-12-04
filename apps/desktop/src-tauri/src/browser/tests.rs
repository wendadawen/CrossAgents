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
    let hub_ports = [49152];
    assert!(parse("https://example.com/a", &hub_ports).is_ok());
    assert!(parse("about:blank", &hub_ports).is_ok());
    assert!(parse("http://localhost:3000/app", &hub_ports).is_ok());
    assert!(parse("http://127.0.0.1:8080/app", &hub_ports).is_ok());
    assert!(parse("http://tauri.localhost/index.html", &hub_ports).is_err());
    assert!(parse("http://ipc.localhost/call", &hub_ports).is_err());

    // Block 0.0.0.0, localhost, 127.0.0.1, [::1], [::] across 7422, 1420, and dynamic Hub ports.
    for port in [7422_u16, 1420, 49152] {
        for host in ["0.0.0.0", "localhost", "127.0.0.1", "[::1]", "[::]"] {
            let url = format!("http://{host}:{port}/v1/agents");
            assert!(
                parse(&url, &hub_ports).is_err(),
                "expected internal URL to be blocked: {url}"
            );
            assert!(
                is_internal_host(host, Some(port), &hub_ports),
                "expected is_internal_host=true for {host}:{port}"
            );
        }
    }

    assert!(parse("http://user:pass@example.com/a", &hub_ports).is_err());
    assert!(parse("file:///C:/Windows/win.ini", &hub_ports).is_err());
    assert!(parse("file:///etc/passwd", &hub_ports).is_err());
    assert!(parse("javascript:alert(1)", &hub_ports).is_err());
}

#[test]
fn tab_registry_isolates_and_clears_tabs_on_host_switch() {
    let mut registry = TabRegistry::default();
    let first = Uuid::from_u128(1);
    let second = Uuid::from_u128(2);
    let third = Uuid::from_u128(3);
    assert!(registry.bind_tab(first, None).is_err());
    assert!(registry.bind_tab(first, Some("")).is_err());
    assert_eq!(registry.bind_tab(first, Some("host-a")).unwrap(), "host-a");
    assert_eq!(registry.bind_tab(second, Some("host-a")).unwrap(), "host-a");
    assert!(registry.bind_tab(first, Some("host-b")).is_err());

    assert_eq!(
        registry.authorize_tab(first, Some("host-a")),
        Ok(TabOwner {
            host_id: "host-a".into()
        })
    );

    // Cross-host access is rejected and evicts the mismatched tab.
    assert_eq!(
        registry.authorize_tab(first, Some("host-b")),
        Err(TabAuthError::HostMismatch)
    );
    assert_eq!(
        registry.authorize_tab(first, Some("host-a")),
        Err(TabAuthError::NotFound)
    );

    // Switching active host clears remaining stale tabs from the old host.
    assert_eq!(registry.sync_active_host(Some("host-b")), vec![second]);
    assert_eq!(
        registry.authorize_tab(second, Some("host-b")),
        Err(TabAuthError::NotFound)
    );

    // Switching to no active host rejects and clears everything.
    assert_eq!(registry.bind_tab(third, Some("host-b")).unwrap(), "host-b");
    assert_eq!(
        registry.authorize_tab(third, None),
        Err(TabAuthError::NoActiveHost)
    );
    assert!(registry.tabs.is_empty());
}

#[test]
fn browser_action_results_preserve_exact_wire_shapes() {
    let cases = [
        r#"[{"level":"log","text":"hi","ts":1700000000000.5}]"#,
        r#"{"title":"Home","url":"https://example.com","text":"hello"}"#,
        r#"{"matched":true,"url":"https://example.com","title":"Home","readyState":"complete"}"#,
        r#"{"ok":true,"selected_value":"v1","selected_label":"Label 1"}"#,
        r#"{"ok":true,"scroll_y":120,"max_scroll_y":600,"at_top":false,"at_bottom":false}"#,
        r#"{"ok":true}"#,
    ];
    for raw in cases {
        let parsed = parse_page_eval_output(raw).unwrap();
        let reserialized: serde_json::Value = serde_json::to_value(&parsed).unwrap();
        let expected: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(reserialized, expected, "wire shape changed for {raw}");
    }
    assert_eq!(parse_page_eval_output("null").unwrap_err(), "浏览器页面没有返回结果");
    assert_eq!(
        parse_page_eval_output(r#"{"error":"boom"}"#).unwrap_err(),
        "boom"
    );
}

#[test]
fn browser_scroll_result_accepts_floats_and_clamps_to_i64() {
    let fractional = parse_page_eval_output(
        r#"{"ok":true,"scroll_y":120.6,"max_scroll_y":599.4,"at_top":false,"at_bottom":false}"#,
    )
    .unwrap();
    assert_eq!(
        fractional,
        BrowserActionResult::Scroll {
            ok: true,
            scroll_y: 121,
            max_scroll_y: 599,
            at_top: false,
            at_bottom: false,
        }
    );

    let clamped = parse_page_eval_output(
        r#"{"ok":true,"scroll_y":-1.6,"max_scroll_y":1e30,"at_top":true,"at_bottom":false}"#,
    )
    .unwrap();
    assert_eq!(
        clamped,
        BrowserActionResult::Scroll {
            ok: true,
            scroll_y: -2,
            max_scroll_y: i64::MAX,
            at_top: true,
            at_bottom: false,
        }
    );
}

#[test]
fn a_closed_native_identity_cannot_remove_a_new_view_after_switch_or_reload() {
    let mut registry = TabRegistry::default();
    let old = Uuid::from_u128(1);
    let new = Uuid::from_u128(2);
    registry.bind_tab(old, Some("host-a")).unwrap();
    assert_eq!(registry.sync_active_host(Some("host-b")), vec![old]);
    registry.bind_tab(new, Some("host-b")).unwrap();

    registry.remove_tab(old);
    assert_eq!(
        registry.authorize_tab(new, Some("host-b")),
        Ok(TabOwner {
            host_id: "host-b".into()
        })
    );
    assert_eq!(registry.authorize_tab(old, Some("host-b")), Err(TabAuthError::NotFound));
}
