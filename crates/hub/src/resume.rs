//! The command that carries a session on in its own CLI, in a terminal (docs/TODO.md §十五):
//! `GET /v1/agents/{key}/resume-command`. The hub keeps each session's native id and resumes
//! by it; a person can do the same with the vendor's CLI, given the directory, the account's
//! config directory and the proxy the hub would use. Nothing here runs anything.
//!
//! What goes into the command is chosen, not copied: of the session's environment only the
//! config directories, a relay's endpoint and the proxies, so no token is ever printed (an
//! account's login stays in its directory, which the command only names; a relay's key is
//! never in the command).
//!
//! The command gets exactly the session's account environment: it first unsets every routing,
//! credential and config-directory variable the person's terminal may carry (`ANTHROPIC_*`,
//! `OPENAI_API_KEY`, `CODEX_HOME`, … see [`crossagents_core::terminal_unset_names`]), then sets
//! the account's own.

use std::path::{Path, PathBuf};

use crossagents_api_types::{ResumeCommandResponse, ResumeEnv};
use crossagents_core::DriverKind;

/// Where an account keeps its login: the only account variables a command carries.
const CONFIG_DIRS: [&str; 5] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "CODEBUDDY_CONFIG_DIR",
    "QODER_CONFIG_DIR",
    // A Claude relay account's endpoint (the host is not a secret; its key is).
    "ANTHROPIC_BASE_URL",
];
/// Where a relay account's key goes: the one variable the command leaves alone, because the
/// person sets it (the command says so) instead of finding the key in the command.
const RELAY_KEY_VARS: [&str; 2] = ["ANTHROPIC_AUTH_TOKEN", crossagents_core::RELAY_KEY_ENV];
/// Proxies, as the hub hands them to the CLI.
const PROXIES: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    PowerShell,
    Sh,
}

impl Shell {
    /// PowerShell on Windows (what its terminal opens), `sh` elsewhere.
    pub fn here() -> Self {
        if cfg!(windows) {
            Self::PowerShell
        } else {
            Self::Sh
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::PowerShell => "powershell",
            Self::Sh => "sh",
        }
    }

    fn quote(self, s: &str) -> String {
        match self {
            Self::PowerShell => format!("'{}'", s.replace('\'', "''")),
            Self::Sh => format!("'{}'", s.replace('\'', r"'\''")),
        }
    }
}

/// What the hub knows about the session, gathered by `Runtime::resume_command`.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub name: String,
    /// Not a CLI the hub runs (`external`): nothing to resume it with.
    pub external: bool,
    /// `None`: its plugin has no driver here.
    pub kind: Option<DriverKind>,
    /// The driver's `resume` capability.
    pub resumes: bool,
    pub session_id: Option<String>,
    /// `config.context_lost`: its next session will be a new one.
    pub context_lost: Option<String>,
    pub cwd: PathBuf,
    pub cwd_exists: bool,
    /// Archived away from its workspace: a lead copied for a run, whose checkout went.
    pub moved_away: bool,
    /// How the hub launches the CLI (`claude.exe`, or `node cli.js`); `None`: not found.
    pub program: Option<Vec<String>>,
    /// The session's environment and the proxy, unfiltered: [`build`] keeps what it may print.
    pub env: Vec<(String, String)>,
    /// The routing, credential and config-directory variables this machine's environment has
    /// ([`crossagents_core::inherited_account_env_keys`]): the command unsets them too.
    pub inherited: Vec<String>,
    /// The hub has the session open now.
    pub live: bool,
    /// Where the CLI keeps the session's file, when it was found.
    pub session_file: Option<PathBuf>,
}

