use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

use regex::Regex;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, ipc::Channel};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

use crate::Hub;

const LOCAL_HOST_ID: &str = "local";
const POLL_INTERVAL: Duration = Duration::from_secs(6);
const POLL_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    host: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "via", rename_all = "lowercase")]
enum Route {
    Link { link: Link },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Link {
    endpoint: String,
    relay: Option<String>,
    #[serde(default)]
    #[serde(alias = "customRelay")]
    custom_relay: bool,
    #[serde(default)]
    addrs: Vec<std::net::SocketAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Pairing {
    target: Target,
    #[serde(flatten)]
    route: Route,
    device_name: String,
    device_id: String,
    paired_at: String,
}

#[derive(Clone, Deserialize)]
struct SavedV1 {
    remote: bool,
    pairing: Option<Pairing>,
    #[serde(default)]
    #[allow(dead_code)]
    share_node: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct SavedHost {
    id: String,
    #[serde(default)]
    alias: Option<String>,
    pairing: Pairing,
}

fn default_local_id() -> String {
    LOCAL_HOST_ID.to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Saved {
    #[serde(default = "default_local_id")]
    active_host_id: String,
    #[serde(default)]
    local_alias: Option<String>,
    #[serde(default)]
    hosts: Vec<SavedHost>,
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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Tunnel {
    status: &'static str,
    local_port: Option<u16>,
    reason: Option<String>,
    stopped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'static str>,
}

impl Tunnel {
    fn connecting() -> Self {
        Self {
            status: "connecting",
            local_port: None,
            reason: None,
            stopped: false,
            path: None,
        }
    }

    fn offline(reason: String, stopped: bool) -> Self {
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
    id: String,
    kind: &'static str,
    name: String,
    raw_host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    os: Option<&'static str>,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtt_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<bool>,
    waiting_count: u32,
    running_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paired_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    mode: &'static str,
    bundled_hub: bool,
    active_host_id: String,
    hosts: Vec<HostSummary>,
    default_device_name: String,
    remote: Option<Pairing>,
    tunnel: Option<Tunnel>,
    share_node: bool,
    node_status: Option<String>,
}

#[derive(Clone, Default)]
struct HostStats {
    os: Option<&'static str>,
    raw_host: Option<String>,
    rtt_ms: Option<u64>,
    waiting_count: u32,
    running_count: u32,
}

struct LocalRuntime {
    status: &'static str,
    reason: Option<String>,
    stats: HostStats,
    generation: u64,
    worker: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl Default for LocalRuntime {
    fn default() -> Self {
        Self {
            status: "connecting",
            reason: None,
            stats: HostStats {
                os: normalize_os(client_os()),
                raw_host: Some(default_device_name()),
                rtt_ms: None,
                waiting_count: 0,
                running_count: 0,
            },
            generation: 0,
            worker: None,
        }
    }
}

struct HostRuntime {
    tunnel: Tunnel,
    revoked: bool,
    token: Option<String>,
    stats: HostStats,
    generation: u64,
    worker: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl HostRuntime {
    fn connecting(generation: u64, worker: Option<tauri::async_runtime::JoinHandle<()>>) -> Self {
        Self {
            tunnel: Tunnel::connecting(),
            revoked: false,
            token: None,
            stats: HostStats::default(),
            generation,
            worker,
        }
    }
}

#[derive(Default)]
struct Runtime {
    saved: Saved,
    local: LocalRuntime,
    hosts: HashMap<String, HostRuntime>,
}

pub struct Remote {
    file: PathBuf,
    state: Mutex<Runtime>,
    actions: tokio::sync::Mutex<()>,
    active_switch_tx: tokio::sync::watch::Sender<u64>,
}

fn route_endpoint(route: &Route) -> &str {
    match route {
        Route::Link { link } => &link.endpoint,
    }
}

fn normalize_alias(alias: Option<&str>) -> Option<String> {
    alias
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn strip_mdns_suffix(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('.');
    loop {
        let lower = s.to_ascii_lowercase();
        if lower.ends_with(".local") {
            s = &s[..s.len() - ".local".len()];
        } else if lower.ends_with(".lan") {
            s = &s[..s.len() - ".lan".len()];
        } else {
            break;
        }
        s = s.trim_end_matches('.');
    }
    s.to_owned()
}

pub(crate) fn clean_host_name(alias: Option<&str>, raw_host: &str) -> String {
    if let Some(alias) = normalize_alias(alias) {
        return alias;
    }
    strip_mdns_suffix(raw_host)
}

fn normalize_os(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "darwin" | "mac" => Some("macos"),
        "windows" | "win32" | "win" => Some("windows"),
        "linux" => Some("linux"),
        _ => None,
    }
}

fn persist_saved(file: &Path, saved: &Saved) -> Result<(), String> {
    let persist = || -> Result<(), Box<dyn std::error::Error>> {
        let parent = file.parent().ok_or("missing app data directory")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temp, saved)?;
        temp.flush()?;
        temp.persist(file)?;
        Ok(())
    };
    persist().map_err(|err| format!("无法保存配对设置：{err}"))
}

fn normalize_saved(mut saved: Saved) -> Saved {
    saved.local_alias = normalize_alias(saved.local_alias.as_deref());
    for host in &mut saved.hosts {
        host.alias = normalize_alias(host.alias.as_deref());
    }
    if saved.active_host_id != LOCAL_HOST_ID
        && !saved.hosts.iter().any(|h| h.id == saved.active_host_id)
    {
        saved.active_host_id = default_local_id();
    }
    saved
}

fn migrate_v1(v1: SavedV1) -> Saved {
    match v1.pairing {
        Some(pairing) => {
            let id = pairing.device_id.clone();
            let active_host_id = if v1.remote {
                id.clone()
            } else {
                default_local_id()
            };
            Saved {
                active_host_id,
                local_alias: None,
                hosts: vec![SavedHost {
                    id,
                    alias: None,
                    pairing,
                }],
            }
        }
        None => Saved::default(),
    }
}

fn load_or_migrate_saved(v2_file: &Path, v1_file: &Path) -> Saved {
    if let Ok(bytes) = fs::read(v2_file)
        && let Ok(saved) = serde_json::from_slice::<Saved>(&bytes)
    {
        return normalize_saved(saved);
    }
    if let Ok(bytes) = fs::read(v1_file)
        && let Ok(v1) = serde_json::from_slice::<SavedV1>(&bytes)
    {
        let migrated = normalize_saved(migrate_v1(v1));
        let _ = persist_saved(v2_file, &migrated);
        return migrated;
    }
    Saved::default()
}

impl Remote {
    pub fn from_dir(dir: &Path) -> Self {
        let file = dir.join("remote-v2.json");
        let v1_file = dir.join("remote-v1.json");
        let saved = load_or_migrate_saved(&file, &v1_file);
        let (active_switch_tx, _) = tokio::sync::watch::channel(0u64);
        Self {
            file,
            state: Mutex::new(Runtime {
                saved,
                ..Default::default()
            }),
            actions: Default::default(),
            active_switch_tx,
        }
    }

    pub fn new(app: &AppHandle) -> tauri::Result<Self> {
        let dir = app.path().app_data_dir()?;
        Ok(Self::from_dir(&dir))
    }

    pub fn subscribe_active_switch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.active_switch_tx.subscribe()
    }

    fn notify_active_switch(&self) {
        self.active_switch_tx
            .send_modify(|counter| *counter = counter.wrapping_add(1));
    }

    pub fn start(app: &AppHandle) {
        let remote = app.state::<Self>();
        let mut state = remote.state.lock().expect("remote state");
        state.local.generation += 1;
        if let Some(worker) = state.local.worker.take() {
            worker.abort();
        }
        state.local.status = "connecting";
        state.local.reason = None;
        let local_gen = state.local.generation;
        let app_clone = app.clone();
        state.local.worker = Some(tauri::async_runtime::spawn(async move {
            poll_local_loop(app_clone, local_gen).await;
        }));

        let saved_hosts = state.saved.hosts.clone();
        let mut old_hosts = std::mem::take(&mut state.hosts);
        let mut prev_gens = HashMap::with_capacity(old_hosts.len());
        for (id, mut rt) in old_hosts.drain() {
            prev_gens.insert(id, rt.generation);
            if let Some(worker) = rt.worker.take() {
                worker.abort();
            }
        }
        for host in saved_hosts {
            let host_id = host.id.clone();
            let generation = prev_gens.get(&host_id).copied().unwrap_or(0).saturating_add(1);
            let app_clone = app.clone();
            let pairing = host.pairing.clone();
            let worker = tauri::async_runtime::spawn(async move {
                supervise(app_clone, host_id, pairing, generation).await;
            });
            state.hosts.insert(
                host.id,
                HostRuntime::connecting(generation, Some(worker)),
            );
        }
    }

    fn spawn_host_supervisor(&self, app: &AppHandle, host_id: &str, pairing: Pairing) {
        let mut state = self.state.lock().expect("remote state");
        let next_gen = state
            .hosts
            .get(host_id)
            .map_or(1, |rt| rt.generation.saturating_add(1));
        if let Some(mut old) = state.hosts.remove(host_id)
            && let Some(worker) = old.worker.take()
        {
            worker.abort();
        }
        let app_clone = app.clone();
        let id = host_id.to_owned();
        let worker = tauri::async_runtime::spawn(async move {
            supervise(app_clone, id, pairing, next_gen).await;
        });
        state.hosts.insert(
            host_id.to_owned(),
            HostRuntime::connecting(next_gen, Some(worker)),
        );
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().expect("remote state");
        state.local.generation += 1;
        if let Some(worker) = state.local.worker.take() {
            worker.abort();
        }
        for rt in state.hosts.values_mut() {
            rt.generation += 1;
            if let Some(worker) = rt.worker.take() {
                worker.abort();
            }
            rt.token = None;
            rt.tunnel = Tunnel::offline("已停止".into(), true);
        }
    }

    pub fn is_remote(&self) -> bool {
        let state = self.state.lock().expect("remote state");
        Self::resolved_active_host_id(&state.saved) != LOCAL_HOST_ID
    }

    fn resolved_active_host_id(saved: &Saved) -> &str {
        if saved.active_host_id != LOCAL_HOST_ID
            && saved.hosts.iter().any(|h| h.id == saved.active_host_id)
        {
            &saved.active_host_id
        } else {
            LOCAL_HOST_ID
        }
    }

    pub fn remote_summary(&self) -> Option<(String, bool)> {
        let state = self.state.lock().expect("remote state");
        let active_id = Self::resolved_active_host_id(&state.saved);
        if active_id == LOCAL_HOST_ID {
            return None;
        }
        let host = state.saved.hosts.iter().find(|h| h.id == active_id)?;
        let rt = state.hosts.get(active_id);
        let raw_host = rt
            .and_then(|r| r.stats.raw_host.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or(&host.pairing.target.host);
        let label = clean_host_name(host.alias.as_deref(), raw_host);
        let label = if label.is_empty() {
            "远程".into()
        } else {
            label
        };
        let connected = rt.is_some_and(|r| r.tunnel.status == "connected");
        Some((label, connected))
    }

    pub fn workspace_key(&self) -> Option<String> {
        let state = self.state.lock().expect("remote state");
        let active_id = Self::resolved_active_host_id(&state.saved);
        if active_id != LOCAL_HOST_ID {
            return state
                .saved
                .hosts
                .iter()
                .find(|h| h.id == active_id)
                .map(|h| format!("device:{}", h.pairing.device_id));
        }
        crate::hub_home()
            .ok()
            .map(|home| format!("local:{}", home.to_string_lossy()))
    }

    pub fn status(&self) -> Connection {
        let state = self.state.lock().expect("remote state");
        let active_id = Self::resolved_active_host_id(&state.saved).to_owned();
        let is_remote = active_id != LOCAL_HOST_ID;

        let local_raw = state
            .local
            .stats
            .raw_host
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_device_name);
        let local_alias = normalize_alias(state.saved.local_alias.as_deref());
        let local_name = {
            let cleaned = clean_host_name(local_alias.as_deref(), &local_raw);
            if cleaned.is_empty() {
                "本机".into()
            } else {
                cleaned
            }
        };
        let mut hosts = Vec::with_capacity(1 + state.saved.hosts.len());
        hosts.push(HostSummary {
            id: LOCAL_HOST_ID.into(),
            kind: "local",
            name: local_name,
            raw_host: local_raw,
            alias: local_alias,
            os: state.local.stats.os.or_else(|| normalize_os(client_os())),
            status: state.local.status,
            path: Some("local"),
            rtt_ms: state.local.stats.rtt_ms,
            reason: state.local.reason.clone(),
            stopped: None,
            waiting_count: state.local.stats.waiting_count,
            running_count: state.local.stats.running_count,
            via: None,
            device_name: None,
            device_id: None,
            paired_at: None,
        });

        for saved_host in &state.saved.hosts {
            let rt = state.hosts.get(&saved_host.id);
            let raw_host = rt
                .and_then(|r| r.stats.raw_host.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| saved_host.pairing.target.host.clone());
            let alias = normalize_alias(saved_host.alias.as_deref());
            let name = {
                let cleaned = clean_host_name(alias.as_deref(), &raw_host);
                if cleaned.is_empty() {
                    "远程".into()
                } else {
                    cleaned
                }
            };
            let (status, path, rtt_ms, reason, stopped, os, waiting_count, running_count) = match rt
            {
                Some(r) => (
                    if r.revoked { "revoked" } else { r.tunnel.status },
                    r.tunnel.path,
                    r.stats.rtt_ms,
                    r.tunnel.reason.clone(),
                    if r.tunnel.stopped { Some(true) } else { None },
                    r.stats.os,
                    r.stats.waiting_count,
                    r.stats.running_count,
                ),
                None => ("offline", None, None, None, None, None, 0, 0),
            };
            let via = match saved_host.pairing.route {
                Route::Link { .. } => "link",
            };
            hosts.push(HostSummary {
                id: saved_host.id.clone(),
                kind: "remote",
                name,
                raw_host,
                alias,
                os,
                status,
                path,
                rtt_ms,
                reason,
                stopped,
                waiting_count,
                running_count,
                via: Some(via),
                device_name: Some(saved_host.pairing.device_name.clone()),
                device_id: Some(saved_host.pairing.device_id.clone()),
                paired_at: Some(saved_host.pairing.paired_at.clone()),
            });
        }

        let active_remote = if is_remote {
            state.saved.hosts.iter().find(|h| h.id == active_id)
        } else {
            None
        };
        let remote = active_remote
            .map(|h| h.pairing.clone())
            .or_else(|| state.saved.hosts.first().map(|h| h.pairing.clone()));
        let tunnel = active_remote
            .and_then(|h| state.hosts.get(&h.id))
            .map(|r| r.tunnel.clone());

        Connection {
            mode: if is_remote { "remote" } else { "local" },
            bundled_hub: true,
            active_host_id: active_id,
            hosts,
            default_device_name: default_device_name(),
            remote,
            tunnel,
            share_node: false,
            node_status: None,
        }
    }

    pub async fn active_hub(&self) -> Result<Hub, String> {
        let remote_lookup = {
            let state = self.state.lock().expect("remote state");
            let active_id = Self::resolved_active_host_id(&state.saved).to_owned();
            if active_id != LOCAL_HOST_ID {
                let rt = state.hosts.get(&active_id);
                if let Some(rt) = rt
                    && let (Some(token), Some(port)) = (&rt.token, rt.tunnel.local_port)
                {
                    return Ok(Hub {
                        base: loopback(port),
                        token: token.clone(),
                        remote_host_id: Some(active_id),
                        remote_generation: Some(rt.generation),
                    });
                }
                let reason = rt
                    .and_then(|r| r.tunnel.reason.clone())
                    .unwrap_or_else(|| "正在连接远程中心".into());
                Some(reason)
            } else {
                None
            }
        };
        if let Some(reason) = remote_lookup {
            return Err(reason);
        }
        Hub::discover().await
    }

    pub async fn hub(&self) -> Result<Hub, String> {
        self.active_hub().await
    }

    pub fn unauthorized(&self, hub: &Hub) {
        if let (Some(host_id), Some(generation)) = (&hub.remote_host_id, hub.remote_generation) {
            self.mark_revoked(host_id, generation);
        }
    }

    fn mark_revoked(&self, host_id: &str, generation: u64) {
        let mut state = self.state.lock().expect("remote state");
        if let Some(rt) = state.hosts.get_mut(host_id)
            && rt.generation == generation
        {
            rt.generation += 1;
            if let Some(worker) = rt.worker.take() {
                worker.abort();
            }
            rt.token = None;
            rt.revoked = true;
            rt.tunnel = Tunnel::offline("设备已撤销，请重新配对".into(), true);
            rt.stats.rtt_ms = None;
            rt.stats.waiting_count = 0;
            rt.stats.running_count = 0;
        }
    }

    fn replace_saved(&self, saved: Saved) -> Result<(), String> {
        let saved = normalize_saved(saved);
        persist_saved(&self.file, &saved)?;
        self.state.lock().expect("remote state").saved = saved;
        Ok(())
    }

    fn upsert_host_state(&self, pairing: Pairing) -> Result<(String, bool, Vec<String>), String> {
        let new_id = pairing.device_id.clone();
        let new_endpoint = route_endpoint(&pairing.route).to_owned();
        let (next_saved, previous_active, replaced_ids, replaced_device_ids) = {
            let state = self.state.lock().expect("remote state");
            let prev_active = Self::resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            let mut preserved_alias: Option<String> = None;
            let mut first_match_index: Option<usize> = None;
            let mut old_ids = Vec::new();
            let mut old_device_ids = Vec::new();
            let mut kept = Vec::with_capacity(next_saved.hosts.len() + 1);
            for existing in next_saved.hosts.drain(..) {
                let same_device = existing.pairing.device_id == new_id;
                let same_endpoint = route_endpoint(&existing.pairing.route) == new_endpoint;
                if same_device || same_endpoint {
                    if first_match_index.is_none() {
                        first_match_index = Some(kept.len());
                    }
                    if preserved_alias.is_none() {
                        preserved_alias = normalize_alias(existing.alias.as_deref());
                    }
                    if existing.id != new_id {
                        old_ids.push(existing.id);
                    }
                    if existing.pairing.device_id != new_id {
                        old_device_ids.push(existing.pairing.device_id);
                    }
                } else {
                    kept.push(existing);
                }
            }
            let entry = SavedHost {
                id: new_id.clone(),
                alias: preserved_alias,
                pairing,
            };
            match first_match_index {
                Some(idx) if idx <= kept.len() => kept.insert(idx, entry),
                _ => kept.push(entry),
            }
            next_saved.hosts = kept;
            next_saved.active_host_id = new_id.clone();
            (next_saved, prev_active, old_ids, old_device_ids)
        };
        persist_saved(&self.file, &next_saved)?;
        {
            let mut state = self.state.lock().expect("remote state");
            for old_id in replaced_ids {
                if let Some(mut old_rt) = state.hosts.remove(&old_id)
                    && let Some(worker) = old_rt.worker.take()
                {
                    worker.abort();
                }
            }
            state.saved = next_saved;
        }
        let active_changed = previous_active != new_id;
        if active_changed {
            self.notify_active_switch();
        }
        Ok((new_id, active_changed, replaced_device_ids))
    }

    fn switch_host_state(&self, host_id: &str) -> Result<bool, String> {
        let (next_saved, changed) = {
            let state = self.state.lock().expect("remote state");
            if host_id != LOCAL_HOST_ID && !state.saved.hosts.iter().any(|h| h.id == host_id) {
                return Err("找不到指定主机".into());
            }
            let prev_active = Self::resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            next_saved.active_host_id = host_id.to_owned();
            (next_saved, prev_active != host_id)
        };
        self.replace_saved(next_saved)?;
        if changed {
            self.notify_active_switch();
        }
        Ok(changed)
    }

    fn rename_host_state(&self, host_id: &str, alias: &str) -> Result<(), String> {
        let next_alias = normalize_alias(Some(alias));
        let next_saved = {
            let state = self.state.lock().expect("remote state");
            let mut next_saved = state.saved.clone();
            if host_id == LOCAL_HOST_ID {
                next_saved.local_alias = next_alias;
            } else if let Some(host) = next_saved.hosts.iter_mut().find(|h| h.id == host_id) {
                host.alias = next_alias;
            } else {
                return Err("找不到指定主机".into());
            }
            next_saved
        };
        self.replace_saved(next_saved)
    }

    fn forget_host_state(&self, host_id: &str) -> Result<(SavedHost, bool), String> {
        if host_id == LOCAL_HOST_ID {
            return Err("不能移除本机中心".into());
        }
        let (next_saved, removed, active_changed) = {
            let state = self.state.lock().expect("remote state");
            let mut next_saved = state.saved.clone();
            let Some(pos) = next_saved.hosts.iter().position(|h| h.id == host_id) else {
                return Err("找不到指定主机".into());
            };
            let removed = next_saved.hosts.remove(pos);
            let was_active = Self::resolved_active_host_id(&state.saved) == host_id;
            if was_active {
                next_saved.active_host_id = default_local_id();
            }
            (next_saved, removed, was_active)
        };
        persist_saved(&self.file, &next_saved)?;
        {
            let mut state = self.state.lock().expect("remote state");
            if let Some(mut rt) = state.hosts.remove(host_id) {
                rt.generation += 1;
                if let Some(worker) = rt.worker.take() {
                    worker.abort();
                }
            }
            state.saved = next_saved;
        }
        if active_changed {
            self.notify_active_switch();
        }
        Ok((removed, active_changed))
    }

    fn resolve_reconnect_target(&self, host_id: Option<&str>) -> Result<Option<SavedHost>, String> {
        let state = self.state.lock().expect("remote state");
        match host_id {
            Some(LOCAL_HOST_ID) => Ok(None),
            Some(id) => state
                .saved
                .hosts
                .iter()
                .find(|h| h.id == id)
                .cloned()
                .map(Some)
                .ok_or_else(|| "找不到指定主机".into()),
            None => {
                let active_id = Self::resolved_active_host_id(&state.saved);
                if active_id != LOCAL_HOST_ID {
                    Ok(state.saved.hosts.iter().find(|h| h.id == active_id).cloned())
                } else {
                    Ok(state.saved.hosts.first().cloned())
                }
            }
        }
    }

    fn resolve_forget_target(&self, host_id: Option<&str>) -> Result<Option<String>, String> {
        let state = self.state.lock().expect("remote state");
        match host_id {
            Some(id) => Ok(Some(id.to_owned())),
            None => {
                let active_id = Self::resolved_active_host_id(&state.saved);
                if active_id != LOCAL_HOST_ID {
                    Ok(Some(active_id.to_owned()))
                } else {
                    Ok(state.saved.hosts.first().map(|h| h.id.clone()))
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct Device {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Issued {
    device: Device,
    token: String,
}

#[derive(Deserialize)]
struct Redeemed {
    #[serde(flatten)]
    issued: Issued,
    #[serde(flatten)]
    link: Link,
    host: String,
}

fn matches(pattern: &str, value: &str) -> bool {
    Regex::new(pattern)
        .expect("valid connection validation pattern")
        .is_match(value)
}

fn device_name(name: &str) -> Result<(), String> {
    if matches(r"\A[A-Za-z0-9][A-Za-z0-9._-]{0,63}\z", name) {
        Ok(())
    } else {
        Err("设备名无效".into())
    }
}

fn default_device_name() -> String {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    if raw.trim().is_empty() {
        raw = std::process::Command::new("scutil")
            .args(["--get", "LocalHostName"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
    }
    #[cfg(unix)]
    if raw.trim().is_empty() {
        raw = std::process::Command::new("hostname")
            .arg("-s")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
    }
    let name: String = raw
        .trim()
        .strip_suffix(".local")
        .unwrap_or(raw.trim())
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || "._-".contains(character) {
                character
            } else {
                '-'
            }
        })
        .take(58)
        .collect();
    let name = name.trim_matches(['.', '_', '-']);
    if name.is_empty() {
        if cfg!(target_os = "macos") {
            "Mac".into()
        } else {
            "CrossAgents".into()
        }
    } else {
        name.to_owned()
    }
}

fn credential(id: &str) -> Result<keyring::Entry, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err("当前系统没有配置配对凭据存储".into());
    }
    keyring::Entry::new("dev.crossagents.tauri.remote", id).map_err(|err| err.to_string())
}

fn loopback(port: u16) -> Url {
    Url::parse(&format!("http://127.0.0.1:{port}")).expect("valid loopback port")
}

pub(crate) fn client_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        std::env::consts::OS
    }
}

pub(crate) fn client_headers(request: RequestBuilder, hub: &Hub) -> RequestBuilder {
    if hub.remote_generation.is_some() {
        request.header("x-crossagents-client-os", client_os())
    } else {
        request
    }
}

fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
}

fn link_program() -> Result<PathBuf, String> {
    let name = if cfg!(windows) {
        "crossagents-link.exe"
    } else {
        "crossagents-link"
    };
    let path = std::env::current_exe()
        .map_err(|err| err.to_string())?
        .with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err("此版本未随附 crossagents-link，请使用安装包".into())
    }
}

async fn run(mut command: Command, input: Option<&str>) -> Result<String, String> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().map_err(|err| err.to_string())?;
    if let Some(input) = input {
        feed(&mut child, input).await?;
    }
    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| "连接命令等待超时".to_owned())?
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(stderr.trim().chars().take(1200).collect::<String>());
    }
    String::from_utf8(output.stdout).map_err(|err| err.to_string())
}

async fn feed(child: &mut Child, input: &str) -> Result<(), String> {
    let mut stdin = child.stdin.take().ok_or("连接工具没有输入通道")?;
    stdin
        .write_all(format!("{input}\n").as_bytes())
        .await
        .map_err(|err| err.to_string())
}

enum Failure {
    Offline(String),
    Revoked,
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Offline(error)
    }
}

type LinkLines = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

fn link_path_label(direct: bool) -> &'static str {
    if direct { "direct" } else { "relay" }
}

fn parse_link_path_event(line: &str) -> Option<&'static str> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind = event["event"].as_str()?;
    if matches!(kind, "connected" | "path") {
        event["direct"].as_bool().map(link_path_label)
    } else {
        None
    }
}

