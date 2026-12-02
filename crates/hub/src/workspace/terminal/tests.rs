use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_api_types::{TerminalFrame, TerminalTier};

use super::pty::{
    Piece, SCROLLBACK_ROWS, check_size, snapshot_of, split_cursor_queries, unix_shell,
};
use super::{DEFAULT_IDLE, MAX_COLS, MAX_ROWS, Terminals};

#[test]
fn unix_shell_uses_a_login_shell_on_macos() {
    assert_eq!(
        unix_shell("macos", Some("/bin/zsh".into())),
        ["/bin/zsh", "-l"]
    );
    assert_eq!(unix_shell("linux", Some("/bin/bash".into())), ["/bin/bash"]);
    assert_eq!(unix_shell("macos", None), ["/bin/sh", "-l"]);
}

fn screen_from(frame: &TerminalFrame) -> vt100::Parser {
    let TerminalFrame::Snapshot { data, cols, rows } = frame else {
        panic!("not a snapshot: {frame:?}");
    };
    let mut parser = vt100::Parser::new(
        NonZeroU16::new(*rows).unwrap(),
        NonZeroU16::new(*cols).unwrap(),
        SCROLLBACK_ROWS,
    );
    parser.process(&STANDARD.decode(data).unwrap());
    parser
}

fn parser() -> vt100::Parser {
    vt100::Parser::new(
        NonZeroU16::new(5).unwrap(),
        NonZeroU16::new(40).unwrap(),
        SCROLLBACK_ROWS,
    )
}

#[test]
fn a_snapshot_restores_the_screen_and_its_history_in_order() {
    let mut original = parser();
    for n in 0..12 {
        original.process(format!("line-{n}\r\n").as_bytes());
    }
    original.process(b"\x1b[31mred\x1b[m prompt>");
    let restored = screen_from(&snapshot_of(&mut original));
    assert_eq!(
        restored.screen().contents(),
        original.screen().contents(),
        "the screen"
    );
    assert_eq!(
        restored.screen().cursor_position(),
        original.screen().cursor_position()
    );
    assert_eq!(
        restored.screen().cell(4, 0).unwrap().fgcolor(),
        vt100::Color::Idx(1),
        "colours"
    );

    let mut restored = restored;
    restored.screen_mut().set_scrollback(usize::MAX);
    assert_eq!(restored.screen().scrollback(), 8, "exactly the history");
    assert!(restored.screen().contents().starts_with("line-0\nline-1\n"));
    // Taking a snapshot leaves the original looking at its live screen.
    assert_eq!(original.screen().scrollback(), 0);
}

#[test]
fn a_snapshot_joins_a_line_that_wrapped() {
    let mut original = parser();
    let long = "x".repeat(50);
    original.process(long.as_bytes());
    original.process(b"\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n");
    let mut restored = screen_from(&snapshot_of(&mut original));
    restored.screen_mut().set_scrollback(usize::MAX);
    let top = restored.screen().contents();
    assert!(
        top.starts_with(&format!("{}\n", "x".repeat(40))) || top.starts_with(&long),
        "{top}"
    );
    assert!(restored.screen().row_wrapped(0), "still one line: {top}");
}

#[test]
fn a_snapshot_restores_a_full_screen_program() {
    let mut original = parser();
    original.process(b"before\r\n\x1b[?1049h\x1b[?1h\x1b[2;3Hvim here");
    let restored = screen_from(&snapshot_of(&mut original));
    assert!(restored.screen().alternate_screen());
    assert!(restored.screen().application_cursor());
    assert_eq!(restored.screen().contents(), original.screen().contents());
}

#[test]
fn cursor_queries_are_taken_out_even_when_split() {
    let out = |text: &str| Piece::Output(text.as_bytes().to_vec());
    let mut held = Vec::new();
    assert_eq!(
        split_cursor_queries(&mut held, b"a\x1b[6nb\x1b[6n"),
        [out("a"), Piece::CursorQuery, out("b"), Piece::CursorQuery]
    );
    assert!(held.is_empty());
    assert_eq!(split_cursor_queries(&mut held, b"c\x1b["), [out("c")]);
    assert_eq!(held, b"\x1b[");
    assert_eq!(
        split_cursor_queries(&mut held, b"6nd"),
        [Piece::CursorQuery, out("d")]
    );
    // Not one after all: nothing is lost.
    assert_eq!(split_cursor_queries(&mut held, b"\x1b"), []);
    assert_eq!(split_cursor_queries(&mut held, b"[31m"), [out("\x1b[31m")]);
    assert!(held.is_empty());
}

#[test]
fn sizes_outside_the_limits_are_refused() {
    assert!(check_size(80, 24).is_ok());
    assert!(check_size(0, 24).is_err());
    assert!(check_size(80, 0).is_err());
    assert!(check_size(MAX_COLS + 1, 24).is_err());
    assert!(check_size(80, MAX_ROWS + 1).is_err());
}

#[test]
fn system_hosts_are_hidden_by_default_and_closable() {
    use crossagents_drivers::launch::{SystemHostInfo, SystemHostObserver};
    use std::sync::atomic::{AtomicBool, Ordering};

    let terminals = Terminals::new(None, DEFAULT_IDLE);
    let killed = Arc::new(AtomicBool::new(false));
    let killed_flag = killed.clone();
    terminals.started(
        SystemHostInfo {
            id: "sys-test-1".into(),
            label: "Antigravity CLI".into(),
            cwd: PathBuf::from("."),
            owner_agent: Some("Mira".into()),
        },
        Arc::new(move || killed_flag.store(true, Ordering::SeqCst)),
    );

    assert!(terminals.list().is_empty());
    let with_sys = terminals.list_filtered(None, true);
    assert_eq!(with_sys.len(), 1);
    assert_eq!(with_sys[0].tier, TerminalTier::System);
    assert_eq!(with_sys[0].shell, "Antigravity CLI");
    assert_eq!(with_sys[0].owner_agent.as_deref(), Some("Mira"));

    let only_sys = terminals.list_filtered(Some(TerminalTier::System), false);
    assert_eq!(only_sys.len(), 1);

    terminals.close("sys-test-1").unwrap();
    assert!(killed.load(Ordering::SeqCst));
    assert!(terminals.list_filtered(None, true).is_empty());
}
