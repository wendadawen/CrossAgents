use super::*;
use crate::exec::{
    Completion, ExecutionId, ExecutionOutcome, ExecutionReceipt, RootExit, TreeDisposition,
};
use crate::{AgentId, DriverKind, MessageId, PermissionDecision};

fn call_key() -> ToolCallKey {
    ToolCallKey {
        agent_id: AgentId::new(),
        session_instance_id: SessionInstanceId::new(),
        message_id: MessageId::new(),
        vendor_call_id: "item-1".into(),
    }
}

fn unknown() -> ToolLifecycle {
    ToolLifecycle::Terminal {
        outcome: ToolOutcome::Unknown {
            evidence: UnknownEvidence::TurnEndedWithoutCompletion,
        },
    }
}

fn succeeded() -> ToolLifecycle {
    ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::VendorCompleted {
                driver: DriverKind::CodexNative,
            },
        },
    }
}

#[test]
fn lifecycle_is_scoped_and_monotonic() {
    let key = call_key();
    let mut record = ToolCallLifecycle::new(key.clone(), ToolLifecycle::Pending);
    assert_eq!(
        record.observe(&key, ToolLifecycle::Running),
        MergeResult::Applied
    );
    assert_eq!(
        record.observe(&key, ToolLifecycle::Pending),
        MergeResult::Stale
    );
    assert_eq!(record.observe(&key, unknown()), MergeResult::Applied);
    assert_eq!(record.observe(&key, unknown()), MergeResult::Duplicate);

    let other_turn = ToolCallKey {
        message_id: MessageId::new(),
        ..key.clone()
    };
    let other_session = ToolCallKey {
        session_instance_id: SessionInstanceId::new(),
        ..key.clone()
    };
    let other_agent = ToolCallKey {
        agent_id: AgentId::new(),
        ..key.clone()
    };
    let other_call = ToolCallKey {
        vendor_call_id: "item-2".into(),
        ..key.clone()
    };
    for other in [other_turn, other_session, other_agent, other_call] {
        assert_eq!(
            record.observe(&other, succeeded()),
            MergeResult::IdentityMismatch
        );
    }
    assert_eq!(record.lifecycle(), &unknown());
    assert_eq!(
        record.observe(&key, ToolLifecycle::Running),
        MergeResult::Stale
    );
    assert_eq!(record.observe(&key, succeeded()), MergeResult::Applied);
    assert_eq!(record.observe(&key, succeeded()), MergeResult::Duplicate);
    assert_eq!(record.observe(&key, unknown()), MergeResult::Stale);
    let failed = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Failed {
            evidence: FailureEvidence::VendorFailed {
                driver: DriverKind::CodexNative,
            },
        },
    };
    assert_eq!(record.observe(&key, failed), MergeResult::Conflict);
    assert_eq!(record.lifecycle(), &succeeded());
}

#[test]
fn independent_execution_identity_and_explicit_correlation() {
    let call = call_key();
    let request = McpRequestKey {
        agent_id: call.agent_id,
        session_instance_id: Some(call.session_instance_id),
        request_id: McpRequestId::new(),
    };
    let execution = McpExecutionKey {
        request: request.clone(),
        execution_id: ExecutionId::new(),
    };
    let mut record = McpExecutionLifecycle::new(execution.clone(), ToolLifecycle::Running);
    let terminal = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::McpResult,
        },
    };
    let other_execution = McpExecutionKey {
        execution_id: ExecutionId::new(),
        ..execution.clone()
    };
    assert_eq!(
        record.observe(&other_execution, terminal),
        MergeResult::IdentityMismatch
    );
    assert_eq!(record.observe(&execution, terminal), MergeResult::Applied);
    assert_eq!(record.lifecycle(), &terminal);

    let link =
        ProtocolToolCallLink::from_protocol(call.clone(), RelatedRequest::Mcp(request.clone()));
    let link = link.unwrap();
    let mut json = serde_json::to_value(&link).unwrap();
    assert_eq!(
        serde_json::from_value::<ProtocolToolCallLink>(json.clone()).unwrap(),
        link
    );
    json["call"]["session_instance_id"] = serde_json::to_value(SessionInstanceId::new()).unwrap();
    assert!(serde_json::from_value::<ProtocolToolCallLink>(json).is_err());
    let unrelated = McpRequestKey {
        session_instance_id: None,
        ..request
    };
    assert!(
        ProtocolToolCallLink::from_protocol(call.clone(), RelatedRequest::Mcp(unrelated)).is_none()
    );
    let approval = ApprovalKey {
        agent_id: call.agent_id,
        session_instance_id: call.session_instance_id,
        message_id: Some(MessageId::new()),
        request_id: ApprovalRequestId::new(),
    };
    assert!(
        ProtocolToolCallLink::from_protocol(call, RelatedRequest::Approval(approval)).is_none()
    );
}