pub fn build(f: &Facts, shell: Shell) -> ResumeCommandResponse {
    let mut out = ResumeCommandResponse {
        shell: shell.name().to_owned(),
        cwd: f.cwd.display().to_string(),
        session_id: f.session_id.clone(),
        ..ResumeCommandResponse::default()
    };
    let summary = printable_env(&f.env);
    out.env = summary.env;
    match command(f, shell, &out.env, &unset_names(f, &out.env)) {
        Ok(command) => out.command = Some(command),
        Err(why) => {
            out.unavailable = Some(why);
            return out;
        }
    }
    if let Some(var) = relay_key_var(&f.env) {
        out.notes.push(format!(
            "中转账号的密钥不会写进命令：先在这个终端里设置环境变量 {var}（填这个账号的密钥）再运行"
        ));
    }
    if summary.stripped {
        out.notes
            .push("代理地址里的用户名和密码没有写进命令，需要的话自己补上".into());
    }
    if summary.direct_override {
        out.notes
            .push("该会话配置为「直连」，若你当前终端里设了系统或环境代理请先取消后再运行".into());
    }
    if summary.has_socks_proxy
        && f.kind
            .is_some_and(|k| k != DriverKind::AntigravityNative)
    {
        out.notes.push(
            "该 CLI 在独立终端中不能直接使用 socks5:// 代理；在 CrossAgents 内会自动走内置本地网关，终端里请改填 http:// 代理端口".into(),
        );
    }
    if f.live {
        out.notes.push(format!(
            "{} 现在在 hub 里开着：两边同时用同一个会话会互相覆盖，先在 GUI 里停掉它，再在终端里接着聊",
            f.name
        ));
    }
    if let Some(file) = &f.session_file
        && is_claude_flavor(f.kind)
        && file
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|dir| !is_project_dir_of(&dir.to_string_lossy(), &f.cwd))
    {
        out.notes.push(format!(
            "会话文件在 {}：CLI 按当前目录列出会话，在这个目录直接打开恢复列表可能看不到它，按 id 恢复不受影响",
            file.display()
        ));
    }
    if shell == Shell::PowerShell && !out.env.is_empty() {
        out.notes
            .push("命令里用 $env: 设的变量会留在这个 PowerShell 窗口里".into());
    }
    out
}

/// The command, or why there is none. The checks go from what can never work to what the
/// person can fix.
fn command(
    f: &Facts,
    shell: Shell,
    env: &[ResumeEnv],
    unset: &[String],
) -> Result<String, String> {
    let name = &f.name;
    if f.external {
        return Err(format!(
            "{name} 是外部接入的会话，CrossAgents 不知道它的 CLI 怎么恢复"
        ));
    }
    let Some(kind) = f.kind else {
        return Err(format!("{name} 的插件在这台机器上没有可用的驱动"));
    };
    if !f.resumes {
        return Err(format!(
            "{name} 的驱动（{kind}）不能恢复会话：进程停了，上下文就没了"
        ));
    }
    let resume: Vec<String> = match kind {
        DriverKind::ClaudeNative | DriverKind::CodebuddyNative | DriverKind::QoderNative => {
            vec!["--resume".into()]
        }
        DriverKind::CodexNative => vec!["resume".into()],
        DriverKind::CursorNative => vec!["--resume".into()],
        DriverKind::AntigravityNative => vec!["--conversation".into()],
        DriverKind::AcpGeneric => {
            return Err(format!(
                "{kind} 驱动的 CLI 没有在终端里按 session id 接着聊的命令"
            ));
        }
    };
    let Some(id) = &f.session_id else {
        return Err(format!("{name} 还没开过会话，没有可以恢复的 session id"));
    };
    if let Some(why) = &f.context_lost {
        return Err(format!("原来的上下文已经带不回来：{why}"));
    }
    if !f.cwd_exists {
        let mut why = format!("目录 {} 不在了", f.cwd.display());
        if f.moved_away {
            why.push_str("：复制的主导在 run 结束后检出被删掉了。先在这里点「恢复对话」，hub 会重建检出，之后再复制命令");
        }
        return Err(why);
    }
    let Some(program) = f.program.as_ref().filter(|p| !p.is_empty()) else {
        return Err(format!("这台机器上找不到 {name} 用的 CLI"));
    };
    let mut argv = program.clone();
    // `codex app-server` is how the hub talks to Codex; a person talks to `codex` itself.
    if kind == DriverKind::CodexNative && argv.last().is_some_and(|a| a == "app-server") {
        argv.pop();
    }
    // A Codex relay account is a custom model provider; the driver passes it as `-c`
    // overrides, and so does the command. The key is not among them.
    if kind == DriverKind::CodexNative
        && let Some(base_url) = f
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == crossagents_core::RELAY_BASE_URL_ENV)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    {
        argv.extend(crossagents_drivers::codex_native::relay_overrides(base_url));
    }
    argv.extend(resume);
    argv.push(id.clone());
    let args = argv
        .iter()
        .map(|a| quote_arg(shell, a))
        .collect::<Vec<_>>()
        .join(" ");
    let cwd = f.cwd.display().to_string();
    Ok(match shell {
        Shell::PowerShell => {
            let mut parts = vec![format!("Set-Location -LiteralPath {}", shell.quote(&cwd))];
            if !unset.is_empty() {
                parts.push(format!(
                    "Remove-Item {} -ErrorAction SilentlyContinue",
                    unset
                        .iter()
                        .map(|name| format!("Env:{name}"))
                        .collect::<Vec<_>>()
                        .join(",")
                ));
            }
            parts.extend(
                env.iter()
                    .map(|e| format!("$env:{} = {}", e.name, shell.quote(&e.value))),
            );
            parts.push(format!("& {args}"));
            parts.join("; ")
        }
        Shell::Sh => {
            let unset: String = unset.iter().map(|name| format!("-u {name} ")).collect();
            let vars: String = env
                .iter()
                .map(|e| format!("{}={} ", e.name, shell.quote(&e.value)))
                .collect();
            // `env` unsets what the terminal carries, then sets the account's own.
            format!("cd {} && env {unset}{vars}{args}", shell.quote(&cwd))
        }
    })
}

