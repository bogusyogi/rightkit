//! The phone's side of the device circle. The phone accepts no inbound stream, so it PULLS: it asks
//! a computer it paired with for `device.circle.members` on `pulse/link/1` and records what the
//! reply proves. A list never removes a member it omits; only a valid signed revoke in the same
//! reply does. The checks are `rightkit_device_link_types::verify`; this module supplies the clock
//! and the pairing version and turns its faults into the library's errors.

pub use rightkit_device_link_types::circle::{CheckKey, EndorsementBatch, Redemption};
pub use rightkit_device_link_types::list::{CircleRevoke, MemberList};
use rightkit_device_link_types::verify::{self, ListFault, Local};
pub use rightkit_device_link_types::verify::{Party, Verified, host_admit_check, host_grant_check};

use crate::pairing::{PmError, SCHEMA_VERSION, now_ms};
use crate::store::Host;

fn refusal(fault: ListFault) -> PmError {
    match fault {
        ListFault::Malformed(what) => PmError::new("malformed", what),
        ListFault::NotAuthorized(why) => PmError::new("not_authorized", why),
        ListFault::SignatureInvalid => {
            PmError::new("signature_invalid", "the member list did not verify")
        }
        ListFault::Expired => PmError::retry("expired", "the member list expired"),
    }
}

pub fn verify_list(
    list: &MemberList,
    issuer: &Host,
    issuer_key: &[u8; 32],
    me: &str,
    known: &[Host],
    revoked: &[String],
) -> Result<Verified, PmError> {
    let local = Local {
        me,
        known,
        revoked,
        schema_version: SCHEMA_VERSION,
        now_ms: now_ms(),
    };
    verify::verify_list(list, issuer, issuer_key, local).map_err(refusal)
}

pub fn verify_revokes(
    revokes: &[CircleRevoke],
    issuer: &Host,
    issuer_key: &[u8; 32],
    me: &str,
    known: &[Host],
) -> Vec<String> {
    let local = Local {
        me,
        known,
        revoked: &[],
        schema_version: SCHEMA_VERSION,
        now_ms: now_ms(),
    };
    verify::verify_revokes(revokes, issuer, issuer_key, local)
}