async fn connect(pairing: &Pairing, token: &str) -> Result<(Child, u16, LinkLines), Failure> {
    let Route::Link { link } = &pairing.route;
    let mut command = hidden(link_program()?);
    command.args([
        "connect",
        "--endpoint",
        &link.endpoint,
        "--listen",
        "127.0.0.1:0",
    ]);
    if let Some(relay) = &link.relay {
        command.args(["--relay", relay]);
        if link.custom_relay {
            command.arg("--custom-relay");
        }
    }
    for address in link.addrs.iter().take(16) {
        command.args(["--addr", &address.to_string()]);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| err.to_string())?;
    feed(&mut child, token).await?;
    let stdout = child
        .stdout
        .take()
        .ok_or("连接工具没有输出通道".to_owned())?;
    let mut lines = BufReader::new(stdout).lines();
    let port = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(line) = lines.next_line().await.map_err(|err| err.to_string())? {
            let event: serde_json::Value =
                serde_json::from_str(&line).map_err(|err| err.to_string())?;
            if event["event"] == "listening" {
                return event["port"]
                    .as_u64()
                    .and_then(|port| u16::try_from(port).ok())
                    .filter(|port| *port != 0)
                    .ok_or_else(|| "连接工具返回了无效的端口".to_owned());
            }
        }
        Err("连接工具未建立转发".to_owned())
    })
    .await
    .map_err(|_| "等待配对隧道超时".to_owned())??;
    Ok((child, port, lines))
}

