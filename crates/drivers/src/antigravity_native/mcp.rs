//! Global CrossAgents MCP registration for `agy`.
//!
//! agy 1.5.21 reads MCP servers only from `~/.gemini/config/mcp_config.json`
//! (`agy mcp add` writes that file for every session). `--settings` rejects
//! `mcpServers` (`unknown setting "mcpServers"`), so a session cannot pass its
//! own server list on the command line.
//!
//! Headless `agy` and `agy acp` were checked on 1.5.21: both start MCP servers
//! as child processes that inherit the agy process environment. The session
//! token and hub URL therefore go into that environment and nowhere else.
//! `agy mcp add --env` would write them into the shared file, which every agy
//! on the machine would then use, so this module never does that.
//!
//! `agy acp --login` blocks with no timeout of its own until a code is written
//! to its stdin (still waiting after 200 s). A logged-out CLI does not reach a
//! turn or an MCP handshake. Registration does not wait on login, and the
//! handshake tests drive `crossagents mcp` with credentials already in the
//! environment rather than a logged-out agy.

use std::io::Write;
use std::path::{Path, PathBuf};

use crossagents_core::McpServerSpec;
use serde_json::{Map, Value, json};

const SERVER_NAME: &str = "crossagents";
const SESSION_ENV: [&str; 2] = ["CROSSAGENTS_URL", "CROSSAGENTS_AGENT_TOKEN"];

/// The collaboration server to register, plus the credentials that stay in the
/// process environment.
pub(super) struct CollabMcp {
    pub command: String,
    pub args: Vec<String>,
    /// Inherited by this agy process and by the MCP children it spawns.
    pub env: Vec<(String, String)>,
}

/// Splits the hub's server list. `crossagents` is registered globally; every
/// other name cannot be mounted on this CLI and is named in a warning.
pub(super) fn split_servers(servers: &[McpServerSpec]) -> (Option<CollabMcp>, Vec<String>) {
    let mut collab = None;
    let mut unmounted = Vec::new();
    for server in servers {
        if server.name == SERVER_NAME {
            if collab.is_none() {
                collab = Some(CollabMcp {
                    command: server.command.display().to_string(),
                    args: server.args.clone(),
                    env: server
                        .env
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                });
            }
        } else {
            unmounted.push(server.name.clone());
        }
    }
    (collab, unmounted)
}

pub(super) fn unmounted_warning(names: &[String]) -> String {
    format!(
        "Antigravity CLI（agy）不能按会话挂载 MCP「{}」（只读取全局 ~/.gemini/config/mcp_config.json）。本次未挂载这些服务器；你全局配置里的其他 MCP 会保留。",
        names.join("、")
    )
}

/// The file agy will read beneath its process's home directory.
pub(super) fn config_path(env: &[(String, String)]) -> Result<PathBuf, String> {
    let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = env_value(env, home_key)
        .or_else(|| std::env::var(home_key).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            "cannot find the home directory for ~/.gemini/config/mcp_config.json".to_owned()
        })?;
    Ok(PathBuf::from(home)
        .join(".gemini")
        .join("config")
        .join("mcp_config.json"))
}

fn env_value(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(name, _)| {
            if cfg!(windows) {
                name.eq_ignore_ascii_case(key)
            } else {
                name == key
            }
        })
        .map(|(_, value)| value.clone())
        .filter(|value| !value.trim().is_empty())
}

/// Puts the session credentials on `env`, replacing a same-named variable.
/// Nothing here is written to disk.
pub(super) fn apply_session_env(env: &mut Vec<(String, String)>, session: &[(String, String)]) {
    for (key, value) in session {
        env.retain(|(name, _)| !name.eq_ignore_ascii_case(key));
        env.push((key.clone(), value.clone()));
    }
}

