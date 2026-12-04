use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, mpsc, watch};

use super::super::wire::{FromHost, ReplayWindow, encode};

/// Frames kept for a hub that is away; the oldest go first beyond this.
pub(super) const KEEP: usize = 100_000;
// The HTTP message body is capped at ~54.3 MiB (40 MiB raw attachments in
// base64 plus 1 MiB). 96 MiB leaves room for JSON envelopes and internal prompts.
pub(super) const INPUT_BUDGET: usize = 96 * 1024 * 1024;
// A byte budget alone permits millions of tiny frames and their allocation overhead.
pub(super) const INPUT_FRAME_LIMIT: usize = 4096;

#[derive(Clone)]
pub(super) struct InputSender {
    tx: mpsc::UnboundedSender<InputFrame>,
    pub(super) bytes: Arc<AtomicUsize>,
    frames: Arc<AtomicUsize>,
    pub(super) limit: usize,
}

pub(super) struct InputFrame {
    pub(super) bytes: Vec<u8>,
    outstanding: Arc<AtomicUsize>,
    frames: Arc<AtomicUsize>,
    accounted: usize,
}

impl Drop for InputFrame {
    fn drop(&mut self) {
        self.outstanding.fetch_sub(self.accounted, Ordering::AcqRel);
        self.frames.fetch_sub(1, Ordering::AcqRel);
    }
}

impl InputSender {
    pub(super) fn send(&self, bytes: Vec<u8>) -> Result<(), ()> {
        let size = bytes.len();
        let mut used = self.bytes.load(Ordering::Acquire);
        loop {
            let total = used
                .checked_add(size)
                .filter(|total| *total <= self.limit)
                .ok_or(())?;
            match self
                .bytes
                .compare_exchange_weak(used, total, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(actual) => used = actual,
            }
        }
        let mut frames = self.frames.load(Ordering::Acquire);
        loop {
            if frames >= INPUT_FRAME_LIMIT {
                self.bytes.fetch_sub(size, Ordering::AcqRel);
                return Err(());
            }
            match self.frames.compare_exchange_weak(
                frames,
                frames + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => frames = actual,
            }
        }
        self.tx
            .send(InputFrame {
                bytes,
                outstanding: self.bytes.clone(),
                frames: self.frames.clone(),
                accounted: size,
            })
            .map_err(|_| ())
    }
}

pub(super) fn input_channel(limit: usize) -> (InputSender, mpsc::UnboundedReceiver<InputFrame>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        InputSender {
            tx,
            bytes: Arc::new(AtomicUsize::new(0)),
            frames: Arc::new(AtomicUsize::new(0)),
            limit,
        },
        rx,
    )
}

#[derive(Default)]
pub(super) struct Frames {
    next: u64,
    pub(super) kept: VecDeque<(u64, String)>,
    pub(super) acked: u64,
    /// The connected hub: its number and where its frames go.
    conn: Option<(u64, mpsc::UnboundedSender<String>)>,
    exit: Option<u64>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) frames: Mutex<Frames>,
    pub(super) changed: Notify,
    pub(super) internal_fault: AtomicBool,
    diagnostic: Mutex<Option<String>>,
}

impl State {
    pub(super) fn input_fault(&self, line: String) {
        self.internal_fault.store(true, Ordering::SeqCst);
        let mut diagnostic = crate::lock_unpoisoned(&self.diagnostic);
        if diagnostic.is_none() {
            *diagnostic = Some(line.clone());
        }
        drop(diagnostic);
        self.push(|seq| FromHost::Err { seq, line });
    }

    pub(super) fn repeat_diagnostic(&self) {
        if let Some(line) = crate::lock_unpoisoned(&self.diagnostic).clone() {
            self.push(|seq| FromHost::Err { seq, line });
        }
    }

