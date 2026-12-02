use std::sync::{OnceLock, Weak};

use chrono::Utc;
use crossagents_core::{AgentStatus, EventBus, EventKind};

use super::{Accounts, AgentStopper, Observation, RiskRecords, account_of};

impl Accounts {
    /// Marks the account as out of quota now (an agent on it was refused).
    pub(crate) fn mark_reached(&self, id: &str, why: &str) {
        let mut observed = self
            .observed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut limits = observed
            .get(id)
            .map(|o| o.limits.clone())
            .unwrap_or_default();
        let top_group = observed.get(id).and_then(|o| o.top_group.clone());
        limits.reached = Some(why.to_owned());
        observed.insert(
            id.to_owned(),
            Observation {
                at: Utc::now(),
                limits,
                top_group,
                refusal: Some(why.to_owned()),
            },
        );
    }

    /// Why the account is paused for risk, if it is: the note a person reads.
    pub(crate) fn risk_reason(&self, id: &str) -> Option<String> {
        self.risk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .filter(|health| health.is_paused())
            .and_then(|health| health.pause_reason.clone())
    }

    /// Whether the account paused itself on a risk signal.
    pub(crate) fn is_at_risk(&self, id: &str) -> bool {
        self.risk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .is_some_and(crossagents_core::Health::is_paused)
    }

    /// Why a session on the account is held until a person confirms the exit country
    /// change, if one is pending: the reason the GUI shows.
    pub(crate) fn egress_block(&self, id: &str) -> Option<String> {
        self.egress_blocks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// Records one risk signal for the account and pauses it when
    /// [`crossagents_orchestrator::risk`] says the threshold is crossed. A paused account
    /// stops its agents and is never retried; this returns the reason on the call that
    /// tripped it, `None` otherwise.
    pub(crate) async fn record_risk(
        &self,
        id: &str,
        signal: crossagents_orchestrator::risk::Signal,
    ) -> Option<String> {
        record_risk_signal(&self.bus, &self.risk, &self.stopper, id, signal).await
    }

    /// A person re-arms the account by hand; nothing else clears a risk pause. The signals
    /// counted so far go with it, and so does the last read: the next one is fresh, so what
    /// the person sees after re-arming is the account as it is now. Returns whether it was
    /// paused.
    pub(crate) async fn clear_risk(&self, id: &str) -> bool {
        let was = self
            .risk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
            .is_some_and(|h| h.is_paused());
        self.statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
        self.refresh_attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
        let _ = self
            .bus
            .publish(EventKind::AccountQuotaUpdated { id: id.to_owned() })
            .await;
        was
    }
}

/// Counts one risk signal and, when it trips, pauses the account and stops its agents. Free
/// of `Accounts` so a spawned status read can call it too.
pub(super) async fn record_risk_signal(
    bus: &EventBus,
    risk: &RiskRecords,
    stopper: &OnceLock<Weak<dyn AgentStopper>>,
    id: &str,
    signal: crossagents_orchestrator::risk::Signal,
) -> Option<String> {
    let tripped = {
        let mut risk = risk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let health = risk.entry(id.to_owned()).or_default();
        crossagents_orchestrator::risk::record(health, Utc::now(), signal)
    };
    if let Some(reason) = &tripped {
        pause_and_stop(bus, risk, stopper, id, reason).await;
    }
    tripped
}

/// Pauses the account and stops every agent bound to it (including live `Runtime` sessions
/// when wired via `stopper`, falling back to store status updates otherwise).
async fn pause_and_stop(
    bus: &EventBus,
    risk: &RiskRecords,
    stopper: &OnceLock<Weak<dyn AgentStopper>>,
    id: &str,
    why: &str,
) {
    {
        let mut risk = risk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let health = risk.entry(id.to_owned()).or_default();
        health.pause(Utc::now(), why.to_owned());
    }
    let Ok(agents) = bus.store().list_agents().await else {
        return;
    };
    let live_stopper = stopper.get().and_then(Weak::upgrade);
    for agent in agents {
        if account_of(&agent).as_deref() != Some(id) || agent.status == AgentStatus::Stopped {
            continue;
        }
        if let Some(stopper) = &live_stopper
            && stopper.stop_agent(agent.id).await.is_ok()
        {
            continue;
        }
        if bus
            .store()
            .update_agent_status(agent.id, AgentStatus::Stopped)
            .await
            .is_ok()
        {
            let _ = bus
                .publish(EventKind::AgentStatusChanged {
                    id: agent.id,
                    from: agent.status,
                    to: AgentStatus::Stopped,
                })
                .await;
        }
    }
}
