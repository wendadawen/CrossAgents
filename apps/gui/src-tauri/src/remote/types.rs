use std::net::SocketAddr;

use reqwest::Url;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    pub(super) host: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "via", rename_all = "lowercase")]
pub(super) enum Route {
    Link { link: Link },
    Direct { url: String },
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
pub(super) struct Pairing {
    pub(super) target: Target,
    #[serde(flatten)]
    pub(super) route: Route,
    pub(super) device_name: String,
    pub(super) device_id: String,
    pub(super) paired_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct SavedHost {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_id: Option<String>,
    pub pairing: Pairing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Saved {
    #[serde(default)]
    pub active_host_id: String,
    #[serde(default)]
    pub client_name: String,
    #[serde(default)]
    pub hosts: Vec<SavedHost>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tunnel {
    pub(super) status: &'static str,
    pub(super) base_url: Option<Url>,
    pub(super) reason: Option<String>,
    pub(super) stopped: bool,
    pub(super) path: Option<&'static str>,
}

impl Tunnel {
    pub(super) fn connecting() -> Self {
        Self {
            status: "connecting",
            base_url: None,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) hub_id: Option<String>,
    pub(super) name: String,
    pub(super) raw_host: String,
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
    pub(super) via: &'static str,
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
    pub(super) active_host_id: String,
    pub(super) hosts: Vec<HostSummary>,
    pub(super) client_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) revoked_notice: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct DevicePayload {
    pub id: String,
    pub name: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub level: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct IssuedPayload {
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

#[derive(Serialize)]
pub(super) struct RenameDeviceBody<'a> {
    pub name: &'a str,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct HubMachinePayload {
    pub os: Option<String>,
    pub hostname: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct HubActivitySummaryPayload {
    pub waiting_count: u32,
    pub running_count: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct HubInfoPayload {
    pub hub_id: Option<String>,
    pub machine: Option<HubMachinePayload>,
    pub summary: Option<HubActivitySummaryPayload>,
}
