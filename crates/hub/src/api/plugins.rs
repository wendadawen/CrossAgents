use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crossagents_api_types::{
    CliInfo, CliInstallAccepted, ListPluginsResponse, PluginInfo, SetPluginModelsRequest,
};
use crossagents_core::{CoreError, DriverKind};
use serde::Deserialize;

use super::{ApiResult, AppError, AppState};

#[derive(Deserialize, Default)]
pub(super) struct ListPluginsQuery {
    #[serde(default)]
    node: Option<String>,
}

pub(super) async fn list_plugins(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ListPluginsQuery>,
) -> ApiResult<Json<ListPluginsResponse>> {
    if let Some(node) = query
        .node
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(crate::nodes::builtin::LOCAL))
    {
        let plugins = state.remote_nodes.remote_plugins(node).await?;
        return Ok(Json(ListPluginsResponse { plugins }));
    }
    let registry = state.runtime.plugins();
    let mut plugins = Vec::new();
    for d in registry.defaults() {
        plugins.push(plugin_info(&state, d.as_ref()).await);
    }
    Ok(Json(ListPluginsResponse { plugins }))
}

async fn plugin_info(state: &AppState, d: &dyn crossagents_core::Driver) -> PluginInfo {
    let registry = state.runtime.plugins();
    let name = d.name();
    // What this plugin's install or upgrade is doing now, if one is running (in memory only:
    // after a restart nothing is, so this is `None`).
    let installing = state
        .installer
        .installing(name)
        .await
        .map(|action| action.as_str().to_owned());
    let status = d.cli_status().await;
    let found = status
        .as_ref()
        .and_then(|status| status.located.as_ref())
        .and_then(|located| located.version.clone());
    let config = registry.config(name);
    // A CLI older than the description's minimum is not registered: no models are offered
    // for it, and the row says why.
    let below_minimum = config.is_some_and(|config| config.too_old(found.as_deref()));
    let reported = if below_minimum {
        Vec::new()
    } else {
        state.accounts.offered_models(name).await
    };
    let all = if below_minimum {
        Vec::new()
    } else if registry.models_pinned(name) || reported.is_empty() {
        registry
            .get(name)
            .map(|drv| drv.models())
            .unwrap_or_default()
    } else {
        reported.clone()
    };
    let manual = if below_minimum {
        std::collections::HashSet::new()
    } else {
        state.accounts.manual_models(name).await
    };
    let selection = state.models.effective_selection(name, &all, &manual);
    // A CLI this machine does not have runs nothing unless an account already reported
    // discovered models (e.g. a relay account before the local CLI probe finishes).
    let models = if !below_minimum && (d.installed() || !reported.is_empty()) {
        state.models.filter_with_defaults(name, all.clone(), &manual)
    } else {
        Vec::new()
    };
    // What this version did when it ran here; the description's verified series only seeds
    // it.
    let standing = status
        .as_ref()
        .and_then(|status| status.located.as_ref())
        .zip(found.as_deref())
        .map(|(located, version)| {
            let verified = config.is_some_and(|config| {
                !config.verified.is_empty() && !config.unverified(Some(version))
            });
            state
                .cli_runs
                .standing(name, &located.path.display().to_string(), version, verified)
        });
    let self_checking = state.self_check.running(name).await;
    let cli = status.map(|status| CliInfo {
        installed: status.located.is_some(),
        probing: status.probing,
        path: status
            .located
            .as_ref()
            .map(|located| located.path.display().to_string()),
        source: status
            .located
            .as_ref()
            .map(|located| located.source.as_str().to_owned()),
        version: found.clone(),
        install_hint: status.install_hint,
        docs: status.docs,
        installed_via: status.installed_via,
        install_command: status.install_command,
        upgrade_command: status.upgrade_command,
        can_upgrade: status.can_upgrade,
        installing,
        described_by: status.described_by,
        min_version: config.and_then(|config| config.min_version.clone()),
        below_minimum,
        verified: config
            .map(|config| config.verified.clone())
            .filter(|series| !series.is_empty()),
        unverified: config.is_some_and(|config| config.unverified(found.as_deref())),
        version_status: standing.as_ref().map(|s| s.status.to_owned()),
        last_ok_at: standing.as_ref().and_then(|s| s.last_ok_at),
        last_protocol_fail_at: standing.as_ref().and_then(|s| s.last_protocol_fail_at),
        protocol_fail_message: standing.as_ref().and_then(|s| s.fail_message.clone()),
        last_good_version: standing.as_ref().and_then(|s| s.last_good_version.clone()),
        self_checking,
        self_check_status: standing
            .as_ref()
            .and_then(|s| s.self_check.as_ref().map(|c| c.status.clone())),
        self_check_message: standing
            .as_ref()
            .and_then(|s| s.self_check.as_ref().and_then(|c| c.message.clone())),
        self_check_at: standing
            .as_ref()
            .and_then(|s| s.self_check.as_ref().map(|c| c.checked_at)),
        self_check_latency_ms: standing
            .and_then(|s| s.self_check.and_then(|c| c.latency_ms)),
    });
    PluginInfo {
        name: name.to_owned(),
        models,
        all_models: all.clone(),
        selection,
        models_pinned: registry.models_pinned(name),
        driver: d.kind(),
        capabilities: d.capabilities(),
        multi_account: state.accounts.multi_account(name),
        // The ACP driver does not pass an effort on, so none is offered there.
        efforts: match d.kind() {
            DriverKind::AcpGeneric => Vec::new(),
            _ => registry
                .config(name)
                .map(|c| c.efforts.clone())
                .unwrap_or_default(),
        },
        // What the CLI or account reports each model takes (`with-cli`, `agy`, Codex
        // `models_cache.json`, Claude `initialize`, CodeBuddy `local_storage`): the profile's
        // list above is then only the fallback for models it did not name.
        efforts_by_model: match d.kind() {
            DriverKind::AcpGeneric => Default::default(),
            _ => {
                let mut by_model: std::collections::BTreeMap<String, Vec<String>> = all
                    .iter()
                    .filter_map(|model| d.model_efforts(model).map(|levels| (model.clone(), levels)))
                    .collect();
                for (model, levels) in state.accounts.offered_model_efforts(name).await {
                    by_model.insert(model, levels);
                }
                by_model
            }
        },
        // Only Codex has speed tiers; what its logins report per model (`service_tiers`).
        speeds_by_model: state.accounts.offered_model_speeds(name).await,
        cli,
    }
}

