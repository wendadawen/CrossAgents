use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

pub(super) const LOCAL_HOST_ID: &str = "local";

pub(super) fn default_local_id() -> String {
    LOCAL_HOST_ID.to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub(super) host: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "via", rename_all = "lowercase")]
pub(super) enum Route {
    Link { link: Link },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Link {
    pub endpoint: String,
    pub relay: Option<String>,
    #[serde(default, alias = "customRelay")]
    pub custom_relay: bool,
    #[serde(default)]
    pub addrs: Vec<SocketAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub(super) target: Target,
    #[serde(flatten)]
    pub(super) route: Route,
    pub(super) device_name: String,
    pub(super) device_id: String,
    pub(super) paired_at: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct SavedV1 {
    pub remote: bool,
    pub pairing: Option<Pairing>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct SavedHost {
    pub id: String,
    #[serde(default)]
    pub alias: Option<String>,
    pub pairing: Pairing,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Saved {
    #[serde(default = "default_local_id")]
    pub active_host_id: String,
    #[serde(default)]
    pub local_alias: Option<String>,
    #[serde(default)]
    pub hosts: Vec<SavedHost>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            active_host_id: default_local_id(),
            local_alias: None,
            hosts: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    pub(super) status: &'static str,
    pub(super) local_port: Option<u16>,
    pub(super) reason: Option<String>,
    pub(super) stopped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<&'static str>,
}

impl Tunnel {
    pub(super) fn connecting() -> Self {
        Self {
            status: "connecting",
            local_port: None,
            reason: None,
            stopped: false,
            path: None,
        }
    }

    pub(super) fn offline(reason: String, stopped: bool) -> Self {
        Self {
            status: "offline",
            reason: Some(reason),
            stopped,
            ..Self::connecting()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSummary {
    pub(super) id: String,
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) raw_host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) os: Option<&'static str>,
    pub(super) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) rtt_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) stopped: Option<bool>,
    pub(super) waiting_count: u32,
    pub(super) running_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) via: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) paired_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub(super) mode: &'static str,
    pub(super) bundled_hub: bool,
    pub(super) active_host_id: String,
    pub(super) hosts: Vec<HostSummary>,
    pub(super) default_device_name: String,
    pub(super) remote: Option<Pairing>,
    pub(super) tunnel: Option<Tunnel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) revoked_notice: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct DevicePayload {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(super) struct IssuedPayload {
    pub device: DevicePayload,
    pub token: String,
}

#[derive(Deserialize)]
pub(super) struct RedeemedPayload {
    #[serde(flatten)]
    pub issued: IssuedPayload,
    #[serde(flatten)]
    pub link: Link,
    pub host: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct LinkEventLine {
    pub event: String,
    pub port: Option<u64>,
    pub direct: Option<bool>,
}

#[derive(Serialize)]
pub(super) struct SetHubNameBody<'a> {
    pub name: &'a str,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct HubMachinePayload {
    pub os: Option<String>,
    pub hostname: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct HubActivitySummaryPayload {
    pub waiting_count: u32,
    pub running_count: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct HubInfoPayload {
    pub machine: Option<HubMachinePayload>,
    pub summary: Option<HubActivitySummaryPayload>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct QuestionsPayload {
    pub items: Vec<HumanItemPayload>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct HumanItemPayload {
    pub id: String,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub action: Option<String>,
    pub run_id: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct RunsPayload {
    pub runs: Vec<RunPayload>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct RunPolicyPayload {
    pub plan_approval: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct RunConfigPayload {
    pub auto_approve: bool,
    pub policy: RunPolicyPayload,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum LandedState {
    Bool(bool),
    Details(LandedDetails),
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct LandedDetails {}

impl LandedState {
    pub(super) fn is_landed(&self) -> bool {
        match self {
            Self::Bool(landed) => *landed,
            Self::Details(_) => true,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct RunPayload {
    pub id: String,
    pub status: String,
    pub config: RunConfigPayload,
    pub landed: Option<LandedState>,
    pub in_place: bool,
    pub nothing_to_land: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct AgentsPayload {
    pub agents: Vec<AgentPayload>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct AgentPayload {
    pub status: String,
    pub archived_at: Option<String>,
}
