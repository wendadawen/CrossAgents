//! Actual Hub MCP requests and executions. The event ledger is the durable authority;
//! admission and observations never replay the business handler.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use crossagents_core::exec::ExecutionId;
use crossagents_core::tool_lifecycle::{
    LifecycleRecord, McpExecutionKey, McpRequestId, McpRequestKey, MergeResult, ToolLifecycle,
    ToolOutcome, UnknownEvidence,
};
use crossagents_core::{Agent, AgentId, CoreError, EventBus, EventKind};
use crossagents_orchestrator::Orchestrator;
use futures::FutureExt;
use serde_json::Value;
use tokio::sync::{Mutex, RwLock, oneshot};
use tokio_util::sync::CancellationToken;

struct Receipt {
    request: LifecycleRecord<McpRequestKey>,
    tool: Option<String>,
    execution: Option<LifecycleRecord<McpExecutionKey>>,
    disconnected: bool,
}

type Receipts = HashMap<(AgentId, McpRequestId), Receipt>;
type CallResult = (Result<Value, CoreError>, ToolOutcome);

pub(crate) struct McpEvidence {
    bus: Arc<EventBus>,
    /// The Hub holds the single-instance home lock. Serialize admission, event append
    /// and projection so two requests cannot claim a key before its durable start.
    receipts: Mutex<Receipts>,
    shutdown: CancellationToken,
    /// Wait for detached tasks to settle before the Hub releases its home lock/store.
    tasks: RwLock<()>,
}

impl McpEvidence {
    pub(crate) async fn open(
        bus: Arc<EventBus>,
        shutdown: CancellationToken,
    ) -> Result<Arc<Self>, CoreError> {
        let mut receipts = Receipts::new();
        let mut after = 0;
        loop {
            let events = bus.store().mcp_events(after, 1000).await?;
            let Some(last) = events.last() else { break };
            after = last.seq;
            for event in events {
                apply(&mut receipts, &event.kind)?;
            }
        }
        let evidence = Arc::new(Self {
            bus,
            receipts: Mutex::new(receipts),
            shutdown,
            tasks: RwLock::new(()),
        });
        // The previous Hub cannot confirm more work. Settle open records before
        // serving requests. Never resubmit a handler or assume it did not run.
        let unfinished = {
            let receipts = evidence.receipts.lock().await;
            receipts
                .values()
                .filter(|receipt| {
                    !is_terminal(receipt.request.lifecycle())
                        || receipt
                            .execution
                            .as_ref()
                            .is_some_and(|record| !is_terminal(record.lifecycle()))
                })
                .map(|receipt| receipt.request.key().clone())
                .collect::<Vec<_>>()
        };
        for key in unfinished {
            evidence
                .finish(&key, unknown(UnknownEvidence::HubRestart))
                .await?;
        }
        Ok(evidence)
    }

    pub(crate) async fn drain(&self) {
        self.shutdown.cancel();
        let _guard = self.tasks.write().await;
    }