    pub(super) fn push(&self, frame: impl FnOnce(u64) -> FromHost) -> u64 {
        let mut f = crate::lock_unpoisoned(&self.frames);
        f.next += 1;
        let seq = f.next;
        let frame = frame(seq);
        let is_exit = matches!(frame, FromHost::Exit { .. });
        let line = encode(&frame);
        if let Some((_, conn)) = &f.conn
            && conn.send(line.clone()).is_err()
        {
            f.conn = None;
        }
        f.kept.push_back((seq, line));
        if f.kept.len() > KEEP {
            f.kept.pop_front();
        }
        if is_exit {
            f.exit = Some(seq);
        }
        drop(f);
        self.changed.notify_waiters();
        seq
    }

    pub(super) fn ack(&self, conn: u64, seq: u64) -> bool {
        let mut f = crate::lock_unpoisoned(&self.frames);
        if !f.conn.as_ref().is_some_and(|(id, _)| *id == conn) || seq == 0 || seq > f.next {
            return false;
        }
        f.acked = f.acked.max(seq);
        while f.kept.front().is_some_and(|(s, _)| *s <= seq) {
            f.kept.pop_front();
        }
        drop(f);
        self.changed.notify_waiters();
        true
    }

    /// Makes `conn` the connected hub, after sending it everything not acknowledged.
    pub(super) fn attach(
        &self,
        id: u64,
        child_pid: Option<u32>,
        conn: mpsc::UnboundedSender<String>,
    ) {
        let mut f = crate::lock_unpoisoned(&self.frames);
        let replay = ReplayWindow {
            acknowledged: f.acked,
            first_retained: f.kept.front().map_or(f.next + 1, |(seq, _)| *seq),
            last: f.next,
        };
        let hello = FromHost::Hello {
            child_pid,
            replay: Some(replay),
        };
        let _ = conn.send(encode(&hello));
        for (_, line) in &f.kept {
            let _ = conn.send(line.clone());
        }
        f.conn = Some((id, conn));
        drop(f);
        self.changed.notify_waiters();
    }

    pub(super) fn detach(&self, id: u64) {
        let mut f = crate::lock_unpoisoned(&self.frames);
        if f.conn.as_ref().is_some_and(|(c, _)| *c == id) {
            f.conn = None;
        }
        drop(f);
        self.changed.notify_waiters();
    }

    /// The host's exit frame is covered by a durable receipt acknowledgement.
    pub(super) fn end_acknowledged(&self) -> bool {
        let f = crate::lock_unpoisoned(&self.frames);
        f.exit.is_some_and(|exit| f.acked >= exit)
    }

    pub(super) fn connected(&self) -> bool {
        crate::lock_unpoisoned(&self.frames).conn.is_some()
    }
}

pub(super) async fn write_input<W: tokio::io::AsyncWrite + Unpin>(
    mut stdin: W,
    mut input: mpsc::UnboundedReceiver<InputFrame>,
    mut close: watch::Receiver<bool>,
    kill: Arc<Notify>,
    state: Arc<State>,
    stall: Duration,
) {
    loop {
        let frame = tokio::select! {
            biased;
            _ = close.changed() => {
                if !input.is_empty() { state.internal_fault.store(true, Ordering::SeqCst); kill.notify_one(); }
                return;
            }
            frame = input.recv() => match frame { Some(frame) => frame, None => return },
        };
        let InputFrame {
            bytes, outstanding, ..
        } = &frame;
        tokio::select! {
            biased;
            _ = close.changed() => { state.internal_fault.store(true, Ordering::SeqCst); drop(stdin); kill.notify_one(); return; }
            result = super::super::write_progress_detailed(&mut stdin, bytes, stall) => {
                if let Err(error) = result {
                    let queued = outstanding.load(Ordering::Acquire);
                    state.input_fault(format!("runtime host stdin failure: {}; no progress {:.3}s; frame written={} bytes, remaining={} bytes; total pending={} bytes (excluding transport buffers)", error.error, error.idle.as_secs_f64(), error.written, error.remaining, queued.saturating_sub(error.written)));
                    drop(stdin); kill.notify_one(); return;
                }
            }
        }
    }
}