/// Sets which models a plugin offers (`All`, `None`, or `Selected`).
pub(super) async fn set_plugin_models(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<SetPluginModelsRequest>,
) -> ApiResult<Json<PluginInfo>> {
    let driver = state
        .runtime
        .plugins()
        .get(&name)
        .ok_or_else(|| CoreError::NotFound {
            kind: "plugin",
            id: name.clone(),
        })?;
    state.models.set_selection(&name, req.selection)?;
    state.accounts.publish_plugin_visibility_changed(&name).await?;
    Ok(Json(plugin_info(&state, driver.as_ref()).await))
}

/// `POST /v1/plugins/refresh`: looks for the CLIs again and asks each its version, in the
/// background. `202` at once, never waiting for a subprocess; every
/// probe that ends publishes `plugin.changed`, so a client re-reads `GET /v1/plugins` and
/// its rows turn into what the machine has now. `?plugin=<name>` looks for just that one.
///
/// Admin: it runs the CLIs' version commands here, as install and upgrade do.
pub(super) async fn refresh_plugins(
    State(state): State<Arc<AppState>>,
    Query(query): Query<RefreshPluginsQuery>,
) -> ApiResult<StatusCode> {
    let registry = state.runtime.plugins();
    let drivers = match &query.plugin {
        Some(name) => vec![registry.get(name).ok_or_else(|| CoreError::NotFound {
            kind: "plugin",
            id: name.clone(),
        })?],
        None => registry.defaults(),
    };
    for driver in drivers {
        state.refresher.start(state.bus.clone(), driver).await;
    }
    let accounts = state.accounts.clone();
    tokio::spawn(async move {
        let _ = accounts.detect_defaults().await;
    });
    Ok(StatusCode::ACCEPTED)
}