async fn probe(client: &Client, child: &mut Child, port: u16, token: &str) -> Result<(), Failure> {
    let url = loopback(port).join("/v1/info").expect("valid endpoint");
    for _ in 0..20 {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            return Err(if status.code() == Some(3) {
                Failure::Revoked
            } else {
                Failure::Offline(format!("转发进程已退出：{status}"))
            });
        }
        if let Ok(response) = client
            .get(url.clone())
            .bearer_auth(token)
            .header("x-crossagents-client-os", client_os())
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            if response.status().is_success() {
                return Ok(());
            }
            if response.status() == StatusCode::UNAUTHORIZED {
                return Err(Failure::Revoked);
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Err(Failure::Offline("远程中心暂时没有回应".into()))
}

fn update_host_tunnel(
    app: &AppHandle,
    host_id: &str,
    generation: u64,
    tunnel: Tunnel,
    revoked: bool,
    token: Option<String>,
) -> bool {
    let remote = app.state::<Remote>();
    let mut state = remote.state.lock().expect("remote state");
    let Some(rt) = state.hosts.get_mut(host_id) else {
        return false;
    };
    if rt.generation != generation {
        return false;
    }
    if tunnel.status != "connected" {
        rt.stats.rtt_ms = None;
        rt.stats.waiting_count = 0;
        rt.stats.running_count = 0;
    }
    rt.tunnel = tunnel;
    rt.revoked = revoked;
    rt.token = token;
    true
}

fn update_host_tunnel_path(
    app: &AppHandle,
    host_id: &str,
    generation: u64,
    path: &'static str,
) -> bool {
    let remote = app.state::<Remote>();
    let mut state = remote.state.lock().expect("remote state");
    let Some(rt) = state.hosts.get_mut(host_id) else {
        return false;
    };
    if rt.generation != generation {
        return false;
    }
    if rt.tunnel.status == "connected" {
        rt.tunnel.path = Some(path);
    }
    true
}

fn spawn_link_event_watcher(
    mut lines: LinkLines,
    target: Option<(
        AppHandle,
        String,
        u64,
        tokio::sync::watch::Sender<Option<&'static str>>,
    )>,
) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some((app, host_id, generation, path_tx)) = &target
                && let Some(path) = parse_link_path_event(&line)
            {
                let _ = path_tx.send_replace(Some(path));
                if !update_host_tunnel_path(app, host_id, *generation, path) {
                    break;
                }
            }
        }
    })
}