/// An unmounted session cannot accidentally use credentials inherited from the Hub or project.
pub(super) fn clear_session_env(env: &mut Vec<(String, String)>) {
    for key in SESSION_ENV {
        env.retain(|(name, _)| !name.eq_ignore_ascii_case(key));
        env.push((key.to_owned(), String::new()));
    }
}

/// Merges the CrossAgents server into `path`, keeping every other server and
/// every other top-level field. The entry is command and args only: session
/// credentials are not a parameter and cannot be stored.
///
/// Concurrent callers share an advisory lock and replace the file by rename, so
/// a reader sees the previous document or the next one.
pub(super) fn register(path: &Path, command: &str, args: &[String]) -> Result<(), String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("CrossAgents MCP command is empty".to_owned());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let lock_path = path.with_file_name(format!(
        "{}.lock",
        path.file_name()
            .ok_or_else(|| format!("MCP config path has no file name: {}", path.display()))?
            .to_string_lossy()
    ));
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|err| format!("cannot lock {}: {err}", lock_path.display()))?;
    lock.lock()
        .map_err(|err| format!("cannot lock {}: {err}", lock_path.display()))?;
    let result = register_locked(path, command, args);
    let _ = lock.unlock();
    result
}

fn register_locked(path: &Path, command: &str, args: &[String]) -> Result<(), String> {
    let mut updated = read_config(path)?;
    let root = updated
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()));
    let servers = servers
        .as_object_mut()
        .ok_or_else(|| format!("{} mcpServers is not an object", path.display()))?;
    let entry = json!({
        "args": args,
        "command": command,
        "disabled": false,
    });
    if servers.get(SERVER_NAME) == Some(&entry) {
        return Ok(());
    }
    servers.insert(SERVER_NAME.to_owned(), entry);
    let text = serde_json::to_string_pretty(&updated)
        .map_err(|err| format!("cannot encode {}: {err}", path.display()))?;
    // A matching entry returns above, before this write, so comments in an
    // unchanged file stay. A real change is canonical JSON.
    write_atomic(path, format!("{text}\n").as_bytes())
}

fn read_config(path: &Path) -> Result<Value, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Value::Object(Map::new()));
        }
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let stripped = strip_jsonc(&text);
    let value: Value = serde_json::from_str(&stripped)
        .map_err(|err| format!("invalid {}: {err}", path.display()))?;
    if !value.is_object() {
        return Err(format!("{} is not a JSON object", path.display()));
    }
    Ok(value)
}

/// agy accepts `//` comments, `/* */` comments and trailing commas in this file.
fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '/' => match chars.peek().copied() {
                Some('/') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                }
                Some('*') => {
                    chars.next();
                    let mut prev = '\0';
                    for next in chars.by_ref() {
                        if prev == '*' && next == '/' {
                            break;
                        }
                        prev = next;
                    }
                }
                _ => out.push(ch),
            },
            _ => out.push(ch),
        }
    }
    strip_trailing_commas(&out)
}