/// The relay key variable the session sets, if it is a relay account's: the command leaves
/// the person to set it.
fn relay_key_var(env: &[(String, String)]) -> Option<&'static str> {
    RELAY_KEY_VARS
        .iter()
        .find(|var| env.iter().any(|(k, v)| k == *var && !v.is_empty()))
        .copied()
}

/// What the command unsets first: every routing, credential and config-directory variable of
/// the person's own, except what it sets itself and the relay key variable.
fn unset_names(f: &Facts, printed: &[ResumeEnv]) -> Vec<String> {
    let key_var = relay_key_var(&f.env);
    let mut names = crossagents_core::terminal_unset_names(&f.inherited);
    names.retain(|name| {
        !printed.iter().any(|e| e.name.eq_ignore_ascii_case(name))
            && key_var.is_none_or(|var| !var.eq_ignore_ascii_case(name))
    });
    names
}

/// Plain flags stay as they are (`--resume`), so the command reads like one typed by hand.
fn quote_arg(shell: Shell, arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !arg.starts_with('.');
    if plain && arg.starts_with('-') {
        arg.to_owned()
    } else {
        shell.quote(arg)
    }
}

struct PrintableEnvSummary {
    env: Vec<ResumeEnv>,
    stripped: bool,
    direct_override: bool,
    has_socks_proxy: bool,
}

/// The config directories and proxies of `env` (last winning value per key), whether a proxy's
/// credentials were stripped, whether explicit `"direct"` suppressed proxies, and whether a
/// proxy URL uses SOCKS.
fn printable_env(env: &[(String, String)]) -> PrintableEnvSummary {
    let direct_no_proxy = env
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"))
        .is_some_and(|(_, v)| v.trim() == "*");
    let mut resolved_proxies: Vec<(String, String)> = Vec::new();
    let mut direct_by_empty = false;
    for key in PROXIES {
        if let Some((_, val)) = env.iter().rev().find(|(k, _)| k == key) {
            if val.trim().is_empty() {
                direct_by_empty = true;
            } else {
                resolved_proxies.push(((*key).to_owned(), val.clone()));
            }
        }
    }
    let direct_override = direct_no_proxy || (direct_by_empty && resolved_proxies.is_empty());

    let mut out: Vec<ResumeEnv> = Vec::new();
    let mut stripped = false;
    let mut has_socks_proxy = false;
    let mut seen_config: Vec<String> = Vec::new();
    for (name, _) in env.iter().rev() {
        if CONFIG_DIRS.contains(&name.as_str()) && !seen_config.contains(name) {
            if let Some((_, value)) = env.iter().rev().find(|(k, _)| k == name)
                && !value.is_empty()
            {
                seen_config.push(name.clone());
                out.push(ResumeEnv {
                    name: name.clone(),
                    value: value.clone(),
                });
            }
        }
    }
    out.reverse();

    if !direct_override {
        for (name, value) in resolved_proxies {
            has_socks_proxy |= crossagents_drivers::process::is_socks_proxy_url(&value);
            let (clean, had) = without_credentials(&value);
            stripped |= had;
            out.push(ResumeEnv {
                name,
                value: clean,
            });
        }
    }

    PrintableEnvSummary {
        env: out,
        stripped,
        direct_override,
        has_socks_proxy,
    }
}

