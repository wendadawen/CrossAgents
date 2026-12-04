use crossagents_api_types::UpdateWorkPermissionRequest;
use crossagents_core::PermissionPolicy;
use serde_json::{Value, json};
use ts_rs::TS;

#[test]
fn work_permission_round_trips_explicit_choices() {
    for (wire, permission) in [
        (Value::Null, None),
        (json!("bypass"), Some(PermissionPolicy::Bypass)),
        (json!("deny"), Some(PermissionPolicy::Deny)),
        (json!("guard"), Some(PermissionPolicy::Guard)),
    ] {
        let body = json!({ "permission": wire });
        let request: UpdateWorkPermissionRequest = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(request.permission, permission);
        assert_eq!(serde_json::to_value(request).unwrap(), body);
    }
}

#[test]
fn work_permission_rejects_missing_and_invalid_values() {
    let missing = serde_json::from_value::<UpdateWorkPermissionRequest>(json!({})).unwrap_err();
    assert!(missing.to_string().contains("missing field `permission`"));

    for wire in [
        json!("default"),
        json!("invalid"),
        json!(true),
        json!(1),
        json!({}),
        json!([]),
    ] {
        let body = json!({ "permission": wire });
        assert!(
            serde_json::from_value::<UpdateWorkPermissionRequest>(body.clone()).is_err(),
            "accepted {body}"
        );
    }
}

#[test]
fn work_permission_binding_requires_a_nullable_policy() {
    let binding = UpdateWorkPermissionRequest::export_to_string(&ts_rs::Config::from_env()).unwrap();
    assert!(
        binding.contains("permission: import('./PermissionPolicy').PermissionPolicy | null,"),
        "unexpected binding: {binding}"
    );
}