#[test]
fn approval_resolution_and_delivery_are_independent_and_monotonic() {
    let call = call_key();
    let key = ApprovalKey {
        agent_id: call.agent_id,
        session_instance_id: call.session_instance_id,
        message_id: Some(call.message_id),
        request_id: ApprovalRequestId::new(),
    };
    let mut receipt = ApprovalReceipt::new(key.clone());
    let expired = ApprovalResolution::Denied {
        reason: ApprovalDenialReason::Expired,
    };
    let allow = ApprovalResolution::Allowed {
        reason: ApprovalGrantReason::Human,
        scope: ApprovalScope::Once,
    };
    let other = ApprovalKey {
        request_id: ApprovalRequestId::new(),
        ..key.clone()
    };
    assert_eq!(
        receipt.record_resolution(&other, allow),
        MergeResult::IdentityMismatch
    );
    let lost = ApprovalResolution::Unknown {
        reason: ApprovalUnknownReason::ResolutionLost,
    };
    assert_eq!(receipt.record_resolution(&key, lost), MergeResult::Applied);
    assert_eq!(
        receipt.record_resolution(&key, expired),
        MergeResult::Applied
    );
    assert_eq!(receipt.record_resolution(&key, lost), MergeResult::Stale);
    assert_eq!(
        receipt.record_resolution(&key, expired),
        MergeResult::Duplicate
    );
    assert_eq!(
        receipt.record_resolution(&key, allow),
        MergeResult::Conflict
    );
    assert_eq!(receipt.resolution(), Some(expired));
    assert_eq!(receipt.delivery(), None);

    let written = ApprovalDelivery {
        action: PermissionDecision::Deny,
        evidence: DeliveryEvidence::Written,
    };
    let queued = ApprovalDelivery {
        evidence: DeliveryEvidence::Queued,
        ..written
    };
    let unknown = ApprovalDelivery {
        evidence: DeliveryEvidence::Unknown {
            reason: DeliveryUnknownReason::Disconnected,
        },
        ..written
    };
    let acknowledged = ApprovalDelivery {
        evidence: DeliveryEvidence::Acknowledged,
        ..written
    };
    assert_eq!(
        receipt.record_delivery(&other, written),
        MergeResult::IdentityMismatch
    );
    assert_eq!(receipt.record_delivery(&key, queued), MergeResult::Applied);
    assert_eq!(receipt.record_delivery(&key, unknown), MergeResult::Applied);
    assert_eq!(receipt.record_delivery(&key, written), MergeResult::Applied);
    assert_eq!(receipt.record_delivery(&key, unknown), MergeResult::Stale);
    assert_eq!(
        receipt.record_delivery(&key, acknowledged),
        MergeResult::Applied
    );
    assert_eq!(receipt.record_delivery(&key, written), MergeResult::Stale);
    let failed = ApprovalDelivery {
        evidence: DeliveryEvidence::WriteFailed {
            reason: DeliveryFailureReason::DisconnectedBeforeWrite,
        },
        ..written
    };
    assert_eq!(receipt.record_delivery(&key, failed), MergeResult::Conflict);
    assert_eq!(receipt.delivery(), Some(acknowledged));
    assert_eq!(receipt.resolution(), Some(expired));
    let mut out_of_order = ApprovalReceipt::new(key.clone());
    assert_eq!(
        out_of_order.record_delivery(&key, acknowledged),
        MergeResult::Applied
    );
    assert_eq!(out_of_order.resolution(), None);
    assert_eq!(
        out_of_order.record_resolution(&key, expired),
        MergeResult::Applied
    );
    assert_eq!(out_of_order.delivery(), Some(acknowledged));
}

#[test]
fn terminal_evidence_survives_serialization() {
    let record = ToolCallLifecycle::new(call_key(), succeeded());
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["lifecycle"]["state"], "terminal");
    assert_eq!(json["lifecycle"]["outcome"]["kind"], "succeeded");
    assert_eq!(
        serde_json::from_value::<ToolCallLifecycle>(json).unwrap(),
        record
    );
}

#[test]
fn executor_receipt_and_lifecycle_share_execution_identity() {
    let receipt = ExecutionReceipt::new(ExecutionOutcome::Started {
        pid: Some(1),
        root: RootExit::Exited { code: 0 },
        tree: TreeDisposition::Empty,
        completion: Completion::Finished,
    });
    let mut record = ExecutionLifecycle::new(receipt.id, ToolLifecycle::Running);
    let terminal = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::ExecutorExitZero,
        },
    };
    assert_eq!(record.observe(&receipt.id, terminal), MergeResult::Applied);
    assert_eq!(record.key(), &receipt.id);
    assert_eq!(record.lifecycle(), &terminal);
}

#[test]
fn same_shell_code_does_not_imply_same_execution_outcome() {
    use std::num::NonZeroI32;

    let lock_timeout = ToolOutcome::Failed {
        evidence: FailureEvidence::Executor {
            reason: ExecutorFailureReason::LockTimeout,
        },
    };
    let process_exit = ToolOutcome::Failed {
        evidence: FailureEvidence::Executor {
            reason: ExecutorFailureReason::Exited {
                code: NonZeroI32::new(75).unwrap(),
            },
        },
    };
    assert_ne!(lock_timeout, process_exit);
    for outcome in [lock_timeout, process_exit] {
        let key = ExecutionId::new();
        let mut record = ExecutionLifecycle::new(key, unknown());
        assert_eq!(
            record.observe(&key, ToolLifecycle::Terminal { outcome }),
            MergeResult::Applied
        );
        assert_eq!(record.observe(&key, unknown()), MergeResult::Stale);
    }
}