/// `http://user:pass@host:8080` → `http://host:8080`, preserving `rsplit_once('@')` so
/// passwords containing `/`, `?`, or `#` never bypass stripping.
fn without_credentials(url: &str) -> (String, bool) {
    let (scheme, rest) = url.split_once("://").map_or(("", url), |(s, r)| (s, r));
    if let Some((_creds, after_at)) = rest.rsplit_once('@') {
        let host_prefix = after_at.split(['/', '?', '#']).next().unwrap_or("");
        if !host_prefix.is_empty() {
            let clean = if scheme.is_empty() {
                after_at.to_owned()
            } else {
                format!("{scheme}://{after_at}")
            };
            return (clean, true);
        }
    }
    (url.to_owned(), false)
}

fn is_claude_flavor(kind: Option<DriverKind>) -> bool {
    matches!(
        kind,
        Some(DriverKind::ClaudeNative | DriverKind::CodebuddyNative | DriverKind::QoderNative)
    )
}

/// Whether `folder` (a name under `<config>/projects/`) is where the CLI keeps `cwd`'s
/// sessions. The CLIs spell it differently — Claude Code `C--repo--crossagents-…`, CodeBuddy
/// `c-Users-me-.crossagents-…` — so only letters and digits are compared, in any case.
pub fn is_project_dir_of(folder: &str, cwd: &Path) -> bool {
    let key = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    key(folder) == key(&cwd.display().to_string())
}

/// `<config>/projects/*/<id>.jsonl`, for a Claude-flavoured CLI whose config directory is
/// `config`.
pub fn find_session_file(config: &Path, id: &str) -> Option<PathBuf> {
    let file = format!("{id}.jsonl");
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path().join(&file))
        .find(|p| p.is_file())
}

/// The config directory a Claude-flavoured CLI uses with `env`: the account's, else the one
/// the hub was started with, else the default under the user's home.
pub fn claude_config_dir(kind: DriverKind, env: &[(String, String)]) -> Option<PathBuf> {
    let (var, default) = match kind {
        // An account's own directory, never the person's own `~/.claude` / `~/.qoder`.
        DriverKind::ClaudeNative => ("CLAUDE_CONFIG_DIR", None),
        DriverKind::QoderNative => ("QODER_CONFIG_DIR", None),
        // CodeBuddy runs on the machine's login.
        DriverKind::CodebuddyNative => ("CODEBUDDY_CONFIG_DIR", Some(".codebuddy")),
        _ => return None,
    };
    let own = env
        .iter()
        .rev()
        .find(|(k, v)| k == var && !v.is_empty())
        .map(|(_, v)| PathBuf::from(v));
    match default {
        None => own,
        Some(default) => own
            .or_else(|| std::env::var_os(var).map(PathBuf::from))
            .or_else(|| dirs::home_dir().map(|h| h.join(default))),
    }
}

