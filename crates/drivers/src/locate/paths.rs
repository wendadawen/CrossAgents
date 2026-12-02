//! Path discovery, Windows registry `PATH` lookup, wrapper shims, and glob expansion.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::process::find_in_path_in;

use super::Machine;

pub(super) fn same_dir(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// How long what the registry says `PATH` is stays good: lookups come in bursts (every
/// plugin, several times per `GET /v1/plugins`), and each read starts two `reg` processes.
#[cfg(windows)]
const REGISTRY_PATH_TTL: Duration = Duration::from_secs(30);

/// `PATH` as Windows now has it (the user's, then the machine's), or `None` where there is
/// no registry to read.
pub(super) fn registry_path() -> Option<Vec<PathBuf>> {
    #[cfg(windows)]
    {
        type Cached = Option<(Instant, Option<Vec<PathBuf>>)>;
        static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
        {
            let cache = CACHE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((at, dirs)) = cache.as_ref()
                && at.elapsed() < REGISTRY_PATH_TTL
            {
                return dirs.clone();
            }
        }
        let user = reg_path(r"HKCU\Environment");
        let machine =
            reg_path(r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
        let dirs = (user.is_some() || machine.is_some()).then(|| {
            registry_dirs(user.as_deref(), machine.as_deref(), &|name| {
                std::env::var(name).ok()
            })
        });
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, cached_dirs)) = cache.as_ref()
            && at.elapsed() < REGISTRY_PATH_TTL
        {
            return cached_dirs.clone();
        }
        *cache = Some((Instant::now(), dirs.clone()));
        dirs
    }
    #[cfg(not(windows))]
    {
        type Cached = Option<(Instant, Vec<PathBuf>)>;
        static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
        const UNIX_PATH_TTL: Duration = Duration::from_secs(30);
        {
            let cache = CACHE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((at, dirs)) = cache.as_ref()
                && at.elapsed() < UNIX_PATH_TTL
            {
                return (!dirs.is_empty()).then(|| dirs.clone());
            }
        }
        let dirs = unix_extra_path_dirs();
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, cached_dirs)) = cache.as_ref()
            && at.elapsed() < UNIX_PATH_TTL
        {
            return (!cached_dirs.is_empty()).then(|| cached_dirs.clone());
        }
        *cache = Some((Instant::now(), dirs.clone()));
        (!dirs.is_empty()).then_some(dirs)
    }
}

/// Common CLI bin directories on macOS/Linux that GUI-launched processes (`launchd` / systemd)
/// often omit from `PATH` (Homebrew, nvm, fnm, volta, bun, npm global, cargo, pip/uv).
#[cfg(not(windows))]
fn unix_extra_path_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push_if_dir = |dir: PathBuf| {
        if dir.is_dir() && !out.iter().any(|existing| existing == &dir) {
            out.push(dir);
        }
    };
    for fixed in [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
    ] {
        push_if_dir(PathBuf::from(fixed));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in [
            ".local/bin",
            ".cargo/bin",
            ".volta/bin",
            ".bun/bin",
            ".npm-global/bin",
            ".pnpm",
            "Library/pnpm",
            ".asdf/shims",
            ".mise/shims",
            ".opencode/bin",
        ] {
            push_if_dir(home.join(rel));
        }
        for (root, suffix) in [
            (home.join(".nvm/versions/node"), "bin"),
            (home.join(".fnm/node-versions"), "installation/bin"),
        ] {
            if let Ok(entries) = std::fs::read_dir(&root) {
                let mut versions: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join(suffix))
                    .filter(|p| p.is_dir())
                    .collect();
                versions.sort();
                versions.reverse();
                for dir in versions {
                    push_if_dir(dir);
                }
            }
        }
    }
    out
}

/// `Path` under `key` as `reg query` prints it.
#[cfg(windows)]
fn reg_path(key: &str) -> Option<String> {
    use crossagents_core::process::NoWindow;
    // The hub runs without a console: without this every lookup flashes a window.
    let output = std::process::Command::new("reg")
        .no_window()
        .args(["query", key, "/v", "Path"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_reg_path(&String::from_utf8_lossy(&output.stdout))
}

/// The value in `reg query`'s output: `    Path    REG_EXPAND_SZ    C:\a;%USERPROFILE%\b`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn parse_reg_path(reg: &str) -> Option<String> {
    reg.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("Path") {
            return None;
        }
        let kind = words.next()?;
        if !kind.starts_with("REG_") {
            return None;
        }
        // Everything after the type, which may hold spaces of its own.
        let at = line.find(kind)? + kind.len();
        Some(line[at..].trim().to_owned())
    })
}

