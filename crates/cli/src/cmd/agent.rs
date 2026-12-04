use std::path::PathBuf;

use anyhow::{Context as _, Result};
use clap::{Args, Subcommand};
use crossagents_api_types::{Agent, CreateAgentRequest, ListAgentsResponse};

use super::Context;
use crate::output::{local_time, or_dash, print_json, print_table};

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Register a new agent.
    Add(Box<AddArgs>),
    /// List agents.
    Ls,
    /// Show one agent.
    Show { id: String },
    /// Remove an agent (stops it first).
    Rm { id: String },
    /// Start the agent's session.
    Start { id: String },
    /// Stop the agent's session.
    Stop { id: String },
    /// Interrupt the agent's current turn.
    Cancel { id: String },
}

#[derive(Debug, Args)]
pub struct AddArgs {
    pub name: String,
    /// Prepare a new session for a work group.
    #[arg(long)]
    pub team: bool,
    /// Plugin that runs the agent, e.g. `claude`, `codex` or `codebuddy`.
    #[arg(long)]
    pub plugin: String,
    /// Driver to use: `codex-native`, `claude-native`, `codebuddy-native`,
    /// `cursor-native`, `antigravity-native` or `acp-generic`;
    /// defaults to the plugin's `driver` (native for built-in plugins, `acp-generic` otherwise).
    #[arg(long)]
    pub driver: Option<String>,
    /// Model, e.g. `opus` or `haiku`.
    #[arg(long)]
    pub model: Option<String>,
    /// Working directory; defaults to the current directory.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Account the agent runs under (see `crossagents account ls`).
    #[arg(long)]
    pub account: Option<String>,
}

pub async fn run(ctx: &Context, cmd: AgentCommand) -> Result<()> {
    let client = ctx.client()?;
    match cmd {
        AgentCommand::Add(args) => {
            let args = *args;
            let cwd = match args.cwd {
                Some(cwd) => cwd.display().to_string(),
                None => std::env::current_dir()
                    .context("cannot read current directory")?
                    .display()
                    .to_string(),
            };
            let req = CreateAgentRequest {
                name: Some(args.name),
                topic: None,
                plugin: args.plugin,
                driver: args.driver,
                model: args.model,
                cwd,
                config: match &args.account {
                    Some(account) => serde_json::json!({ "account": account }),
                    None => serde_json::Value::Null,
                },
                worktree: None,
            };
            let path = if args.team { "/v1/team-agents" } else { "/v1/agents" };
            let agent: Agent = client.post(path, &req).await?;
            if ctx.json {
                return print_json(&agent);
            }
            println!("added agent {} ({})", agent.name, agent.id);
        }
        AgentCommand::Ls => {
            let list: ListAgentsResponse = client.get("/v1/agents").await?;
            if ctx.json {
                return print_json(&list);
            }
            if list.agents.is_empty() {
                println!("no agents; add one with `crossagents agent add`");
                return Ok(());
            }
            let rows: Vec<Vec<String>> = list
                .agents
                .iter()
                .map(|entry| {
                    let a = &entry.agent;
                    vec![
                        a.name.clone(),
                        a.plugin.clone(),
                        or_dash(a.model.as_deref()),
                        enum_name(&a.status),
                        a.cwd.display().to_string(),
                    ]
                })
                .collect();
            print_table(&["NAME", "PLUGIN", "MODEL", "STATUS", "CWD"], &rows);
        }
        AgentCommand::Show { id } => {
            let agent: Agent = client.get(&format!("/v1/agents/{id}")).await?;
            if ctx.json {
                return print_json(&agent);
            }
            println!("name:    {}", agent.name);
            println!("id:      {}", agent.id);
            println!("plugin:  {}", agent.plugin);
            println!("driver:  {}", or_dash(agent.driver.as_deref()));
            println!("model:   {}", or_dash(agent.model.as_deref()));
            println!("status:  {}", enum_name(&agent.status));
            println!("cwd:     {}", agent.cwd.display());
            println!("created: {}", local_time(agent.created_at));
        }
        AgentCommand::Start { id } => {
            let agent: Agent = client
                .post_empty(&format!("/v1/agents/{id}/start"))
                .await?;
            if ctx.json {
                return print_json(&agent);
            }
            println!("{} is {}", agent.name, enum_name(&agent.status));
        }
        AgentCommand::Stop { id } => {
            client
                .post_ack(&format!("/v1/agents/{id}/stop"))
                .await?;
            if !ctx.json {
                println!("stopped {id}");
            }
        }
        AgentCommand::Cancel { id } => {
            client
                .post_ack(&format!("/v1/agents/{id}/cancel"))
                .await?;
            if !ctx.json {
                println!("cancelled the current turn of {id}");
            }
        }
        AgentCommand::Rm { id } => {
            client.delete(&format!("/v1/agents/{id}")).await?;
            if ctx.json {
                return print_json(&serde_json::json!({ "removed": id }));
            }
            println!("removed agent {id}");
        }
    }
    Ok(())
}

/// The serde name of a unit enum, e.g. `AgentStatus::Idle` -> `idle`.
pub fn enum_name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}