/// The proxy the hub hands a CLI of `kind`: its own when it was started with one (children
/// inherit it), else the system proxy it passes on (`crossagents_drivers::process::system_proxy_env`).
pub fn proxy_env(kind: Option<DriverKind>) -> Vec<(String, String)> {
    let own: Vec<(String, String)> = PROXIES
        .iter()
        .filter_map(|k| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| ((*k).to_owned(), v))
        })
        .collect();
    if !own.is_empty() || kind.is_none() {
        return own;
    }
    crossagents_drivers::process::system_proxy_env()
        .into_iter()
        .filter(|(k, _)| PROXIES.contains(&k.as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(dir: &Path) -> Facts {
        Facts {
            name: "Rex".into(),
            kind: Some(DriverKind::ClaudeNative),
            resumes: true,
            session_id: Some("0b5c-11".into()),
            cwd: dir.to_path_buf(),
            cwd_exists: true,
            program: Some(vec![r"C:\Users\me\.local\bin\claude.exe".into()]),
            env: vec![
                (
                    "CLAUDE_CONFIG_DIR".into(),
                    r"C:\Users\me\.claude-work".into(),
                ),
                ("CROSSAGENTS_TOKEN".into(), "secret-token".into()),
                ("ANTHROPIC_API_KEY".into(), "sk-ant-secret".into()),
                ("CARGO_TARGET_DIR".into(), r"C:\repo\target".into()),
                ("HTTPS_PROXY".into(), "http://127.0.0.1:7890".into()),
            ],
            ..Facts::default()
        }
    }

    #[test]
    fn powershell_goes_to_the_directory_unsets_the_persons_own_and_sets_the_account() {
        let f = claude(Path::new(r"C:\work\it's here"));
        let r = build(&f, Shell::PowerShell);
        assert_eq!(r.unavailable, None);
        let command = r.command.clone().unwrap();
        assert!(
            command.starts_with(r"Set-Location -LiteralPath 'C:\work\it''s here'; Remove-Item Env:"),
            "{command}"
        );
        assert!(
            command.ends_with(r"-ErrorAction SilentlyContinue; $env:CLAUDE_CONFIG_DIR = 'C:\Users\me\.claude-work'; $env:HTTPS_PROXY = 'http://127.0.0.1:7890'; & 'C:\Users\me\.local\bin\claude.exe' --resume '0b5c-11'"),
            "{command}"
        );
        // Routing and credential variables of the person's own are unset; what the command
        // sets itself is not.
        for name in ["Env:ANTHROPIC_API_KEY", "Env:ANTHROPIC_BASE_URL", "Env:OPENAI_API_KEY", "Env:CODEX_HOME", "Env:CLAUDE_CODE_USE_BEDROCK"] {
            assert!(command.contains(name), "{name} not unset: {command}");
        }
        assert!(!command.contains("Env:CLAUDE_CONFIG_DIR"), "{command}");
        assert_eq!(r.shell, "powershell");
        let names: Vec<&str> = r.env.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["CLAUDE_CONFIG_DIR", "HTTPS_PROXY"]);
    }

    #[test]
    fn no_secret_reaches_the_command() {
        let r = build(&claude(Path::new("/w")), Shell::Sh);
        let command = r.command.unwrap();
        for secret in ["secret-token", "sk-ant-secret", "CARGO_TARGET_DIR"] {
            assert!(!command.contains(secret), "{command}");
        }
        assert!(command.starts_with("cd '/w' && env -u ANTHROPIC_API_KEY -u "), "{command}");
        assert!(
            command.ends_with("CLAUDE_CONFIG_DIR='C:\\Users\\me\\.claude-work' HTTPS_PROXY='http://127.0.0.1:7890' 'C:\\Users\\me\\.local\\bin\\claude.exe' --resume '0b5c-11'"),
            "{command}"
        );
        // The variables the person's own terminal has are unset by name, the hub's own
        // inherited ones among them.
        let mut f = claude(Path::new("/w"));
        f.inherited = vec!["ANTHROPIC_DEFAULT_FOO_MODEL".into()];
        let command = build(&f, Shell::Sh).command.unwrap();
        assert!(command.contains("-u ANTHROPIC_DEFAULT_FOO_MODEL "), "{command}");
    }

    #[test]
    fn a_claude_relay_prints_its_endpoint_and_never_its_key() {
        let mut f = claude(Path::new("/w"));
        f.env = vec![
            ("CLAUDE_CONFIG_DIR".into(), "/accounts/relay".into()),
            ("ANTHROPIC_BASE_URL".into(), "https://relay.example.com/anthropic".into()),
            ("ANTHROPIC_AUTH_TOKEN".into(), "sk-relay-secret-0123".into()),
        ];
        let r = build(&f, Shell::Sh);
        let command = r.command.unwrap();
        assert!(!command.contains("sk-relay-secret"), "{command}");
        assert!(!r.env.iter().any(|e| e.value.contains("sk-relay-secret")));
        assert!(command.contains("ANTHROPIC_BASE_URL='https://relay.example.com/anthropic'"), "{command}");
        // The variable the person sets with the key is left alone; the rest are unset.
        assert!(!command.contains("-u ANTHROPIC_AUTH_TOKEN"), "{command}");
        assert!(command.contains("-u ANTHROPIC_API_KEY"), "{command}");
        assert!(
            r.notes.iter().any(|n| n.contains("ANTHROPIC_AUTH_TOKEN") && n.contains("不会写进命令")),
            "{:?}",
            r.notes
        );
    }

    #[test]
    fn a_codex_relay_is_resumed_with_its_provider_overrides_and_no_key() {
        let mut f = claude(Path::new("/w"));
        f.kind = Some(DriverKind::CodexNative);
        f.program = Some(vec!["codex".into(), "app-server".into()]);
        f.env = vec![
            ("CODEX_HOME".into(), "/accounts/relay".into()),
            (crossagents_core::RELAY_BASE_URL_ENV.into(), "https://relay.example.com/v1".into()),
            (crossagents_core::RELAY_KEY_ENV.into(), "sk-relay-secret-0123".into()),
        ];
        let r = build(&f, Shell::Sh);
        let command = r.command.unwrap();
        assert!(!command.contains("sk-relay-secret"), "{command}");
        assert!(command.contains("model_providers.crossagents_relay.base_url="), "{command}");
        assert!(command.contains("'resume' '0b5c-11'"), "{command}");
        assert!(!command.contains("-u CROSSAGENTS_RELAY_KEY"), "{command}");
        assert!(r.notes.iter().any(|n| n.contains("CROSSAGENTS_RELAY_KEY")), "{:?}", r.notes);
    }

    #[test]
    fn a_proxy_loses_its_password() {
        let mut f = claude(Path::new("/w"));
        f.env = vec![(
            "HTTPS_PROXY".into(),
            "http://me:hunter2@proxy.corp:8080/".into(),
        )];
        let r = build(&f, Shell::Sh);
        assert!(!r.command.as_deref().unwrap().contains("hunter2"));
        assert_eq!(r.env[0].value, "http://proxy.corp:8080/");
        assert!(
            r.notes.iter().any(|n| n.contains("用户名和密码")),
            "{:?}",
            r.notes
        );

        // Passwords containing `/`, `?`, `#` still get stripped cleanly, and last override wins.
        f.env = vec![
            ("HTTPS_PROXY".into(), "http://old:p1@old.corp:8080".into()),
            ("HTTPS_PROXY".into(), "socks5://me:p/a?s#s@proxy.corp:1080".into()),
        ];
        let r = build(&f, Shell::Sh);
        assert!(!r.command.as_deref().unwrap().contains("p/a?s#s"));
        assert!(!r.command.as_deref().unwrap().contains("old.corp"));
        assert_eq!(r.env[0].value, "socks5://proxy.corp:1080");
        assert!(r.notes.iter().any(|n| n.contains("socks5://")));
    }

    #[test]
    fn codex_is_resumed_with_its_subcommand_not_the_app_server() {
        let mut f = claude(Path::new("/w"));
        f.kind = Some(DriverKind::CodexNative);
        f.program = Some(vec!["codex".into(), "app-server".into()]);
        f.env = vec![("CODEX_HOME".into(), "/h/.codex-2".into())];
        let r = build(&f, Shell::Sh);
        let command = r.command.unwrap();
        assert!(command.ends_with("CODEX_HOME='/h/.codex-2' 'codex' 'resume' '0b5c-11'"), "{command}");
        assert!(command.contains("-u OPENAI_API_KEY "), "{command}");
        assert!(!command.contains("-u CODEX_HOME"), "{command}");
    }

    #[test]
    fn cursor_is_resumed_with_its_chat_id() {
        let mut f = claude(Path::new("/w"));
        f.kind = Some(DriverKind::CursorNative);
        f.program = Some(vec!["agent".into()]);
        f.env.clear();
        let r = build(&f, Shell::Sh);
        let command = r.command.unwrap();
        assert!(command.ends_with("'agent' --resume '0b5c-11'"), "{command}");
    }

    #[test]
    fn qoder_is_resumed_with_its_config_dir_and_session_id() {
        let mut f = claude(Path::new("/w"));
        f.kind = Some(DriverKind::QoderNative);
        f.program = Some(vec!["qodercli".into()]);
        f.env = vec![
            ("QODER_CONFIG_DIR".into(), "/h/.qoder-work".into()),
            ("QODER_PERSONAL_ACCESS_TOKEN".into(), "secret-pat".into()),
        ];
        let r = build(&f, Shell::Sh);
        let command = r.command.unwrap();
        assert!(
            command.ends_with("QODER_CONFIG_DIR='/h/.qoder-work' 'qodercli' --resume '0b5c-11'"),
            "{command}"
        );
        // The person's own Qoder credentials are unset, not carried.
        assert!(command.contains("-u QODER_PERSONAL_ACCESS_TOKEN "), "{command}");
        assert!(!command.contains("secret-pat"));
    }

    #[test]
    fn each_reason_it_cannot_be_done_is_said() {
        let base = claude(Path::new("/w"));
        let why = |change: &dyn Fn(&mut Facts)| {
            let mut f = base.clone();
            change(&mut f);
            let r = build(&f, Shell::PowerShell);
            assert!(r.command.is_none(), "{r:?}");
            r.unavailable.unwrap()
        };
        assert!(why(&|f| f.session_id = None).contains("还没开过会话"));
        assert!(why(&|f| f.resumes = false).contains("不能恢复会话"));
        assert!(why(&|f| f.kind = Some(DriverKind::AcpGeneric)).contains("没有在终端里"));
        assert!(why(&|f| f.external = true).contains("外部接入"));
        assert!(
            why(&|f| f.context_lost = Some("run「x」删除了".into())).contains("run「x」删除了")
        );
        assert!(why(&|f| f.cwd_exists = false).contains("不在了"));
        let moved = why(&|f| {
            f.cwd_exists = false;
            f.moved_away = true;
        });
        assert!(moved.contains("恢复对话"), "{moved}");
        assert!(why(&|f| f.program = None).contains("找不到"));
    }

    #[test]
    fn says_when_the_session_file_is_kept_for_another_directory() {
        let mut f = claude(Path::new(r"C:\repo"));
        // Forward slashes: a separator on every platform, so the folder is found on the
        // machine the test runs on too (a backslash is only one on Windows).
        f.session_file = Some(PathBuf::from(
            "C:/Users/me/.claude/projects/C--repo--crossagents-worktrees-ab12-integration/0b5c-11.jsonl",
        ));
        f.live = true;
        let r = build(&f, Shell::PowerShell);
        assert!(
            r.notes.iter().any(|n| n.contains("会话文件在")),
            "{:?}",
            r.notes
        );
        assert!(
            r.notes.iter().any(|n| n.contains("停掉它")),
            "{:?}",
            r.notes
        );

        f.session_file = Some(PathBuf::from(
            "C:/Users/me/.claude/projects/C--repo/0b5c-11.jsonl",
        ));
        let r = build(&f, Shell::PowerShell);
        assert!(
            !r.notes.iter().any(|n| n.contains("会话文件在")),
            "{:?}",
            r.notes
        );
    }

    #[test]
    fn resolves_direct_override_and_config_dir_last_value() {
        let mut f = claude(Path::new("/w"));
        f.env = vec![
            ("HTTPS_PROXY".into(), "http://127.0.0.1:7890".into()),
            ("HTTPS_PROXY".into(), String::new()),
            ("NO_PROXY".into(), "*".into()),
            ("CLAUDE_CONFIG_DIR".into(), "/old".into()),
            ("CLAUDE_CONFIG_DIR".into(), "/new".into()),
        ];
        let r = build(&f, Shell::Sh);
        assert_eq!(r.env.len(), 1);
        assert_eq!(r.env[0].name, "CLAUDE_CONFIG_DIR");
        assert_eq!(r.env[0].value, "/new");
        assert!(!r.command.as_deref().unwrap().contains("7890"));
        assert!(r.notes.iter().any(|n| n.contains("直连")));
    }

    #[test]
    fn finds_the_session_file_under_any_project() {
        let config = tempfile::tempdir().unwrap();
        let project = config.path().join("projects").join("C--wt-a");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("abc.jsonl"), "{}\n").unwrap();
        assert_eq!(
            find_session_file(config.path(), "abc"),
            Some(project.join("abc.jsonl"))
        );
        assert_eq!(find_session_file(config.path(), "nope"), None);
        // Claude Code's spelling, and CodeBuddy's as found on a real machine.
        assert!(is_project_dir_of(
            "C--Users-me-repo-x",
            Path::new(r"C:\Users\me\repo.x")
        ));
        assert!(is_project_dir_of(
            "c-Users-linkkzhu-.crossagents-chats-01a166d7",
            Path::new(r"C:\Users\linkkzhu\.crossagents\chats\01a166d7")
        ));
        assert!(!is_project_dir_of(
            "C--repo--crossagents-worktrees-ab12-integration",
            Path::new(r"C:\repo")
        ));
    }
}