    /// Own this request in a detached task. A tool may legally retire its own
    /// caller, or the caller can close the stdio/HTTP connection at any time.
    pub(crate) async fn call(
        self: &Arc<Self>,
        orchestrator: Arc<Orchestrator>,
        agent: Agent,
        key: McpRequestKey,
        name: String,
        input: Value,
    ) -> CallResult {
        let (mut reply, receive) = oneshot::channel();
        let evidence = self.clone();
        tokio::spawn(async move {
            let _task = evidence.tasks.read().await;
            if evidence.shutdown.is_cancelled() {
                let _ = reply.send(unconfirmed("Hub is stopping"));
                return;
            }
            let tool = Orchestrator::canonical_tool_name(&name).map(str::to_owned);
            match evidence.claim(&key, tool).await {
                Ok(true) => {}
                Ok(false) => {
                    let _ = reply.send((
                        Err(CoreError::OutcomeUnknown(
                            "MCP request id was already used; the result is not replayed".into(),
                        )),
                        unknown(UnknownEvidence::McpOutcomeUnconfirmed),
                    ));
                    return;
                }
                Err(_) => {
                    let _ = reply.send(unconfirmed("MCP request could not be recorded"));
                    return;
                }
            }
            let admission = AssertUnwindSafe(orchestrator.admit_tool(&agent, &name))
                .catch_unwind()
                .await;
            let (result, outcome) = match admission {
                Err(_) => unconfirmed("MCP admission ended without an outcome"),
                Ok(Err((error, outcome))) => (Err(error), outcome),
                Ok(Ok(admitted)) => {
                    if evidence.start(&key, admitted.name()).await.is_err() {
                        let _ =
                            reply.send(unconfirmed("MCP execution start could not be recorded"));
                        return;
                    }
                    let dispatch = AssertUnwindSafe(admitted.execute(input)).catch_unwind();
                    tokio::pin!(dispatch);
                    let observed = tokio::select! {
                        biased;
                        result = &mut dispatch => result,
                        _ = reply.closed() => {
                            if evidence.disconnect(&key).await.is_err() {
                                tracing::warn!("cannot persist MCP caller disconnect");
                            }
                            tokio::select! {
                                biased;
                                result = &mut dispatch => result,
                                _ = evidence.shutdown.cancelled() => Ok(unconfirmed("Hub stopped during MCP execution")),
                            }
                        }
                        _ = evidence.shutdown.cancelled() => Ok(unconfirmed("Hub stopped during MCP execution")),
                    };
                    observed
                        .unwrap_or_else(|_| unconfirmed("MCP execution ended without an outcome"))
                }
            };
            // If both the dispatch and disconnect became ready together, the tool result
            // still belongs to the execution, with an independent caller observation.
            if reply.is_closed() && evidence.disconnect(&key).await.is_err() {
                tracing::warn!("cannot persist MCP caller disconnect");
            }
            let result = match evidence.finish(&key, outcome).await {
                Ok(()) => (result, outcome),
                Err(_) => unconfirmed("MCP execution outcome could not be persisted"),
            };
            if reply.send(result).is_err() && evidence.disconnect(&key).await.is_err() {
                tracing::warn!("cannot persist MCP caller disconnect");
            }
        });
        receive
            .await
            .unwrap_or_else(|_| unconfirmed("MCP execution ended without an outcome"))
    }

    async fn claim(&self, key: &McpRequestKey, tool: Option<String>) -> Result<bool, CoreError> {
        let mut receipts = self.receipts.lock().await;
        if receipts.contains_key(&identity(key)) {
            return Ok(false);
        }
        let event = EventKind::AgentMcpRequest {
            key: key.clone(),
            tool,
            lifecycle: ToolLifecycle::Pending,
        };
        // Reserve in memory even if the commit acknowledgement is lost. A retry must
        // fail closed for the rest of this Hub's lifetime.
        apply(&mut receipts, &event)?;
        self.bus.publish(event).await?;
        Ok(true)
    }

    async fn start(&self, request: &McpRequestKey, tool: &str) -> Result<(), CoreError> {
        let mut receipts = self.receipts.lock().await;
        let key = McpExecutionKey {
            request: request.clone(),
            execution_id: ExecutionId::new(),
        };
        let event = EventKind::AgentMcpExecution {
            key,
            tool: tool.to_owned(),
            lifecycle: ToolLifecycle::Running,
        };
        // Never execute until the append is confirmed. An ambiguous commit leaves
        // a pending request which is settled by the next Hub, without invoking it.
        self.bus.publish(event.clone()).await?;
        apply(&mut receipts, &event)
    }

    async fn disconnect(&self, key: &McpRequestKey) -> Result<(), CoreError> {
        let mut receipts = self.receipts.lock().await;
        let receipt = receipt_for(&receipts, key)?;
        if receipt.disconnected {
            return Ok(());
        }
        let event = EventKind::AgentMcpCallerDisconnected { key: key.clone() };
        // Do not attempt a second append if its acknowledgement is lost.
        apply(&mut receipts, &event)?;
        self.bus.publish(event).await?;
        Ok(())
    }

    async fn finish(&self, key: &McpRequestKey, outcome: ToolOutcome) -> Result<(), CoreError> {
        let mut receipts = self.receipts.lock().await;
        let receipt = receipt_for(&receipts, key)?;
        if let Some(record) = receipt
            .execution
            .as_ref()
            .filter(|record| !is_terminal(record.lifecycle()))
        {
            let event = EventKind::AgentMcpExecution {
                key: record.key().clone(),
                tool: receipt.tool.clone().ok_or_else(invalid)?,
                lifecycle: ToolLifecycle::Terminal { outcome },
            };
            self.bus.publish(event.clone()).await?;
            apply(&mut receipts, &event)?;
        }
        let receipt = receipt_for(&receipts, key)?;
        if !is_terminal(receipt.request.lifecycle()) {
            let outcome = if receipt.disconnected {
                unknown(UnknownEvidence::McpTransportLost)
            } else {
                outcome
            };
            let event = EventKind::AgentMcpRequest {
                key: key.clone(),
                tool: receipt.tool.clone(),
                lifecycle: ToolLifecycle::Terminal { outcome },
            };
            self.bus.publish(event.clone()).await?;
            apply(&mut receipts, &event)?;
        }
        Ok(())
    }
}