/// The directories the user's and the machine's `PATH` name: `%VAR%` expanded (a name that
/// is not set contributes nothing, as Windows does), in order, without repeats.
#[cfg(any(windows, test))]
pub(super) fn registry_dirs(
    user: Option<&str>,
    machine: Option<&str>,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for value in [user, machine].into_iter().flatten() {
        for part in expand_path_text(value, lookup).split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let dir = PathBuf::from(part.trim_matches('"'));
            if !dirs.iter().any(|have| same_dir(have, &dir)) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

/// `text` with `%VAR%` replaced; a variable that is not set becomes nothing.
#[cfg(any(windows, test))]
pub(super) fn expand_path_text(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut name = String::new();
        let mut closed = false;
        for c in chars.by_ref() {
            if c == '%' {
                closed = true;
                break;
            }
            name.push(c);
        }
        if !closed {
            out.push('%');
            out.push_str(&name);
            break;
        }
        out.push_str(&lookup(&name).unwrap_or_default());
    }
    out
}

pub(super) fn display(path: &Path) -> String {
    path.display().to_string()
}

/// `path` behind the npm wrapper `shim` names, as the arguments that run the real program.
pub(super) fn shim(name: &str, path: &Path, machine: &Machine) -> Option<Vec<String>> {
    match name {
        "codex-vendor" => codex_vendor(path).map(|real| vec![display(&real)]),
        "batch-exe" => batch_exe(path).map(|real| vec![display(&real)]),
        "node-script" => npm_script(path).map(|script| {
            let node = find_in_path_in("node", Some(&machine.path_dirs()));
            vec![display(&node), display(&script)]
        }),
        _ => None,
    }
}

/// The program a `.cmd` / `.bat` wrapper hands its arguments to, when all it does is start
/// one `.exe` with `%*` (npm puts such a wrapper on `PATH` for `with-cli`). Rust will not
/// pass a newline to a batch file, and `cmd.exe` would mangle `%`, `^` and `&` anyway, so
/// the program behind it is started directly.
pub(super) fn batch_exe(found: &Path) -> Option<PathBuf> {
    let is_batch = found
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    if !is_batch {
        return None;
    }
    let text = String::from_utf8_lossy(&std::fs::read(found).ok()?).into_owned();
    let dir = found.parent()?;
    for line in text.lines() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if line.is_empty()
            || line.starts_with('@')
            || line.starts_with("::")
            || lower.starts_with("rem ")
        {
            continue;
        }
        let (program, rest) = match line.strip_prefix('"') {
            Some(quoted) => {
                let end = quoted.find('"')?;
                (&quoted[..end], &quoted[end + 1..])
            }
            None => line.split_once(char::is_whitespace).unwrap_or((line, "")),
        };
        if !rest.contains("%*") {
            continue;
        }
        let program = match program
            .strip_prefix("%~dp0")
            .or_else(|| program.strip_prefix("%dp0%"))
        {
            // `\` is a separator in a batch file whatever platform reads it, so it is
            // turned into `/` before joining (`Path` on Unix would keep it in the name).
            Some(relative) => dir.join(relative.trim_start_matches(['\\', '/']).replace('\\', "/")),
            None => PathBuf::from(program),
        };
        let is_exe = program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
        if is_exe && program.is_file() {
            return Some(program);
        }
    }
    None
}

