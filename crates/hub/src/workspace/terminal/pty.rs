use std::num::NonZeroU16;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::Utc;
use crossagents_api_types::{CreateTerminalRequest, TerminalFrame};
use crossagents_core::CoreError;
use crossagents_core::process::Job;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::sync::broadcast;

use super::{Input, MAX_COLS, MAX_ROWS, Screen, Terminal};

pub(super) const SCROLLBACK_ROWS: usize = 1000;
/// Output chunks a slow connection may fall behind by before it gets the screen anew.
const OUTPUT_BACKLOG: usize = 1024;
/// Environment that is the hub's own and has no business in a person's shell.
const HUB_ENV_PREFIX: &str = "CROSSAGENTS_";

pub(super) fn check_size(cols: u16, rows: u16) -> Result<(), CoreError> {
    if cols == 0 || rows == 0 || cols > MAX_COLS || rows > MAX_ROWS {
        return Err(CoreError::Unsupported(format!(
            "terminal size {cols}x{rows} is outside 1x1 to {MAX_COLS}x{MAX_ROWS}"
        )));
    }
    Ok(())
}

pub(super) fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub(super) fn spawn(
    command: &[String],
    cwd: &Path,
    req: &CreateTerminalRequest,
    device_id: Option<String>,
) -> anyhow::Result<Arc<Terminal>> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("the shell command is empty"))?;
    let pair = native_pty_system().openpty(pty_size(req.cols, req.rows))?;
    let mut builder = CommandBuilder::new(program);
    builder.args(args);
    builder.cwd(cwd);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with(HUB_ENV_PREFIX) {
            builder.env_remove(&name);
        }
    }
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");

    crossagents_core::process::children_stop_on_ctrl_c();
    let mut child = pair.slave.spawn_command(builder)?;
    // The shell holds the only slave that should stay open: end-of-file then means it went.
    drop(pair.slave);
    let pid = child.process_id();
    let job = pid.and_then(|pid| {
        Job::new()
            .and_then(|job| job.assign(pid).map(|()| job))
            .map_err(|err| tracing::debug!(error = %err, "the terminal runs without a job"))
            .ok()
    });
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    let (rows, cols) = (
        NonZeroU16::new(req.rows).ok_or_else(|| anyhow::anyhow!("no rows"))?,
        NonZeroU16::new(req.cols).ok_or_else(|| anyhow::anyhow!("no columns"))?,
    );
    let (tx, _) = broadcast::channel(OUTPUT_BACKLOG);
    let terminal = Arc::new(Terminal {
        device_id,
        id: uuid::Uuid::new_v4().to_string(),
        tier: req.tier.unwrap_or_default(),
        owner_agent: req.owner_agent.clone(),
        project: req.project.clone(),
        cwd: cwd.to_path_buf(),
        shell: program.clone(),
        created_at: Utc::now(),
        pid,
        screen: Mutex::new(Screen {
            parser: vt100::Parser::new(rows, cols, SCROLLBACK_ROWS),
            exit: None,
        }),
        tx,
        input: Mutex::new(Input {
            writer: Some(writer),
            owner: None,
            last_seq: 0,
        }),
        master: Mutex::new(Some(pair.master)),
        killer: Mutex::new(child.clone_killer()),
        job,
        attached: AtomicUsize::new(0),
        touched: Mutex::new(Instant::now()),
    });

    let (drained_tx, drained) = std::sync::mpsc::channel();
    let (replies, to_answer) = std::sync::mpsc::channel();
    let pumping = terminal.clone();
    std::thread::Builder::new()
        .name("terminal-read".into())
        .spawn(move || {
            pumping.pump(reader, &replies);
            let _ = drained_tx.send(());
        })?;
    let answering = terminal.clone();
    std::thread::Builder::new()
        .name("terminal-answer".into())
        .spawn(move || answering.answer(&to_answer))?;
    let waiting = terminal.clone();
    std::thread::Builder::new()
        .name("terminal-wait".into())
        .spawn(move || {
            let code = child
                .wait()
                .ok()
                .map(|status| i32::try_from(status.exit_code()).unwrap_or(i32::MAX));
            waiting.finish(code, &drained);
        })?;
    Ok(terminal)
}