fn identity(key: &McpRequestKey) -> (AgentId, McpRequestId) {
    (key.agent_id, key.request_id)
}

fn receipt_for<'a>(receipts: &'a Receipts, key: &McpRequestKey) -> Result<&'a Receipt, CoreError> {
    receipts
        .get(&identity(key))
        .filter(|receipt| receipt.request.key() == key)
        .ok_or_else(invalid)
}

fn is_terminal(lifecycle: &ToolLifecycle) -> bool {
    matches!(lifecycle, ToolLifecycle::Terminal { .. })
}

fn unknown(evidence: UnknownEvidence) -> ToolOutcome {
    ToolOutcome::Unknown { evidence }
}

fn unconfirmed(message: &str) -> CallResult {
    (
        Err(CoreError::OutcomeUnknown(message.to_owned())),
        unknown(UnknownEvidence::McpExecutionLost),
    )
}

fn invalid() -> CoreError {
    CoreError::Storage("inconsistent persisted MCP evidence".into())
}

fn apply(receipts: &mut Receipts, event: &EventKind) -> Result<(), CoreError> {
    match event {
        EventKind::AgentMcpRequest {
            key,
            tool,
            lifecycle,
        } => match receipts.get_mut(&identity(key)) {
            None if *lifecycle == ToolLifecycle::Pending => {
                receipts.insert(
                    identity(key),
                    Receipt {
                        request: LifecycleRecord::new(key.clone(), *lifecycle),
                        tool: tool.clone(),
                        execution: None,
                        disconnected: false,
                    },
                );
            }
            Some(receipt) if receipt.tool == *tool => {
                if is_terminal(receipt.request.lifecycle())
                    || receipt
                        .execution
                        .as_ref()
                        .is_some_and(|record| !is_terminal(record.lifecycle()))
                {
                    return Err(invalid());
                }
                if receipt.request.observe(key, *lifecycle) != MergeResult::Applied {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        },
        EventKind::AgentMcpExecution {
            key,
            tool,
            lifecycle,
        } => {
            let receipt = receipts
                .get_mut(&identity(&key.request))
                .ok_or_else(invalid)?;
            if receipt.request.key() != &key.request || receipt.tool.as_ref() != Some(tool) {
                return Err(invalid());
            }
            match &mut receipt.execution {
                None if *lifecycle == ToolLifecycle::Running
                    && !is_terminal(receipt.request.lifecycle()) =>
                {
                    receipt.execution = Some(LifecycleRecord::new(key.clone(), *lifecycle));
                }
                Some(record) => {
                    if is_terminal(record.lifecycle()) {
                        return Err(invalid());
                    }
                    if record.observe(key, *lifecycle) != MergeResult::Applied {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            }
        }
        EventKind::AgentMcpCallerDisconnected { key } => {
            let receipt = receipts.get_mut(&identity(key)).ok_or_else(invalid)?;
            if receipt.request.key() != key || receipt.disconnected {
                return Err(invalid());
            }
            receipt.disconnected = true;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crossagents_store_sqlite::SqliteStore;

    use super::*;

    #[tokio::test]
    async fn inconsistent_registry_cannot_append_a_terminal_receipt() {
        let bus = Arc::new(EventBus::new(Arc::new(
            SqliteStore::open_in_memory().await.unwrap(),
        )));
        let evidence = McpEvidence::open(bus.clone(), CancellationToken::new())
            .await
            .unwrap();
        let key = McpRequestKey {
            agent_id: AgentId::new(),
            session_instance_id: None,
            request_id: McpRequestId::new(),
        };
        let outcome = unknown(UnknownEvidence::HubRestart);
        assert!(matches!(
            evidence.disconnect(&key).await,
            Err(CoreError::Storage(_))
        ));
        assert!(matches!(
            evidence.finish(&key, outcome).await,
            Err(CoreError::Storage(_))
        ));

        evidence.receipts.lock().await.insert(
            identity(&key),
            Receipt {
                request: LifecycleRecord::new(key.clone(), ToolLifecycle::Pending),
                tool: None,
                execution: Some(LifecycleRecord::new(
                    McpExecutionKey {
                        request: key.clone(),
                        execution_id: ExecutionId::new(),
                    },
                    ToolLifecycle::Running,
                )),
                disconnected: false,
            },
        );
        assert!(matches!(
            evidence.finish(&key, outcome).await,
            Err(CoreError::Storage(_))
        ));
        assert!(bus.store().mcp_events(0, 10).await.unwrap().is_empty());
    }
}