struct AbortOnDrop(Option<tauri::async_runtime::JoinHandle<()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

fn parse_info_response(value: &serde_json::Value) -> (Option<&'static str>, Option<String>) {
    let machine = &value["machine"];
    let os = machine["os"].as_str().and_then(normalize_os);
    let hostname = machine["hostname"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (os, hostname)
}

fn parse_open_questions_count(value: &serde_json::Value) -> Option<u32> {
    let items = value["items"].as_array()?;
    let count = items
        .iter()
        .filter(|item| {
            item["status"]
                .as_str()
                .is_none_or(|status| status.eq_ignore_ascii_case("open"))
        })
        .count();
    Some(u32::try_from(count).unwrap_or(u32::MAX))
}

fn parse_runs_counts(value: &serde_json::Value) -> Option<(u32, u32)> {
    let runs = value["runs"].as_array()?;
    let mut waiting = 0u32;
    let mut running = 0u32;
    for run in runs {
        let status = run["status"].as_str().unwrap_or("");
        let waiting_human = run["waiting_human"].as_bool().unwrap_or(false)
            || run["waitingHuman"].as_bool().unwrap_or(false);
        if matches!(status, "awaiting_approval" | "paused") || waiting_human {
            waiting = waiting.saturating_add(1);
        }
        if matches!(status, "planning" | "running" | "verifying" | "landing") {
            running = running.saturating_add(1);
        }
    }
    Some((waiting, running))
}

fn parse_busy_agents_count(value: &serde_json::Value) -> Option<u32> {
    let agents = value["agents"].as_array()?;
    let count = agents
        .iter()
        .filter(|agent| {
            agent["archived_at"].is_null()
                && matches!(agent["status"].as_str(), Some("running" | "starting"))
        })
        .count();
    Some(u32::try_from(count).unwrap_or(u32::MAX))
}

enum PollError {
    Offline(String),
    Unauthorized,
}

async fn fetch_json(
    client: &Client,
    hub: &Hub,
    path: &str,
) -> Result<(serde_json::Value, u64), PollError> {
    let url = hub
        .base
        .join(path)
        .map_err(|err| PollError::Offline(err.to_string()))?;
    let started = Instant::now();
    let request = client
        .get(url)
        .bearer_auth(&hub.token)
        .timeout(POLL_TIMEOUT);
    let response = client_headers(request, hub)
        .send()
        .await
        .map_err(|err| PollError::Offline(err.without_url().to_string()))?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(PollError::Unauthorized);
    }
    if !response.status().is_success() {
        return Err(PollError::Offline(format!("HTTP {}", response.status())));
    }
    let body = response
        .json::<serde_json::Value>()
        .await
        .map_err(|err| PollError::Offline(err.to_string()))?;
    Ok((body, elapsed_ms))
}

async fn poll_hub_stats(
    client: &Client,
    hub: &Hub,
    prev: &HostStats,
) -> Result<HostStats, PollError> {
    let (info_res, questions_res, runs_res, agents_res) = tokio::join!(
        fetch_json(client, hub, "/v1/info"),
        fetch_json(client, hub, "/v1/questions"),
        fetch_json(client, hub, "/v1/runs"),
        fetch_json(client, hub, "/v1/agents"),
    );

    let (info_json, rtt_ms) = info_res?;
    if matches!(questions_res, Err(PollError::Unauthorized))
        || matches!(runs_res, Err(PollError::Unauthorized))
        || matches!(agents_res, Err(PollError::Unauthorized))
    {
        return Err(PollError::Unauthorized);
    }

    let (os, raw_host) = parse_info_response(&info_json);
    let open_questions = questions_res
        .ok()
        .and_then(|(v, _)| parse_open_questions_count(&v));
    let runs_counts = runs_res.ok().and_then(|(v, _)| parse_runs_counts(&v));
    let busy_agents = agents_res
        .ok()
        .and_then(|(v, _)| parse_busy_agents_count(&v));

    let waiting_count = match (open_questions, runs_counts) {
        (Some(q), Some((r_wait, _))) => q.saturating_add(r_wait),
        _ => prev.waiting_count,
    };
    let running_count = match (runs_counts, busy_agents) {
        (Some((_, r_run)), Some(a_busy)) => r_run.saturating_add(a_busy),
        _ => prev.running_count,
    };

    Ok(HostStats {
        os: os.or(prev.os),
        raw_host: raw_host.or_else(|| prev.raw_host.clone()),
        rtt_ms: Some(rtt_ms),
        waiting_count,
        running_count,
    })
}

async fn poll_local_loop(app: AppHandle, generation: u64) {
    let client = app.state::<Client>().inner().clone();
    #[cfg(feature = "bundled-hub")]
    {
        let _ = app
            .state::<crate::HubRelay>()
            .startup
            .ensure_running(&client)
            .await;
    }
    loop {
        let prev = {
            let remote = app.state::<Remote>();
            let state = remote.state.lock().expect("remote state");
            if state.local.generation != generation {
                return;
            }
            state.local.stats.clone()
        };

        let poll_result = match Hub::discover().await {
            Ok(hub) => poll_hub_stats(&client, &hub, &prev).await,
            Err(reason) => Err(PollError::Offline(reason)),
        };

        {
            let remote = app.state::<Remote>();
            let mut state = remote.state.lock().expect("remote state");
            if state.local.generation != generation {
                return;
            }
            match poll_result {
                Ok(stats) => {
                    state.local.status = "connected";
                    state.local.reason = None;
                    state.local.stats = HostStats {
                        os: stats.os.or_else(|| normalize_os(client_os())),
                        raw_host: stats
                            .raw_host
                            .or_else(|| Some(default_device_name())),
                        ..stats
                    };
                }
                Err(PollError::Offline(reason)) => {
                    state.local.status = "offline";
                    state.local.reason = Some(reason);
                    state.local.stats.rtt_ms = None;
                    state.local.stats.waiting_count = 0;
                    state.local.stats.running_count = 0;
                }
                Err(PollError::Unauthorized) => {
                    state.local.status = "offline";
                    state.local.reason = Some("本机中心鉴权失败".into());
                    state.local.stats.rtt_ms = None;
                    state.local.stats.waiting_count = 0;
                    state.local.stats.running_count = 0;
                }
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn poll_remote_loop(
    app: AppHandle,
    host_id: String,
    generation: u64,
    port: u16,
    token: String,
) {
    let client = app.state::<Client>().inner().clone();
    let hub = Hub {
        base: loopback(port),
        token,
        remote_host_id: Some(host_id.clone()),
        remote_generation: Some(generation),
    };
    loop {
        let prev = {
            let remote = app.state::<Remote>();
            let state = remote.state.lock().expect("remote state");
            let Some(rt) = state.hosts.get(&host_id) else {
                return;
            };
            if rt.generation != generation {
                return;
            }
            rt.stats.clone()
        };

        match poll_hub_stats(&client, &hub, &prev).await {
            Ok(stats) => {
                let remote = app.state::<Remote>();
                let mut state = remote.state.lock().expect("remote state");
                let Some(rt) = state.hosts.get_mut(&host_id) else {
                    return;
                };
                if rt.generation != generation {
                    return;
                }
                rt.stats = stats;
            }
            Err(PollError::Unauthorized) => {
                app.state::<Remote>().mark_revoked(&host_id, generation);
                return;
            }
            Err(PollError::Offline(_)) => {}
        }

        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn supervise(app: AppHandle, host_id: String, pairing: Pairing, generation: u64) {
    let token = tauri::async_runtime::spawn_blocking({
        let id = pairing.device_id.clone();
        move || {
            credential(&id)?
                .get_password()
                .map_err(|err| err.to_string())
        }
    })
    .await
    .ok()
    .and_then(Result::ok);
    let Some(token) = token else {
        update_host_tunnel(
            &app,
            &host_id,
            generation,
            Tunnel::offline("无法读取系统凭据，请重新配对".into(), true),
            false,
            None,
        );
        return;
    };
    let client = app.state::<Client>().inner().clone();
    let mut delay = 1;
    loop {
        if !update_host_tunnel(
            &app,
            &host_id,
            generation,
            Tunnel::connecting(),
            false,
            None,
        ) {
            return;
        }
        let result = async {
            let (mut child, port, lines) = connect(&pairing, &token).await?;
            let (path_tx, path_rx) = tokio::sync::watch::channel(None::<&'static str>);
            let _link_events_guard = AbortOnDrop(Some(spawn_link_event_watcher(
                lines,
                Some((app.clone(), host_id.clone(), generation, path_tx)),
            )));
            probe(&client, &mut child, port, &token).await?;
            delay = 1;
            let path = *path_rx.borrow();
            if !update_host_tunnel(
                &app,
                &host_id,
                generation,
                Tunnel {
                    status: "connected",
                    local_port: Some(port),
                    reason: None,
                    stopped: false,
                    path,
                },
                false,
                Some(token.clone()),
            ) {
                return Ok(());
            }
            let _poll_guard = AbortOnDrop(Some(tauri::async_runtime::spawn(poll_remote_loop(
                app.clone(),
                host_id.clone(),
                generation,
                port,
                token.clone(),
            ))));
            let exit = child.wait().await.map_err(|err| err.to_string())?;
            if exit.code() == Some(3) {
                Err(Failure::Revoked)
            } else {
                Err(Failure::Offline(format!("隧道已断开：{exit}")))
            }
        }
        .await;
        match result {
            Ok(()) => return,
            Err(Failure::Revoked) => {
                update_host_tunnel(
                    &app,
                    &host_id,
                    generation,
                    Tunnel::offline("设备已撤销，请重新配对".into(), true),
                    true,
                    None,
                );
                return;
            }
            Err(Failure::Offline(reason)) => {
                if !update_host_tunnel(
                    &app,
                    &host_id,
                    generation,
                    Tunnel::offline(reason, false),
                    false,
                    None,
                ) {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(30);
    }
}

async fn commit_pair(
    app: &AppHandle,
    remote: &Remote,
    target: Target,
    route: Route,
    issued: Issued,
    steps: &Channel<String>,
) -> Result<Connection, String> {
    device_name(&issued.device.id)?;
    device_name(&issued.device.name)?;
    if !matches(r"\A[A-Za-z0-9_.-]{8,256}\z", &issued.token) {
        return Err("中心没有提供有效的设备凭据".into());
    }
    let pairing = Pairing {
        target,
        route,
        device_name: issued.device.name,
        device_id: issued.device.id,
        paired_at: time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|err| err.to_string())?,
    };
    let _ = steps.send("check".into());
    store_pairing(app, remote, pairing, issued.token).await
}

async fn store_pairing(
    app: &AppHandle,
    remote: &Remote,
    pairing: Pairing,
    token: String,
) -> Result<Connection, String> {
    let (mut child, port, lines) = connect(&pairing, &token).await.map_err(describe_failure)?;
    let _drain_guard = AbortOnDrop(Some(spawn_link_event_watcher(lines, None)));
    probe(&app.state::<Client>(), &mut child, port, &token)
        .await
        .map_err(describe_failure)?;
    drop(_drain_guard);
    drop(child);

    let cred_id = pairing.device_id.clone();
    let cred_token = token.clone();
    tauri::async_runtime::spawn_blocking(move || {
        credential(&cred_id)?
            .set_password(&cred_token)
            .map_err(|err| format!("无法安全保存设备凭据：{err}"))
    })
    .await
    .map_err(|err| err.to_string())??;

    let (host_id, _, replaced_device_ids) = remote.upsert_host_state(pairing.clone())?;
    for old_device_id in replaced_device_ids {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            credential(&old_device_id)
                .and_then(|entry| entry.delete_credential().map_err(|err| err.to_string()))
        })
        .await;
    }
    remote.spawn_host_supervisor(app, &host_id, pairing);
    crate::desktop::refresh_tray(app);
    Ok(remote.status())
}

fn describe_failure(failure: Failure) -> String {
    match failure {
        Failure::Offline(reason) => reason,
        Failure::Revoked => "设备凭据无效或已撤销".into(),
    }
}

#[tauri::command]
pub fn connection_get(remote: State<'_, Remote>) -> Connection {
    remote.status()
}

#[tauri::command]
pub async fn connection_pair_code(
    app: AppHandle,
    remote: State<'_, Remote>,
    code: String,
    device_name: String,
    steps: Channel<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    self::device_name(&device_name)?;
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if !matches(r"\Aca1-[A-Za-z0-9_-]{1,4096}\z", &code) {
        return Err("这不是有效的 CrossAgents 配对码".into());
    }
    let _ = steps.send("redeem".into());
    let mut command = hidden(link_program()?);
    command.args(["redeem", "--name", &device_name, "--os", client_os()]);
    let reply = run(command, Some(&code)).await?;
    let reply: Redeemed = serde_json::from_str(&reply).map_err(|_| "配对响应无效".to_owned())?;
    let target = Target {
        host: reply.host.chars().take(120).collect(),
    };
    let _ = steps.send("forward".into());
    commit_pair(
        &app,
        &remote,
        target,
        Route::Link { link: reply.link },
        reply.issued,
        &steps,
    )
    .await
}

#[tauri::command]
pub async fn connection_switch_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    if remote.switch_host_state(&host_id)? {
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_rename_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: String,
    alias: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    remote.rename_host_state(&host_id, &alias)?;
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_reconnect_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: Option<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    if let Some(host) = remote.resolve_reconnect_target(host_id.as_deref())? {
        remote.spawn_host_supervisor(&app, &host.id, host.pairing);
        let is_active = {
            let state = remote.state.lock().expect("remote state");
            Remote::resolved_active_host_id(&state.saved) == host.id
        };
        if is_active {
            remote.notify_active_switch();
        }
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_forget_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: Option<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let Some(target_id) = remote.resolve_forget_target(host_id.as_deref())? else {
        return Ok(remote.status());
    };
    let (removed, _) = remote.forget_host_state(&target_id)?;
    let _ = tauri::async_runtime::spawn_blocking(move || {
        credential(&removed.pairing.device_id)
            .and_then(|entry| entry.delete_credential().map_err(|err| err.to_string()))
    })
    .await;
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_use(
    app: AppHandle,
    remote: State<'_, Remote>,
    mode: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let target_id = match mode.as_str() {
        "local" => LOCAL_HOST_ID.to_owned(),
        "remote" => {
            let state = remote.state.lock().expect("remote state");
            let current = Remote::resolved_active_host_id(&state.saved);
            if current != LOCAL_HOST_ID {
                current.to_owned()
            } else {
                state
                    .saved
                    .hosts
                    .first()
                    .map(|h| h.id.clone())
                    .ok_or_else(|| "还没有与远程中心配对".to_owned())?
            }
        }
        _ => return Err("连接模式无效".into()),
    };
    if remote.switch_host_state(&target_id)? {
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_set_share_node(
    remote: State<'_, Remote>,
    enabled: bool,
) -> Result<Connection, String> {
    let _ = enabled;
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_reconnect(
    app: AppHandle,
    remote: State<'_, Remote>,
) -> Result<Connection, String> {
    connection_reconnect_host(app, remote, None).await
}

#[tauri::command]
pub async fn connection_forget(
    app: AppHandle,
    remote: State<'_, Remote>,
) -> Result<Connection, String> {
    connection_forget_host(app, remote, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pairing(device_id: &str, host: &str, endpoint: &str) -> Pairing {
        Pairing {
            target: Target {
                host: host.to_owned(),
            },
            route: Route::Link {
                link: Link {
                    endpoint: endpoint.to_owned(),
                    relay: None,
                    custom_relay: false,
                    addrs: Vec::new(),
                },
            },
            device_name: "laptop".to_owned(),
            device_id: device_id.to_owned(),
            paired_at: "2026-12-01T00:00:00Z".to_owned(),
        }
    }

    #[test]
    fn parses_link_connected_and_path_events() {
        assert_eq!(
            parse_link_path_event(r#"{"event":"connected","direct":true}"#),
            Some("direct")
        );
        assert_eq!(
            parse_link_path_event(r#"{"event":"connected","direct":false}"#),
            Some("relay")
        );
        assert_eq!(
            parse_link_path_event(r#"{"event":"path","direct":true}"#),
            Some("direct")
        );
        assert_eq!(
            parse_link_path_event(r#"{"event":"listening","port":12345}"#),
            None
        );
    }

    #[test]
    fn cleans_host_names_and_prefers_alias() {
        assert_eq!(clean_host_name(None, "mac-studio.local"), "mac-studio");
        assert_eq!(clean_host_name(None, "mac-studio.LOCAL."), "mac-studio");
        assert_eq!(clean_host_name(None, "workstation.lan"), "workstation");
        assert_eq!(
            clean_host_name(None, "hub.corp.example.com"),
            "hub.corp.example.com"
        );
        assert_eq!(
            clean_host_name(Some("  家里主力  "), "mac-studio.local"),
            "家里主力"
        );
        assert_eq!(clean_host_name(Some("   "), "mac-studio.local"), "mac-studio");
    }

    #[test]
    fn migrates_v1_remote_and_local_to_v2_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let pairing = sample_pairing("dev-1", "studio.local", "ep-1");
        let v1_json = serde_json::json!({
            "remote": true,
            "pairing": pairing,
            "share_node": true,
        });
        fs::write(
            dir.path().join("remote-v1.json"),
            serde_json::to_vec(&v1_json).unwrap(),
        )
        .unwrap();

        let remote = Remote::from_dir(dir.path());
        let conn = remote.status();
        assert_eq!(conn.mode, "remote");
        assert_eq!(conn.active_host_id, "dev-1");
        assert_eq!(conn.hosts.len(), 2);
        assert_eq!(conn.hosts[0].id, "local");
        assert_eq!(conn.hosts[0].kind, "local");
        assert_eq!(conn.hosts[1].id, "dev-1");
        assert_eq!(conn.hosts[1].name, "studio");
        assert_eq!(conn.hosts[1].raw_host, "studio.local");
        assert!(dir.path().join("remote-v2.json").is_file());

        let reloaded = Remote::from_dir(dir.path());
        assert_eq!(reloaded.status().active_host_id, "dev-1");

        // Verify v1 with remote=false migrates into hosts while keeping active_host_id="local"
        let dir_local = tempfile::tempdir().unwrap();
        let v1_local = serde_json::json!({
            "remote": false,
            "pairing": sample_pairing("dev-2", "mini.lan", "ep-2"),
            "share_node": false,
        });
        fs::write(
            dir_local.path().join("remote-v1.json"),
            serde_json::to_vec(&v1_local).unwrap(),
        )
        .unwrap();
        let remote_local = Remote::from_dir(dir_local.path());
        let conn_local = remote_local.status();
        assert_eq!(conn_local.mode, "local");
        assert_eq!(conn_local.active_host_id, "local");
        assert_eq!(conn_local.hosts.len(), 2);
        assert_eq!(conn_local.hosts[0].id, "local");
        assert_eq!(conn_local.hosts[1].id, "dev-2");
        assert_eq!(conn_local.hosts[1].name, "mini");
    }

    #[test]
    fn manages_multiple_hosts_switch_rename_dedup_and_forget() {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        let mut switch_rx = remote.subscribe_active_switch();

        // Initially only local host exists.
        let c0 = remote.status();
        assert_eq!(c0.mode, "local");
        assert_eq!(c0.active_host_id, "local");
        assert_eq!(c0.hosts.len(), 1);
        assert_eq!(c0.hosts[0].id, "local");

        // Add first remote host -> becomes active.
        let (id1, changed1, replaced1) = remote
            .upsert_host_state(sample_pairing("dev-1", "mac1.local", "ep-1"))
            .unwrap();
        assert_eq!(id1, "dev-1");
        assert!(changed1);
        assert!(replaced1.is_empty());
        assert!(switch_rx.has_changed().unwrap());
        let _ = *switch_rx.borrow_and_update();

        // Add second remote host -> becomes active, hosts[0] still local.
        let (id2, changed2, _) = remote
            .upsert_host_state(sample_pairing("dev-2", "linux1.lan", "ep-2"))
            .unwrap();
        assert_eq!(id2, "dev-2");
        assert!(changed2);
        let c2 = remote.status();
        assert_eq!(c2.mode, "remote");
        assert_eq!(c2.active_host_id, "dev-2");
        assert_eq!(c2.hosts.len(), 3);
        assert_eq!(c2.hosts[0].id, "local");
        assert_eq!(c2.hosts[1].id, "dev-1");
        assert_eq!(c2.hosts[2].id, "dev-2");

        // Rename local and remote host, then clear alias.
        remote.rename_host_state("local", "本机工作站").unwrap();
        remote.rename_host_state("dev-1", "公司 Mac").unwrap();
        let c_renamed = remote.status();
        assert_eq!(c_renamed.hosts[0].name, "本机工作站");
        assert_eq!(c_renamed.hosts[0].alias.as_deref(), Some("本机工作站"));
        assert_eq!(c_renamed.hosts[1].name, "公司 Mac");
        assert_eq!(c_renamed.hosts[1].alias.as_deref(), Some("公司 Mac"));

        // Re-pair same endpoint ep-1 with a new device_id -> deduplicates and preserves alias!
        let (id1_new, _, replaced_devs) = remote
            .upsert_host_state(sample_pairing("dev-1b", "mac1.local", "ep-1"))
            .unwrap();
        assert_eq!(id1_new, "dev-1b");
        assert_eq!(replaced_devs, vec!["dev-1".to_owned()]);
        let c_dedup = remote.status();
        assert_eq!(c_dedup.hosts.len(), 3);
        assert_eq!(c_dedup.hosts[1].id, "dev-1b");
        assert_eq!(c_dedup.hosts[1].name, "公司 Mac");
        assert_eq!(c_dedup.active_host_id, "dev-1b");

        // Clear alias on dev-1b -> falls back to cleaned rawHost.
        remote.rename_host_state("dev-1b", "   ").unwrap();
        let c_cleared = remote.status();
        assert_eq!(c_cleared.hosts[1].name, "mac1");
        assert_eq!(c_cleared.hosts[1].alias, None);

        // Switch to local and verify mode/active_host_id and unknown host rejection.
        assert!(remote.switch_host_state("local").unwrap());
        assert_eq!(remote.status().mode, "local");
        assert_eq!(remote.status().hosts[0].id, "local");
        assert!(remote.switch_host_state("missing").is_err());

        // Switch back to dev-1b, then forget dev-1b -> active falls back to "local".
        assert!(remote.switch_host_state("dev-1b").unwrap());
        assert!(remote.forget_host_state("local").is_err());
        let (removed, was_active) = remote.forget_host_state("dev-1b").unwrap();
        assert_eq!(removed.id, "dev-1b");
        assert!(was_active);
        let c_after = remote.status();
        assert_eq!(c_after.mode, "local");
        assert_eq!(c_after.active_host_id, "local");
        assert_eq!(c_after.hosts.len(), 2);
        assert_eq!(c_after.hosts[0].id, "local");
        assert_eq!(c_after.hosts[1].id, "dev-2");
    }

    #[test]
    fn parses_hub_polling_payloads() {
        let info = serde_json::json!({
            "machine": { "os": "Macos", "hostname": "studio.local" }
        });
        assert_eq!(
            parse_info_response(&info),
            (Some("macos"), Some("studio.local".to_owned()))
        );

        let questions = serde_json::json!({
            "items": [
                { "id": "q1", "status": "open" },
                { "id": "q2", "status": "answered" },
                { "id": "q3" }
            ]
        });
        assert_eq!(parse_open_questions_count(&questions), Some(2));

        let runs = serde_json::json!({
            "runs": [
                { "status": "awaiting_approval" },
                { "status": "paused" },
                { "status": "running", "waiting_human": true },
                { "status": "planning" },
                { "status": "completed" }
            ]
        });
        assert_eq!(parse_runs_counts(&runs), Some((3, 2)));

        let agents = serde_json::json!({
            "agents": [
                { "status": "running", "archived_at": null },
                { "status": "starting", "archived_at": null },
                { "status": "idle", "archived_at": null },
                { "status": "running", "archived_at": "2026-12-01T00:00:00Z" }
            ]
        });
        assert_eq!(parse_busy_agents_count(&agents), Some(2));
    }
}
