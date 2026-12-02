//! JSON-line framing over iroh streams: one bounded line in, one line out.

use std::time::Duration;

use anyhow::Result;
use iroh::endpoint::SendStream;
use serde::Serialize;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

use crate::proto::{MAX_LINE, decode_line_utf8, encode_json_line};

/// How long a finished stream waits for the peer to take what was written.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Reads one `\n`-terminated line of at most [`MAX_LINE`] bytes.
pub(super) async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<String> {
    let mut line = Vec::new();
    let mut limited = (&mut *reader).take(MAX_LINE as u64);
    limited.read_until(b'\n', &mut line).await?;
    decode_line_utf8(line).map_err(Into::into)
}

/// Writes `value` as one JSON line.
pub(super) async fn write_line<T: Serialize>(send: &mut SendStream, value: &T) -> Result<()> {
    let line = encode_json_line(value)?;
    send.write_all(&line).await?;
    Ok(())
}

/// Ends the stream and lets the last line reach the peer before the stream is dropped.
pub(super) async fn finish(send: &mut SendStream) {
    send.finish().ok();
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, send.stopped()).await;
}
