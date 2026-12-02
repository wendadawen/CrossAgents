//! Hole-punched connections to a hub, over iroh: a QUIC
//! connection dialled by the hub's public key, hole-punched when it can be and relayed when it
//! cannot.
//!
//! - [`proto`] holds the zero-runtime wire protocol constants, pairing-code codec, and JSON-line
//!   framing shared by the native hub/CLI, browser WASM client, and Android Tauri client.
//! - With the default `runtime` feature enabled, [`serve`] and [`forward`] implement the hub's
//!   accept loop and the desktop/CLI local TCP forwarder.

pub mod proto;

pub use proto::{
    ALPN, CODE_PREFIX, DEFAULT_N0_RELAYS_NO_DOT, DIAL_TIMEOUT, FALLBACK_WAVE_SIZE, HELLO_TIMEOUT,
    Hello, Invite, InviteCodecError, LineFrameError, MAX_LINE, PairedCredentials, PairedDevice,
    QUIC_HANDSHAKE_TIMEOUT, QUIC_KEEP_ALIVE, QUIC_MAX_IDLE_TIMEOUT, Refusal, Reply,
    TUNNEL_READ_BUF, decode_json_line, decode_line_utf8, encode_json_line,
    encode_pipelined_tunnel,
};

#[cfg(feature = "runtime")]
mod runtime;
#[cfg(feature = "runtime")]
pub use runtime::{
    Event, Gate, LinkError, Network, Target, bind, direct_addrs, forward, forward_until,
    load_or_create_key, redeem, relay_status, serve,
};
