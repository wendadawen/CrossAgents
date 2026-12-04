//! `crossagents exec`: run a command under the local resource locks of this machine
//!
//! ```text
//! crossagents exec [--all-resources | --resource NAME[:shared|:exclusive] …] [--timeout 10m] [--receipt PATH] -- <command> …
//! ```
//!
//! A named resource comes from `CROSSAGENTS_RESOURCES`, the JSON array the hub puts in every
//! agent's environment (`crates/orchestrator/src/project.rs`):
//!
//! ```json
//! [{"name":"build","path":"C:\\…\\build\\cargo","access":"exclusive"}]
//! ```
//!
//! `--resource NAME=PATH[:access]` names a path directly, for use outside a run. The command
//! is executed as given — no shell in between, so quoting and exit codes are the caller's.
//! `--all-resources` acquires the complete project declaration, including its access modes.
//!
//! Exit codes: the command's own, `75` (`EX_TEMPFAIL`) when the lock did not come in time, and
//! `1` for a request the outer `exec` cannot serve (a resource it does not hold, an upgrade).
//! `--receipt` writes a typed execution result to a separate new file. The reader must own the
//! destination and only consume a complete receipt after this invocation finishes. A receipt
//! records execution observations and does not grant permission to execute anything.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Args;
use crossagents_core::exec::{
    Access, EXIT_TEMPFAIL, ExecError, ExecutionOutcome, ExecutionPhase, ExecutionReceipt,
    NotStartedReason, RESOURCES_ENV, Request, Resource, run_observed,
};
use serde::Deserialize;

#[derive(Debug, Clone, Args)]
pub struct ExecArgs {
    /// A resource to hold: `NAME`, `NAME:shared` or `NAME:exclusive` for one declared in
    /// CROSSAGENTS_RESOURCES; `NAME=PATH[:access]` names a path directly.
    #[arg(long = "resource", value_name = "NAME[:ACCESS]")]
    pub resource: Vec<String>,

    /// Hold every resource declared in CROSSAGENTS_RESOURCES using its declared access.
    /// Requires an explicit declaration; an empty array means no resource locks are needed.
    #[arg(long, conflicts_with = "resource")]
    pub all_resources: bool,

    /// How long to wait for the resources before giving up (exit code 75).
    #[arg(
        long,
        value_name = "TIME",
        default_value = "10m",
        value_parser = parse_timeout
    )]
    pub timeout: Duration,

    /// Write the execution receipt as JSON to a new file (no stdout/stderr redirection).
    /// A missing or incomplete receipt means that the outcome was not recorded.
    #[arg(long, value_name = "PATH")]
    pub receipt: Option<PathBuf>,

    /// The command and its arguments. Everything after `--` is passed through unchanged.
    #[arg(last = true, required = true, num_args = 1.., value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// Runs the subcommand and returns the exit code the CLI should end with.
pub async fn run_cli(args: ExecArgs) -> Result<i32> {
    // Reserve the caller's destination before launching. Never replace an existing file.
    let receipt_file = args
        .receipt
        .as_ref()
        .map(|path| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .context("cannot create execution receipt")
        })
        .transpose()?;
    let (receipt, result) = execute(&args).await;
    if let Some(mut file) = receipt_file
        && let Err(error) = write_receipt(&mut file, &receipt)
    {
        // A failed delivery must not turn an observed child exit into another shell code.
        eprintln!("error: cannot write execution receipt: {error}");
    }
    result
}

fn write_receipt(file: &mut File, receipt: &ExecutionReceipt) -> Result<()> {
    serde_json::to_writer(&mut *file, receipt)?;
    file.write_all(b"\n")?;
    file.flush()?;
    Ok(())
}

async fn execute(args: &ExecArgs) -> (ExecutionReceipt, Result<i32>) {
    let (locks_dir, request) = match resolve(args) {
        Ok(resolved) => resolved,
        Err((reason, error)) => {
            return (
                ExecutionReceipt::new(ExecutionOutcome::not_started(
                    ExecutionPhase::Resolve,
                    reason,
                )),
                Err(error),
            );
        }
    };
    let mut cmd = tokio::process::Command::new(&args.command[0]);
    cmd.args(&args.command[1..]);

    let (receipt, result) = run_observed(&locks_dir, &request, &mut cmd).await;
    let code = match result {
        Ok(status) => Ok(status.code().unwrap_or(1)),
        Err(error @ ExecError::Timeout { .. }) => {
            eprintln!("error: {error}");
            Ok(EXIT_TEMPFAIL)
        }
        Err(error @ ExecError::Nesting(_)) => {
            eprintln!("error: {error}");
            Ok(1)
        }
        Err(error) => Err(error.into()),
    };
    (receipt, code)
}

fn resolve(args: &ExecArgs) -> Result<(PathBuf, Request), (NotStartedReason, anyhow::Error)> {
    if args.command.is_empty() {
        return Err((
            NotStartedReason::InvalidRequest,
            anyhow::anyhow!("no command: crossagents exec [--resource NAME]… -- <command> …"),
        ));
    }
    let resources = resources(&args.resource, args.all_resources)
        .map_err(|error| (NotStartedReason::InvalidRequest, error))?;
    let locks_dir = locks_dir().map_err(|error| (NotStartedReason::ResourceIo, error))?;
    let mut request = Request::new(args.command.join(" "), resources);
    request.agent = env_non_empty("CROSSAGENTS_AGENT");
    request.run = env_non_empty("CROSSAGENTS_RUN");
    request.timeout = args.timeout;
    Ok((locks_dir, request))
}

