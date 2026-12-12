//! Transport-independent framing, control payloads, and directional fields for SGLP v1.
#![forbid(unsafe_code)]

mod control;
mod field;
mod wire;

pub use control::*;
pub use field::*;
pub use wire::*;

/// A framing, payload, or negotiation error.
#[derive(Debug)]
pub enum Error {
    InvalidMagic,
    UnsupportedVersion(u8),
    UnknownMessage(u8),
    ReservedFlags(u16),
    OversizedPayload(u32),
    InvalidLength,
    UnexpectedSequence { expected: u32, actual: u32 },
    TruncatedFrame,
    DecoderFailed,
    InvalidJson(serde_json::Error),
    InvalidValue(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson(error) => write!(formatter, "invalid JSON: {error}"),
            Self::InvalidValue(field) => write!(formatter, "invalid value for {field}"),
            error => write!(formatter, "{error:?}"),
        }
    }
}

impl std::error::Error for Error {}

/// Conventional IPv4 loopback endpoint. Listeners are opt-in.
pub const DEFAULT_ENDPOINT: &str = "127.0.0.1:47680";
pub const HANDSHAKE_TIMEOUT_MS: u32 = 3000;
pub const HEARTBEAT_INTERVAL_MS: u32 = 1000;
pub const IDLE_TIMEOUT_MS: u32 = 3000;
