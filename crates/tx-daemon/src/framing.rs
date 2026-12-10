use anyhow::{Context, Result, anyhow};
use tx_domain::protocol::{Event, Request, Response, StreamFrame};

/// The crate version. A client and a daemon of the same version agree on the protocol.
pub(crate) const PROTOCOL_VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) trait FramePayload {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>>;
}

impl FramePayload for Request {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

impl FramePayload for Response {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

impl FramePayload for Event {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

impl FramePayload for StreamFrame {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

pub(crate) fn encode_frame<Payload: FramePayload>(value: &Payload) -> Result<Vec<u8>> {
    let mut bytes = value
        .to_json_vec()
        .context("failed to encode protocol frame")?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn decode_response(line: &str) -> Result<Response> {
    if line.trim().is_empty() {
        return Err(anyhow!(
            "invalid response from tx daemon: empty response (daemon closed connection)"
        ));
    }
    serde_json::from_str(line).context("invalid response from tx daemon")
}
