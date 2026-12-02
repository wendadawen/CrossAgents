//! Device credential management.
use super::Context;
use crate::output::{print_json, print_table};
use anyhow::{Result, anyhow};
use clap::{Subcommand, ValueEnum};
use crossagents_api_types::{
    CreateDeviceRequest, CreateDeviceResponse, Device, DeviceLevel, ListDevicesResponse,
    SetDeviceLevelRequest,
};

/// A permission level as typed on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LevelArg {
    Read,
    Write,
    Admin,
}

impl From<LevelArg> for DeviceLevel {
    fn from(level: LevelArg) -> Self {
        match level {
            LevelArg::Read => Self::Read,
            LevelArg::Write => Self::Write,
            LevelArg::Admin => Self::Admin,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    Add {
        name: String,
        #[arg(long, value_enum, default_value_t = LevelArg::Write)]
        level: LevelArg,
    },
    List,
    /// Change an active device's permission level (`read`, `write`, `admin`).
    Level {
        id: String,
        #[arg(value_enum)]
        level: LevelArg,
    },
    Revoke {
        id: String,
    },
}
pub async fn run(ctx: &Context, cmd: DeviceCommand) -> Result<()> {
    let client = ctx.client()?;
    match cmd {
        DeviceCommand::Add { name, level } => {
            let req = CreateDeviceRequest {
                name,
                level: Some(level.into()),
                os: None,
            };
            let created: CreateDeviceResponse = client.post("/v1/devices", &req).await?;
            if ctx.json {
                return print_json(&created);
            }
            println!(
                "added device {} ({})",
                created.device.name, created.device.id
            );
            println!("Token (shown only once; save it now): {}", created.token);
        }
        DeviceCommand::List => {
            let list: ListDevicesResponse = client.get("/v1/devices").await?;
            if ctx.json {
                return print_json(&list);
            }
            let rows = list
                .devices
                .iter()
                .map(|d| vec![d.id.clone(), d.name.clone(), d.level.word().to_string()])
                .collect::<Vec<_>>();
            print_table(&["ID", "NAME", "LEVEL"], &rows);
        }
        DeviceCommand::Level { id, level } => {
            let list: ListDevicesResponse = client.get("/v1/devices").await?;
            let device = resolve_device(&list.devices, &id)?;
            let req = SetDeviceLevelRequest {
                level: level.into(),
            };
            let updated: Device = client
                .post(&format!("/v1/devices/{}/level", device.id), &req)
                .await?;
            if ctx.json {
                return print_json(&updated);
            }
            println!(
                "updated device {} ({}) to {}",
                updated.name,
                updated.id,
                updated.level.word()
            );
        }
        DeviceCommand::Revoke { id } => {
            let list: ListDevicesResponse = client.get("/v1/devices").await?;
            let device = resolve_device(&list.devices, &id)?;
            let revoked: Device = client
                .delete_json(&format!("/v1/devices/{}", device.id))
                .await?;
            if ctx.json {
                return print_json(&revoked);
            }
            println!("revoked device {} ({})", revoked.name, revoked.id);
        }
    }
    Ok(())
}

fn resolve_device<'a>(devices: &'a [Device], id: &str) -> Result<&'a Device> {
    if let Some(d) = devices.iter().find(|d| d.id == id) {
        return Ok(d);
    }
    devices
        .iter()
        .find(|d| d.name == id)
        .ok_or_else(|| anyhow!("device {id:?} not found; use its id"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    #[test]
    fn device_arguments() {
        let cli =
            Cli::try_parse_from(["crossagents", "device", "add", "laptop", "--json"]).unwrap();
        assert!(cli.json);
        assert!(
            matches!(cli.command, Command::Device(DeviceCommand::Add { level, .. }) if level == LevelArg::Write)
        );
        for level in ["read", "write", "admin"] {
            assert!(
                Cli::try_parse_from(["crossagents", "device", "add", "x", "--level", level,])
                    .is_ok()
            );
        }
        for args in [
            vec!["crossagents", "device", "list", "--json"],
            vec!["crossagents", "device", "revoke", "laptop"],
        ] {
            assert!(Cli::try_parse_from(args).is_ok());
        }
        assert!(
            Cli::try_parse_from(["crossagents", "device", "add", "x", "--level", "root"]).is_err()
        );
        assert!(
            Cli::try_parse_from(["crossagents", "device", "add", "x", "--kind", "client"]).is_err()
        );
    }
}
