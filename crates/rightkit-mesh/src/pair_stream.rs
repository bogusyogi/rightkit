//! Pairing over mesh streams: the service that hands an incoming stream to the open pairing
//! session, and the control a joining side redials with.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_device_link_core::identity::DeviceIdentity;
use rightkit_device_link_core::join_token::JoinToken;
use rightkit_device_link_core::transport::{
    ChannelError, JoinPrompt, MeshJoinResult, PairControl, PairStream, StreamHost, join_over,
    join_over_token,
};

use crate::endpoint::{BlockingStream, StreamControl, StreamService, SyncMesh};
use crate::error::MeshError;

/// The pairing session this computer offers, if any.
pub type PairSlot = Arc<Mutex<Option<Arc<StreamHost>>>>;

pub struct PairService {
    pub slot: PairSlot,
}

impl StreamService for PairService {
    fn serve(&self, peer: [u8; 32], stream: BlockingStream) {
        let host = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(host) = host else {
            return;
        };
        let control = MeshControl::new(&stream);
        host.serve(peer, stream, control);
    }
}

/// How a joining side gets a new stream to the same host.
#[derive(Clone)]
pub struct Redial {
    pub mesh: Arc<SyncMesh>,
    pub key: [u8; 32],
    pub alpn: &'static [u8],
    pub wait: Duration,
    pub failed: fn(MeshError),
}

pub struct MeshControl {
    stream: StreamControl,
    redial: Option<Redial>,
}

impl MeshControl {
    /// A control that never redials.
    pub fn new(stream: &BlockingStream) -> MeshControl {
        MeshControl {
            stream: stream.control(),
            redial: None,
        }
    }

    pub fn redialling(stream: &BlockingStream, redial: Redial) -> MeshControl {
        MeshControl {
            stream: stream.control(),
            redial: Some(redial),
        }
    }
}

impl PairControl for MeshControl {
    fn set_timeout(&self, wait: Duration) -> io::Result<()> {
        self.stream.set_timeout(wait);
        Ok(())
    }

    fn shutdown_write(&self) {}

    fn redial(&self) -> Option<(Box<dyn PairStream>, Box<dyn PairControl>)> {
        let redial = self.redial.as_ref()?;
        match redial
            .mesh
            .open_stream(&redial.key, redial.alpn, redial.wait)
        {
            Ok(stream) => {
                let control = MeshControl::redialling(&stream, redial.clone());
                Some((Box::new(stream), Box::new(control)))
            }
            Err(error) => {
                (redial.failed)(error);
                None
            }
        }
    }
}

/// Join the host at `redial.key` with a typed code.
pub fn join_with_code(
    redial: Redial,
    identity: &DeviceIdentity,
    ask_code: impl FnOnce(&JoinPrompt<'_>) -> Option<String>,
) -> Result<MeshJoinResult, ChannelError> {
    let stream = redial
        .mesh
        .open_stream(&redial.key, redial.alpn, redial.wait)
        .map_err(|e| ChannelError::Io(format!("cannot reach the host: {e}")))?;
    let key = redial.key;
    let control = MeshControl::redialling(&stream, redial);
    join_over(stream, control, key, identity, ask_code)
}

#[derive(Debug)]
pub enum TokenJoinError {
    Unreachable(MeshError),
    /// The host closed the connection: the token is used up, expired or cancelled.
    UsedUp,
    Channel(ChannelError),
}

/// Join the host at `redial.key` with a join token.
pub fn join_with_token(
    redial: Redial,
    identity: &DeviceIdentity,
    token: &JoinToken,
) -> Result<MeshJoinResult, TokenJoinError> {
    let stream = redial
        .mesh
        .open_stream(&redial.key, redial.alpn, redial.wait)
        .map_err(TokenJoinError::Unreachable)?;
    let control = MeshControl::redialling(&stream, redial);
    join_over_token(stream, control, identity, token).map_err(|error| match error {
        ChannelError::Io(_) => TokenJoinError::UsedUp,
        other => TokenJoinError::Channel(other),
    })
}
