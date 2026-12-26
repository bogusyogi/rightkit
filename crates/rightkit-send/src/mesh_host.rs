//! What the parts that share with paired devices ask of the process running them, and of the
//! local-network service beside them.

use std::io;
use std::path::PathBuf;

use serde_json::Value;

use crate::{Error, FailurePhase, Transfer, TrustState};

/// The local-network service and the surfaces behind it.
pub trait LanSide {
    /// Writes a decision; false when it was not saved.
    fn lan_set_trust(&self, fingerprint: &str, state: TrustState) -> bool;
    fn lan_forget_trust(&self, fingerprint: &str) -> bool;
    fn lan_trust_record(&self, fingerprint: &str) -> Option<TrustState>;

    fn lan_transfer(&self, id: &str) -> Option<Transfer>;
    /// `None` without a running service.
    fn lan_failure_phase(&self, id: &str) -> Option<Option<FailurePhase>>;
    fn lan_probe(&self, fingerprint: &str) -> bool;
    fn lan_send(
        &self,
        fingerprint: &str,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, Error>;
    fn lan_dismiss(&self, id: &str);
    /// The fingerprint of the certificate this service shares with, when it holds one. Paired
    /// devices bind a local-network twin only after they are sent it.
    fn lan_fingerprint(&self) -> Option<String> {
        None
    }

    /// The send followed as `old` goes on as `new`.
    fn repoint_send_request(&self, old: &str, new: &str);
    /// An event from the paired-device side: note the change and pass it on.
    fn mesh_changed(&self, event: &str, payload: Value);
    fn notice(&self, text: String);
}

/// What the router, the trust store and the transfer table all ask of their host.
pub trait HostBase {
    fn lan(&self) -> &'static dyn LanSide;
    fn state_dir(&self) -> PathBuf;
    fn log(&self, warn: bool, event: &str, fields: Value);
    /// The outcome of a folder or file step where "not there" is fine.
    fn removed(&self, step: &str, result: io::Result<()>);
    fn failed(&self, event: &str, error: String);
}
