//! The two operations. Each checks its inputs, sends through the transport, and checks the reply.
//! Inputs are checked before anything is sent, so a refused input makes no call.

use crate::alias::{
    check_domain, check_note, Alias, AliasId, CreateRequest, OwnerApproval, Provider,
};
use crate::error::AliasError;
use crate::token::Token;
use crate::transport::Transport;
use crate::wire;

/// Create one alias at `provider`, for `request.for_domain`, with `request.note`.
///
/// `_approval` is the owner's approval of this one change. It is taken by value, so one approval
/// makes one create. Nothing is sent when an input is refused.
pub fn create<T: Transport + ?Sized>(
    transport: &T,
    provider: Provider,
    token: &Token,
    request: &CreateRequest,
    _approval: OwnerApproval,
) -> Result<Alias, AliasError> {
    let domain = check_domain(&request.for_domain)?;
    let note = check_note(&request.note)?;
    match provider {
        Provider::SimpleLogin => {
            let call = wire::simplelogin_create(token, &domain, &note)?;
            wire::simplelogin_parse_create(&transport.send(&call)?)
        }
        Provider::AddyIo => {
            let call = wire::addy_create(token, &note)?;
            wire::addy_parse_create(&transport.send(&call)?)
        }
        Provider::Fastmail => {
            let account = fastmail_account(transport, token)?;
            let call = wire::fastmail_create(token, &account, &domain, &note)?;
            wire::fastmail_parse_create(&transport.send(&call)?)
        }
    }
}

/// Remove the alias `id` at `provider`. The id must belong to `provider`; a mismatch makes no call.
///
/// `_approval` is the owner's approval of this one change, consumed by the call.
pub fn remove<T: Transport + ?Sized>(
    transport: &T,
    provider: Provider,
    token: &Token,
    id: &AliasId,
    _approval: OwnerApproval,
) -> Result<(), AliasError> {
    if id.provider() != provider {
        return Err(AliasError::InvalidAliasId);
    }
    match provider {
        Provider::SimpleLogin => {
            let call = wire::simplelogin_remove(token, id)?;
            wire::simplelogin_parse_remove(&transport.send(&call)?)
        }
        Provider::AddyIo => {
            let call = wire::addy_remove(token, id)?;
            wire::addy_parse_remove(&transport.send(&call)?)
        }
        Provider::Fastmail => {
            let account = fastmail_account(transport, token)?;
            let call = wire::fastmail_remove(token, &account, id)?;
            wire::fastmail_parse_remove(&transport.send(&call)?, id)
        }
    }
}

/// Fastmail needs the masked email account id first: one session call on the fixed host.
fn fastmail_account<T: Transport + ?Sized>(
    transport: &T,
    token: &Token,
) -> Result<String, AliasError> {
    let session = wire::fastmail_session(token)?;
    wire::fastmail_parse_session(&transport.send(&session)?)
}
