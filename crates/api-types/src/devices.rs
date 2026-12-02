use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crossagents_core::{Device, DeviceKind, DeviceLevel, DeviceOs};

/// Issue a device credential; omitted kind and level default to client and write.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateDeviceRequest {
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub kind: Option<DeviceKind>,
    #[serde(default)]
    #[ts(optional)]
    pub level: Option<DeviceLevel>,
    /// The device's system, when the issuer knows it; the device's own requests report it
    /// later through `x-crossagents-client-os` either way.
    #[serde(default)]
    #[ts(optional)]
    pub os: Option<DeviceOs>,
}

/// The plaintext token appears only in this issuance response.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateDeviceResponse {
    pub device: Device,
    pub token: String,
}

/// Active and revoked device records, without credentials or hashes.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListDevicesResponse {
    pub devices: Vec<Device>,
}

/// `POST /v1/devices/{id}/level` (admin): promote or demote an active device's permission level.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetDeviceLevelRequest {
    pub level: DeviceLevel,
}

/// `POST /v1/devices/self/name`: a paired client updates its own display name on the hub.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RenameDeviceRequest {
    pub name: String,
}

/// `POST /v1/hub/name` (admin): rename the hub machine (empty resets to OS hostname).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetHubNameRequest {
    pub name: String,
}

/// `GET /v1/link`: the hub's built-in hole-punching entrance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkStatus {
    /// The person turned it on (it is kept across hub restarts).
    pub enabled: bool,
    /// `off`, `starting` (no relay yet), `online` (reachable), `failed` (see `error`).
    pub state: LinkState,
    /// The hub's endpoint id (its public key) while it runs.
    #[serde(default)]
    #[ts(optional)]
    pub endpoint: Option<String>,
    /// The relay the hub keeps a connection to, and whether that connection is up now.
    #[serde(default)]
    #[ts(optional)]
    pub relay: Option<String>,
    pub relay_connected: bool,
    /// A self-hosted relay used instead of n0's public ones.
    #[serde(default)]
    #[ts(optional)]
    pub custom_relay: Option<String>,
    /// The proxy the hub reaches the relay through (`host:port`, no password).
    #[serde(default)]
    #[ts(optional)]
    pub proxy: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub error: Option<String>,
    /// Live reachable direct addresses (`IP:port`) on the local network.
    #[serde(default)]
    pub addrs: Vec<String>,
    /// Pairing codes made and not used or expired yet.
    pub pending_invites: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LinkState {
    Off,
    Starting,
    Online,
    Failed,
}

/// `POST /v1/link` (admin): turn the entrance on or off, and choose the relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetLinkRequest {
    pub enabled: bool,
    /// A self-hosted relay (`https://relay.example.com`); empty or missing: n0's public relays.
    #[serde(default)]
    #[ts(optional)]
    pub relay: Option<String>,
}

/// `POST /v1/link/invites` (admin): optional parameters for a one-time pairing code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateLinkInviteRequest {
    /// Device level granted when this pairing code is redeemed (defaults to `write`).
    #[serde(default)]
    #[ts(optional)]
    pub level: Option<DeviceLevel>,
}

/// `POST /v1/link/invites` (admin): a one-time pairing code. Whoever has it can pair one
/// client device until it expires; it is shown only in this response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkInvite {
    pub code: String,
    pub expires_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub level: Option<DeviceLevel>,
}

pub const API_VERSION: &str = "v2";

/// Entry points this hub has: the GUI hides what a hub does not list
/// (`apps/gui/src/lib/features.ts`). Names are stable ids.
pub const FEATURES: [&str; 5] = ["git", "work", "apply", "devices", "link"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
/// `GET /v1/health`: answers without a token, so it says as little as possible. Version,
/// uptime and pid are behind the token, in `HubInfo` (`GET /v1/info`).
pub struct HealthResponse {
    /// Always `"ok"` when the hub answers.
    pub status: String,
    /// The API version, so a client can tell an incompatible hub apart from a silent one.
    pub api: String,
}

/// Authoritative activity counts for the hub, computed from SQLite store state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HubActivitySummary {
    pub waiting_count: u32,
    pub running_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HubInfo {
    /// Stable, globally unique identifier persisted in `<home>/machine.json` for host deduplication
    /// and self-pairing prevention.
    pub hub_id: String,
    pub version: String,
    /// The commit the hub was built from (`d5011e4`), when it was built in a git checkout.
    #[serde(default)]
    #[ts(optional)]
    pub commit: Option<String>,
    /// Built without optimizations (`cargo build`), i.e. a development build.
    #[serde(default)]
    pub debug: bool,
    pub api: String,
    pub pid: u32,
    pub home: String,
    pub started_at: DateTime<Utc>,
    /// The `FEATURES` this build has.
    #[serde(default)]
    pub features: Vec<String>,
    /// The machine the hub runs on.
    #[serde(default)]
    #[ts(optional)]
    pub machine: Option<HubMachine>,
    /// Set when this start found data of an older format and moved it away: the notice for the
    /// GUI (「旧版数据已移到 <路径>，账号要重新登录」).
    #[serde(default)]
    #[ts(optional)]
    pub fresh_start: Option<String>,
    /// Authoritative waiting/running counts for this hub (single source of truth).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<HubActivitySummary>,
}

/// The hub's own machine, as `/v1/info` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HubMachine {
    pub os: DeviceOs,
    /// The machine's host name; empty when it could not be read.
    pub hostname: String,
}