#[derive(Debug, Deserialize)]
struct Declared {
    name: String,
    path: PathBuf,
    #[serde(default)]
    access: Option<Access>,
}

/// Where the lock directory lives, in the order the hub itself uses.
fn home() -> Result<PathBuf> {
    for variable in ["CROSSAGENTS_HUB_HOME", "CROSSAGENTS_HOME"] {
        if let Some(value) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(value));
        }
    }
    Ok(crossagents_hub::Paths::from_env()?.home)
}

/// `<home>/locks`, where the executor keeps its lock files.
pub(crate) fn locks_dir() -> Result<PathBuf> {
    Ok(home()?.join("locks"))
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// `--resource` entries resolved against `CROSSAGENTS_RESOURCES`.
fn resources(specs: &[String], all: bool) -> Result<Vec<Resource>> {
    let declared = declared()?;
    if all {
        return Ok(declared
            .with_context(|| {
                format!("{RESOURCES_ENV} is missing; the project execution contract was not supplied")
            })?
            .into_iter()
            .map(|r| Resource::new(r.name, r.path, r.access.unwrap_or_default()))
            .collect());
    }
    let declared = declared.unwrap_or_default();
    let mut resources = Vec::with_capacity(specs.len());
    for spec in specs {
        let resource = match parse_spec(spec)? {
            Spec::Direct { name, path, access } => {
                Resource::new(name, path, access.unwrap_or(Access::Exclusive))
            }
            Spec::Named { name, access } => {
                let Some(found) = declared.iter().find(|declared| declared.name == name) else {
                    let known: Vec<&str> = declared
                        .iter()
                        .map(|declared| declared.name.as_str())
                        .collect();
                    if known.is_empty() {
                        bail!(
                            "resource {name} is not declared: {RESOURCES_ENV} is empty \
                             (or name its path with --resource {name}=PATH)"
                        );
                    }
                    bail!(
                        "resource {name} is not declared in {RESOURCES_ENV} (declared: {})",
                        known.join(", ")
                    );
                };
                Resource::new(
                    name,
                    found.path.clone(),
                    access.or(found.access).unwrap_or(Access::Exclusive),
                )
            }
        };
        resources.push(resource);
    }
    Ok(resources)
}

fn declared() -> Result<Option<Vec<Declared>>> {
    match std::env::var(RESOURCES_ENV) {
        Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .map(Some)
            .with_context(|| format!("{RESOURCES_ENV} is not a JSON array of resources")),
        Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {RESOURCES_ENV}")),
    }
}

#[derive(Debug)]
enum Spec {
    Named {
        name: String,
        access: Option<Access>,
    },
    Direct {
        name: String,
        path: PathBuf,
        access: Option<Access>,
    },
}

fn parse_spec(text: &str) -> Result<Spec> {
    if let Some((name, rest)) = text.split_once('=') {
        if name.is_empty() || rest.is_empty() {
            bail!("--resource {text}: expected NAME=PATH[:shared|:exclusive]");
        }
        let (path, access) = split_access(rest);
        return Ok(Spec::Direct {
            name: name.to_owned(),
            path: PathBuf::from(path),
            access,
        });
    }
    let (name, access) = split_access(text);
    if name.is_empty() {
        bail!("--resource {text}: expected NAME[:shared|:exclusive]");
    }
    Ok(Spec::Named {
        name: name.to_owned(),
        access,
    })
}

/// `build:shared` → (`build`, shared); `C:\build` keeps its colon on Windows.
fn split_access(text: &str) -> (&str, Option<Access>) {
    match text.rsplit_once(':') {
        Some((head, tail)) => match parse_access(tail) {
            Some(access) => (head, Some(access)),
            None => (text, None),
        },
        None => (text, None),
    }
}

fn parse_access(text: &str) -> Option<Access> {
    match text {
        "shared" => Some(Access::Shared),
        "exclusive" => Some(Access::Exclusive),
        _ => None,
    }
}

/// `10m`, `30s`, `500ms`, `1h`, or a bare number of seconds.
fn parse_timeout(text: &str) -> Result<Duration, String> {
    let (number, scale) = if let Some(number) = text.strip_suffix("ms") {
        (number, 0.001)
    } else {
        match text.chars().next_back() {
            Some('s') => (&text[..text.len() - 1], 1.0),
            Some('m') => (&text[..text.len() - 1], 60.0),
            Some('h') => (&text[..text.len() - 1], 3600.0),
            _ => (text, 1.0),
        }
    };
    let value: f64 = number
        .parse()
        .map_err(|_| format!("{text}: expected a time like 30s, 10m or 1h"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{text}: expected a time like 30s, 10m or 1h"));
    }
    Ok(Duration::from_secs_f64(value * scale))
}