/// The real `codex` behind an npm wrapper. npm installs `codex` as a Node script
/// (`codex.cmd` / `codex.ps1` on Windows) that starts the vendor binary as a child; killing
/// the script would leave that child running, so the binary is started directly.
fn codex_vendor(found: &Path) -> Option<PathBuf> {
    let ext = found
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase);
    let package = if matches!(ext.as_deref(), Some("cmd" | "ps1" | "bat")) {
        found
            .parent()?
            .join("node_modules")
            .join("@openai")
            .join("codex")
    } else {
        let real = std::fs::canonicalize(found).ok()?;
        if real.file_name()? != "codex.js" {
            return None;
        }
        real.parent()?.parent()?.to_path_buf()
    };
    let exe = if cfg!(windows) { "codex.exe" } else { "codex" };
    let mut vendors = vec![package.join("vendor")];
    // Platform packages: nested under the package, or hoisted next to it.
    for scope in [
        package.join("node_modules").join("@openai"),
        package.parent()?.to_path_buf(),
    ] {
        let Ok(entries) = std::fs::read_dir(&scope) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("codex-") {
                vendors.push(entry.path().join("vendor"));
            }
        }
    }
    for vendor in vendors {
        let Ok(triples) = std::fs::read_dir(&vendor) else {
            continue;
        };
        for triple in triples.flatten() {
            for dir in ["bin", "codex"] {
                let candidate = triple.path().join(dir).join(exe);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// The script behind an npm shim (`.cmd` on Windows). Run through `node` directly, the
/// arguments skip `cmd.exe`'s quoting, which a JSON argument or a long prompt does not
/// survive.
///
/// The wrapper names the script it runs (`"%_prog%" "%dp0%\..\@scope\pkg\bin\cli.js" %*`),
/// which covers every npm package. CodeBuddy's wrapper is the one form that does not, so
/// its known path stays as the fallback.
fn npm_script(shim: &Path) -> Option<PathBuf> {
    let is_cmd = shim
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"));
    if !is_cmd {
        return None;
    }
    if let Some(script) = wrapper_script(shim) {
        return Some(script);
    }
    let script = shim
        .parent()?
        .join("node_modules")
        .join("@tencent-ai")
        .join("codebuddy-code")
        .join("bin")
        .join("codebuddy");
    script.is_file().then_some(script)
}

/// The file an npm `.cmd` wrapper runs with node: the quoted `%dp0%\...` path on the line
/// that starts the program, resolved beside the wrapper. Executables are skipped — the same
/// wrapper also names `node.exe` itself.
fn wrapper_script(shim: &Path) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(&std::fs::read(shim).ok()?).into_owned();
    let dir = shim.parent()?;
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("%_prog%") && !lower.contains("%~dp0%") {
            continue;
        }
        for quoted in line.split('"').skip(1).step_by(2) {
            let Some(rest) = strip_dp0(quoted) else {
                continue;
            };
            let path = normalize(dir.join(rest.replace('\\', std::path::MAIN_SEPARATOR_STR)));
            let runnable = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| {
                    !["exe", "cmd", "bat", "com", "ps1"]
                        .iter()
                        .any(|bad| ext.eq_ignore_ascii_case(bad))
                })
                .unwrap_or(true);
            if runnable && path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// What follows `%dp0%\` (or `%~dp0%\`) in a wrapper's quoted path.
fn strip_dp0(quoted: &str) -> Option<&str> {
    let lower = quoted.to_ascii_lowercase();
    for prefix in ["%~dp0%\\", "%~dp0%/", "%dp0%\\", "%dp0%/"] {
        if lower.starts_with(prefix) {
            return Some(&quoted[prefix.len()..]);
        }
    }
    None
}

/// `a\b\..\c` → `a\c`: a wrapper's `%dp0%\..` stays in the path it names.
fn normalize(path: PathBuf) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The files `pattern` names: `~`, `%VAR%`, `$VAR` and `*` (one directory level) expanded.
/// Empty when a variable in it is not set: the pattern names nothing on this system.
pub(super) fn expand(pattern: &str, machine: &Machine) -> Vec<PathBuf> {
    let Some(text) = expand_vars(pattern, machine) else {
        return Vec::new();
    };
    let mut paths = vec![PathBuf::new()];
    for component in Path::new(&text).components() {
        let part = component.as_os_str();
        if part == "*" {
            let mut next = Vec::new();
            for base in &paths {
                let dir = if base.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    base.as_path()
                };
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                let mut found: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| base.join(entry.file_name()))
                    .collect();
                found.sort();
                next.extend(found);
            }
            paths = next;
        } else {
            for path in &mut paths {
                path.push(part);
            }
        }
    }
    if cfg!(windows) {
        paths = paths.into_iter().flat_map(windows_candidates).collect();
    }
    paths
}

/// The files one `paths` entry names on Windows: an entry point is an `.exe`, a `.cmd` or a
/// `.bat`, so an extensionless entry names all three before the file itself.
///
/// A `.ps1` is never one: Cursor's agent installs `agent.ps1` beside `agent.cmd`, and the
/// PowerShell execution policy refuses to run the script, which reads as "no version"
pub(super) fn windows_candidates(path: PathBuf) -> Vec<PathBuf> {
    match path.extension().and_then(|ext| ext.to_str()) {
        None => {
            let mut candidates = Vec::with_capacity(4);
            for ext in ["exe", "cmd", "bat"] {
                candidates.push(path.with_extension(ext));
            }
            candidates.push(path);
            candidates
        }
        Some(ext) if ext.eq_ignore_ascii_case("ps1") => Vec::new(),
        Some(_) => vec![path],
    }
}

pub(crate) fn first_file(pattern: &str, machine: &Machine) -> Option<PathBuf> {
    expand(pattern, machine)
        .into_iter()
        .find(|path| path.is_file())
}

/// `~`, `%VAR%` and `$VAR` (or `${VAR}`) replaced; `None` when one of them is not set.
fn expand_vars(text: &str, machine: &Machine) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '~' if out.is_empty() => out.push_str(&display(&machine.home()?)),
            '%' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('%') => break,
                        Some(c) => name.push(c),
                        None => return None,
                    }
                }
                out.push_str(&machine.var(&name)?);
            }
            '$' => {
                let braced = chars.peek() == Some(&'{');
                let mut name = String::new();
                if braced {
                    chars.next();
                    for c in chars.by_ref() {
                        if c == '}' {
                            break;
                        }
                        name.push(c);
                    }
                } else {
                    while let Some(&c) = chars.peek() {
                        if c.is_alphanumeric() || c == '_' {
                            name.push(c);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
                if name.is_empty() {
                    out.push('$');
                    continue;
                }
                out.push_str(&machine.var(&name)?);
            }
            c => out.push(c),
        }
    }
    Some(out)
}