fn strip_trailing_commas(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == ',' {
            let mut look = chars.clone();
            let closer = loop {
                match look.next() {
                    Some(next) if next.is_whitespace() => {}
                    Some(next) => break next == '}' || next == ']',
                    None => break false,
                }
            };
            if closer {
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .ok_or_else(|| format!("MCP config path has no file name: {}", path.display()))?
        .to_string_lossy();
    let temporary = path.with_file_name(format!("{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let permissions = match std::fs::metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(format!("cannot read {} permissions: {err}", path.display())),
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|err| format!("cannot write {}: {err}", temporary.display()))?;
    let result = (|| {
        file.write_all(bytes)
            .map_err(|err| format!("cannot write {}: {err}", temporary.display()))?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)
                .map_err(|err| format!("cannot preserve {} permissions: {err}", path.display()))?;
        }
        file.sync_all()
            .map_err(|err| format!("cannot write {}: {err}", temporary.display()))?;
        drop(file);
        let mut attempt = 0;
        loop {
            match std::fs::rename(&temporary, path) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < 10 && cfg!(windows) => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(err) => {
                    return Err(format!("cannot replace {}: {err}", path.display()));
                }
            }
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_file(path: &Path) {
        std::fs::write(
            path,
            r#"{
  // the person's own server
  "mcpServers": {
    "agent-hud": {
      "command": "/bin/echo",
      "args": ["--mcp"],
      "env": {"GITHUB_TOKEN": "ghp_user"},
    },
  },
  "other": 1
}
"#,
        )
        .unwrap();
    }

    #[test]
    fn config_path_uses_the_process_home() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join(".gemini/config/mcp_config.json");
        let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let path = config_path(&[(home_key.to_owned(), dir.path().display().to_string())]).unwrap();
        assert_eq!(path, wanted);
    }

    #[test]
    fn registration_keeps_user_servers_and_strips_a_stored_session_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("mcp_config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let stale = r#"{
  "mcpServers": {
    "agent-hud": {
      "command": "/bin/echo",
      "args": ["--mcp"],
      "env": {"GITHUB_TOKEN": "ghp_user"}
    },
    "crossagents": {
      "command": "/old",
      "args": ["mcp"],
      "env": {
        "CROSSAGENTS_AGENT_TOKEN": "ca-session-secret-not-on-disk",
        "CROSSAGENTS_URL": "http://127.0.0.1:9"
      }
    }
  },
  "other": 1
}"#;
        std::fs::write(&path, stale).unwrap();
        register(&path, "/bin/crossagents", &["mcp".into()]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("ca-session-secret-not-on-disk"), "{text}");
        assert!(!text.contains("127.0.0.1:9"), "{text}");
        assert!(!text.contains("CROSSAGENTS_AGENT_TOKEN"), "{text}");
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["other"], 1);
        assert_eq!(
            value["mcpServers"]["agent-hud"]["env"]["GITHUB_TOKEN"],
            "ghp_user"
        );
        assert_eq!(
            value["mcpServers"]["crossagents"]["command"],
            "/bin/crossagents"
        );
        assert_eq!(value["mcpServers"]["crossagents"]["args"], json!(["mcp"]));
        assert_eq!(value["mcpServers"]["crossagents"]["disabled"], false);
        assert!(value["mcpServers"]["crossagents"].get("env").is_none());
    }

    #[test]
    fn a_matching_entry_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        let text = "{\n  // keep\n  \"mcpServers\": {\n    \"crossagents\": {\n      \"args\": [\"mcp\"],\n      \"command\": \"/bin/crossagents\",\n      \"disabled\": false\n    }\n  }\n}\n";
        std::fs::write(&path, text).unwrap();
        register(&path, "/bin/crossagents", &["mcp".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn registration_preserves_private_config_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        user_file(&path);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        register(&path, "/bin/crossagents", &["mcp".into()]).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_broken_config_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        let text = "{ this is not json";
        std::fs::write(&path, text).unwrap();
        let err = register(&path, "/bin/crossagents", &["mcp".into()]).unwrap_err();
        assert!(err.contains("invalid"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn concurrent_registration_keeps_every_user_server_and_one_crossagents_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        user_file(&path);
        std::thread::scope(|scope| {
            for index in 0..8 {
                let path = path.clone();
                scope.spawn(move || {
                    register(&path, &format!("/bin/crossagents-{index}"), &["mcp".into()]).unwrap();
                });
            }
        });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("CROSSAGENTS"), "{text}");
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["other"], 1);
        assert_eq!(
            value["mcpServers"]["agent-hud"]["env"]["GITHUB_TOKEN"],
            "ghp_user"
        );
        let command = value["mcpServers"]["crossagents"]["command"]
            .as_str()
            .unwrap();
        assert!(command.starts_with("/bin/crossagents-"), "{command}");
        assert!(value["mcpServers"]["crossagents"].get("env").is_none());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