/// `POST /v1/plugins/{name}/self-check`: one short session on the plugin's CLI, in the
/// background, to see whether this version still talks with CrossAgents. `202` at once;
/// `plugin.changed` says when it started and when it ended, and `GET /v1/plugins` then
/// reports what it found (`version_status`). `409` while one is running or when the CLI
/// reports no version.
///
/// Admin: it runs the CLI here and spends a little of its quota.
pub(super) async fn self_check_plugin(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let registry = state.runtime.plugins();
    let driver = registry.get(&name).ok_or_else(|| CoreError::NotFound {
        kind: "plugin",
        id: name.clone(),
    })?;
    // The cheapest model it offers here, else whatever the CLI picks by itself.
    let manual = state.accounts.manual_models(&name).await;
    let model = state
        .models
        .filter_with_defaults(
            &name,
            crate::plugins::models::available(registry, &state.accounts, &name).await,
            &manual,
        )
        .into_iter()
        .find(|model| model.contains("haiku") || model.contains("mini"));
    let started = state
        .self_check
        .start(
            state.bus.clone(),
            state.cli_runs.clone(),
            state.accounts.clone(),
            driver,
            model,
        )
        .await;
    if !started {
        return Err(CoreError::Conflict(format!(
            "{name} cannot be checked now: a check is running, or its CLI reports no version"
        ))
        .into());
    }
    Ok(StatusCode::ACCEPTED)
}

#[derive(Debug, Deserialize)]
pub(super) struct RefreshPluginsQuery {
    /// One plugin to look for again; every plugin when absent.
    plugin: Option<String>,
}

/// `POST /v1/plugins/{name}/install`: runs the description's install command on this machine
/// (admin: it executes a program here). `202` once it starts; the event stream says how it
/// went.
pub(super) async fn install_plugin(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<(StatusCode, Json<CliInstallAccepted>)> {
    run_cli_job(&state, &name, crate::plugins::install::Action::Install).await
}

/// `POST /v1/plugins/{name}/upgrade`: the same for the upgrade command, when the description
/// has one and the CLI is one of its own installs.
pub(super) async fn upgrade_plugin(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> ApiResult<(StatusCode, Json<CliInstallAccepted>)> {
    run_cli_job(&state, &name, crate::plugins::install::Action::Upgrade).await
}

async fn run_cli_job(
    state: &AppState,
    name: &str,
    action: crate::plugins::install::Action,
) -> ApiResult<(StatusCode, Json<CliInstallAccepted>)> {
    let registry = state.runtime.plugins();
    let not_found = || CoreError::NotFound {
        kind: "plugin",
        id: name.to_owned(),
    };
    let config = registry.config(name).ok_or_else(not_found)?;
    let driver = registry.get(name).ok_or_else(not_found)?;
    let status = driver.cli_status().await.ok_or_else(|| {
        AppError::bad_request(format!("{name} launches no CLI that this machine installs"))
    })?;
    let argv = match action {
        crate::plugins::install::Action::Install => status.install_command.clone(),
        crate::plugins::install::Action::Upgrade => status.upgrade_command.clone(),
    }
    .ok_or_else(|| match action {
        crate::plugins::install::Action::Install => AppError::bad_request(format!(
            "the description of {name} says no way to install it on this machine"
        )),
        crate::plugins::install::Action::Upgrade => AppError::from(CoreError::Conflict(format!(
            "{name} cannot be upgraded here: {}",
            why_not_upgradable(&status)
        ))),
    })?;
    let job = crate::plugins::install::JobSpec {
        plugin: name.to_owned(),
        action,
        argv: argv.clone(),
        described_by: config.described_by.clone(),
        proxy: state.network.default_proxy(),
    };
    state
        .installer
        .start(state.bus.clone(), driver.clone(), job)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(CliInstallAccepted {
            plugin: name.to_owned(),
            action: action.as_str().to_owned(),
            argv,
        }),
    ))
}

/// Why the GUI (and this API) does not offer an upgrade for what was found.
fn why_not_upgradable(status: &crossagents_core::CliStatus) -> String {
    match status.located.as_ref().map(|found| found.source.as_str()) {
        Some("bundled") => {
            "it is the copy the desktop app ships; update the desktop app instead".to_owned()
        }
        Some("config") | Some("env") => {
            "it is the program your configuration names, so the hub does not touch it".to_owned()
        }
        _ => "no install method in its description matches where it was found".to_owned(),
    }
}
