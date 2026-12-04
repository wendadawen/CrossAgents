use anyhow::Result;
use chrono::Utc;
use crossagents_api_types::{Agent, AgentStatus, HubInfo, ListAgentsResponse, Transcript};
use serde_json::json;

use super::running_hub;
use crate::client::Client;
use crate::cmd::Context;
use crate::output::{duration, print_json};

pub(super) async fn run(ctx: &Context) -> Result<()> {
    let running = running_hub(&ctx.paths).await?;
    let hub_running = running.is_some();
    let runtimes = crossagents_drivers::host::records(&ctx.paths.runtimes());
    // `/v1/health` only says the hub answers. The version, its start time and the sessions
    // are behind the token, so each may come back empty on its own.
    let client = match &running {
        Some(_) => ctx.client().ok(),
        None => None,
    };
    let info = match &client {
        Some(client) => client.get::<HubInfo>("/v1/info").await.ok(),
        None => None,
    };
    let agents = match &client {
        Some(client) => client
            .get::<ListAgentsResponse>("/v1/agents")
            .await
            .map(|list| list.agents.into_iter().map(|entry| entry.agent).collect::<Vec<_>>())
            .ok(),
        None => None,
    };
    // One request per session in error; there are rarely any.
    let errors = match (&client, &agents) {
        (Some(client), Some(list)) => error_reasons(client, list).await,
        _ => Vec::new(),
    };
    let uptime = info
        .as_ref()
        .map(|i| (Utc::now() - i.started_at).num_seconds().max(0) as u64);
    if ctx.json {
        let runtimes: Vec<_> = runtimes
            .iter()
            .map(|r| {
                json!({
                    "id": r.id, "label": r.label, "owner": r.owner, "host_pid": r.host_pid,
                    "pid": r.child_pid, "started_at": r.started_at, "isolation": r.isolation,
                    "exited": r.exited,
                })
            })
            .collect();
        let sessions = agents.as_deref().map(|list| {
            let t = Tally::of(list);
            json!({
                "total": t.total, "archived": t.archived,
                "running": t.running, "starting": t.starting,
                "idle": t.idle, "error": t.error, "stopped": t.stopped,
            })
        });
        let errors: Vec<_> = errors
            .iter()
            .map(|e| json!({ "agent": e.name, "error": e.reason }))
            .collect();
        let value = match &running {
            Some((hub, _)) => json!({
                "running": true, "port": hub.port, "pid": hub.pid,
                "version": info.as_ref().map(|i| i.version.clone()), "uptime_secs": uptime,
                "home": ctx.paths.home, "sessions": sessions, "errors": errors,
                "runtimes": runtimes,
            }),
            None => json!({ "running": false, "home": ctx.paths.home, "runtimes": runtimes }),
        };
        return print_json(&value);
    }
    match running {
        Some((hub, _)) => {
            println!("hub:     running");
            println!("port:    {}", hub.port);
            println!("pid:     {}", hub.pid);
            match (&info, uptime) {
                (Some(i), Some(secs)) => {
                    println!("version: {}", i.version);
                    println!("uptime:  {}", duration(secs));
                }
                // The token is not the one this hub issued, so `/v1/info` refused.
                _ => println!("version: unknown (cannot read /v1/info)"),
            }
            println!("home:    {}", ctx.paths.home.display());
        }
        None => {
            println!("hub:     stopped");
            println!("home:    {}", ctx.paths.home.display());
        }
    }
    match &agents {
        Some(list) => {
            println!();
            let t = Tally::of(list);
            let archived = if t.archived > 0 {
                format!(", {} archived", t.archived)
            } else {
                String::new()
            };
            println!("sessions: {}{archived}", t.total);
            let counts: Vec<String> = [
                (t.running, "running"),
                (t.starting, "starting"),
                (t.idle, "idle"),
                (t.error, "error"),
                (t.stopped, "stopped"),
            ]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, label)| format!("{n} {label}"))
            .collect();
            if !counts.is_empty() {
                println!("  {}", counts.join(" · "));
            }
            let busy: Vec<&str> = list
                .iter()
                .filter(|a| matches!(a.status, AgentStatus::Running | AgentStatus::Starting))
                .map(|a| a.name.as_str())
                .collect();
            if !busy.is_empty() {
                println!("working: {}", brief(&busy));
            }
            if !errors.is_empty() {
                println!("in error:");
                for e in &errors {
                    println!("  {}: {}", e.name, e.reason);
                }
            }
        }
        None if hub_running => {
            println!();
            println!("sessions: unknown (cannot read /v1/agents)");
        }
        None => {}
    }
    if !runtimes.is_empty() {
        println!();
        println!("agent processes ({}):", runtimes.len());
        for r in &runtimes {
            let pid = r
                .child_pid
                .map_or_else(|| "-".to_owned(), |p| p.to_string());
            let state = if r.exited {
                "ended, waiting for the hub"
            } else {
                "running"
            };
            println!(
                "  pid {pid:<7} {}  since {}  {state}  [{}]",
                r.label,
                r.started_at.format("%Y-%m-%d %H:%M"),
                r.isolation
            );
        }
    }
    Ok(())
}

/// How many sessions are in each state, and how many are archived. Archived ones are out of
/// the lists and always stopped, so they are counted apart rather than as a state.
#[derive(Default)]
pub(super) struct Tally {
    pub(super) total: usize,
    pub(super) archived: usize,
    pub(super) running: usize,
    pub(super) starting: usize,
    pub(super) idle: usize,
    pub(super) error: usize,
    pub(super) stopped: usize,
}

impl Tally {
    pub(super) fn of(agents: &[Agent]) -> Self {
        let mut tally = Self::default();
        for agent in agents {
            tally.total += 1;
            if agent.archived_at.is_some() {
                tally.archived += 1;
                continue;
            }
            match agent.status {
                AgentStatus::Running => tally.running += 1,
                AgentStatus::Starting => tally.starting += 1,
                AgentStatus::Idle => tally.idle += 1,
                AgentStatus::Error => tally.error += 1,
                AgentStatus::Stopped => tally.stopped += 1,
            }
        }
        tally
    }
}

/// Why each session in error is: its transcript's `error`, which also covers a failure before
/// the first turn (a CLI that could not be started).
struct Reason {
    name: String,
    reason: String,
}

async fn error_reasons(client: &Client, agents: &[Agent]) -> Vec<Reason> {
    /// A stuck hub should not turn one command into an endless wait.
    const MAX: usize = 20;
    futures::future::join_all(
        agents
            .iter()
            .filter(|a| a.status == AgentStatus::Error)
            .take(MAX)
            .map(|agent| async move {
                let reason = client
                    .get::<Transcript>(&format!("/v1/agents/{}/transcript", agent.id))
                    .await
                    .ok()
                    .and_then(|t| t.latest_error().map(|(msg, _)| msg.to_owned()))
                    .unwrap_or_else(|| "no reason recorded".to_owned());
                Reason {
                    name: agent.name.clone(),
                    reason: first_line(&reason),
                }
            }),
    )
    .await
}

/// One line, cut short: status is read in a terminal.
pub(super) fn first_line(text: &str) -> String {
    const WIDTH: usize = 120;
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= WIDTH {
        return line.to_owned();
    }
    let head: String = line.chars().take(WIDTH - 1).collect();
    format!("{head}…")
}

/// Names in one line, ten at most.
pub(super) fn brief(names: &[&str]) -> String {
    const MAX: usize = 10;
    if names.len() <= MAX {
        return names.join(", ");
    }
    format!(
        "{}, and {} more",
        names[..MAX].join(", "),
        names.len() - MAX
    )
}