/// "Where is the cursor?" `ConPTY` asks once at the start and waits for the answer before the shell
/// runs at all, whether or not a window is connected, so the hub answers from its copy of the
/// screen. Windows do not get the question: they would answer as well, and the second answer would
/// land in the shell as typed text.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Piece {
    Output(Vec<u8>),
    CursorQuery,
}

/// `chunk` with the cursor queries taken out. `held` keeps what may be the start of one until the
/// next chunk says: the PTY may split it.
pub(super) fn split_cursor_queries(held: &mut Vec<u8>, chunk: &[u8]) -> Vec<Piece> {
    held.extend_from_slice(chunk);
    let mut pieces = Vec::new();
    let mut start = 0;
    while let Some(at) = held[start..]
        .windows(CURSOR_QUERY.len())
        .position(|w| w == CURSOR_QUERY)
    {
        if at > 0 {
            pieces.push(Piece::Output(held[start..start + at].to_vec()));
        }
        pieces.push(Piece::CursorQuery);
        start += at + CURSOR_QUERY.len();
    }
    let rest = &held[start..];
    let keep = (1..CURSOR_QUERY.len())
        .rev()
        .find(|&n| rest.ends_with(&CURSOR_QUERY[..n]))
        .unwrap_or(0);
    if rest.len() > keep {
        pieces.push(Piece::Output(rest[..rest.len() - keep].to_vec()));
    }
    held.drain(..held.len() - keep);
    pieces
}

/// Bytes that bring a cleared xterm to this screen: history first, pushed up out of the way, then
/// the screen and its modes. A full-screen program's alternate screen has no history of its own,
/// and the normal one's is not reachable while it is up, so that comes back without it.
pub(super) fn snapshot_of(parser: &mut vt100::Parser) -> TerminalFrame {
    let screen = parser.screen_mut();
    let (rows, cols) = screen.size();
    let mut out = String::new();
    if screen.alternate_screen() {
        out.push_str("\x1b[?1049h");
    } else {
        screen.set_scrollback(usize::MAX);
        let mut left = screen.scrollback();
        while left > 0 {
            screen.set_scrollback(left);
            let page = left.min(usize::from(rows.get()));
            for (i, row) in screen.rows_formatted(0, cols.get()).take(page).enumerate() {
                out.push_str("\x1b[m");
                out.push_str(&row);
                let wrapped = u16::try_from(i).is_ok_and(|i| screen.row_wrapped(i));
                if !wrapped {
                    out.push_str("\r\n");
                }
            }
            left -= page;
        }
        screen.set_scrollback(0);
        out.push_str("\x1b[m");
        out.push_str(&"\r\n".repeat(usize::from(rows.get()) - 1));
    }
    out.push_str(&screen.state_formatted());
    TerminalFrame::Snapshot {
        data: STANDARD.encode(out.as_bytes()),
        cols: cols.get(),
        rows: rows.get(),
    }
}

#[cfg(windows)]
pub(super) fn default_shell() -> Vec<String> {
    let found = |name: &str| {
        std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
    };
    let program = if found("pwsh.exe") {
        "pwsh.exe"
    } else {
        "powershell.exe"
    };
    vec![program.into(), "-NoLogo".into()]
}

#[cfg(not(windows))]
pub(super) fn default_shell() -> Vec<String> {
    unix_shell(std::env::consts::OS, std::env::var("SHELL").ok())
}

#[cfg(any(not(windows), test))]
pub(super) fn unix_shell(os: &str, shell: Option<String>) -> Vec<String> {
    let mut command = vec![shell.unwrap_or_else(|| "/bin/sh".into())];
    if os == "macos" {
        command.push("-l".into());
    }
    command
}
