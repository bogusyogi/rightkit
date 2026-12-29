mod facts;
mod record;
mod verify;

pub use facts::{machine_facts, pass_path};
pub use record::{OwnerPass, PassRecord, SCHEMA};
pub use verify::{verify, verify_with_keys, LINUX_DEVELOPMENT_KEYS, OWNER_KEYS};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineFacts {
    pub machine_id_sha256: [u8; 32],
    pub os_account_sid: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassError {
    Missing,
    Malformed,
    BadSignature,
    OtherMachine,
    OtherAccount,
    AppNotListed,
    Expired,
}
