//! The visit packet. It leaves only through a share grant that names the recipient, the fields and an expiry.
//! The packet carries minimised items (label, detail, as-of date, how the item was sourced and checked) and no
//! source id, evidence id, person id or revision, so a recipient never receives a raw source handle. It is
//! built on the person's own surface from full replies: a model caller or a model route is refused.

use crate::access::AuthContext;
use crate::action::{authorise_action, Action};
use crate::meta::{Provenance, Scope, Status, Verification};
use crate::port::{Record, Reply};
use crate::record::PresenceKind;
use crate::text::{redacted_debug, IsoDate, Namespace, PersonId, RecipientId};
use crate::FlowError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};

/// What the person agreed to share: with whom, which scopes, until when.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareGrant {
    pub namespace: Namespace,
    /// Whose records the grant covers.
    pub subject: PersonId,
    pub recipient: RecipientId,
    /// The record scopes that may leave. Anything else is never copied into the packet.
    pub fields: Vec<Scope>,
    pub expires_at_ms: i64,
    pub revision: u64,
    pub revoked: bool,
}

redacted_debug!(ShareGrant);

/// One item of a packet.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketItem {
    pub scope: Scope,
    pub presence: PresenceKind,
    pub label: Option<String>,
    pub detail: Option<String>,
    pub as_of: Option<IsoDate>,
    pub provenance: Provenance,
    pub verification: Verification,
}

redacted_debug!(PacketItem);

/// A prepared visit packet. It is data for the share path; this crate sends nothing.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisitPacket {
    pub recipient: RecipientId,
    pub fields: Vec<Scope>,
    pub expires_at_ms: i64,
    pub grant_revision: u64,
    pub items: Vec<PacketItem>,
}

redacted_debug!(VisitPacket);

/// Builds a [`VisitPacket`] from full replies, one record type at a time.
pub struct PacketBuilder<'a> {
    ctx: &'a AuthContext,
    grant: &'a ShareGrant,
    items: Vec<PacketItem>,
}

impl<'a> PacketBuilder<'a> {
    /// Check the grant against the context and begin. The grant must be live, unrevoked, for this namespace
    /// and subject, and name at least one field; every named field must be authorised for the human action.
    /// Any failure is [`FlowError::NotFound`] (or [`FlowError::EmptyGrant`] for a grant with no fields).
    pub fn new(
        ctx: &'a AuthContext,
        grant: &'a ShareGrant,
        switches: Switches,
        now_ms: i64,
    ) -> Result<PacketBuilder<'a>, FlowError> {
        if grant.revoked
            || now_ms >= grant.expires_at_ms
            || grant.namespace != ctx.namespace
            || grant.subject != ctx.subject
        {
            return Err(FlowError::NotFound);
        }
        if grant.fields.is_empty() {
            return Err(FlowError::EmptyGrant);
        }
        for scope in &grant.fields {
            authorise_action(ctx, Action::PrepareVisitPacket, *scope, switches, now_ms)?;
        }
        Ok(PacketBuilder {
            ctx,
            grant,
            items: Vec::new(),
        })
    }

    /// Add one record type's full reply. A scope the grant does not name adds nothing. A minimised reply is
    /// [`FlowError::NotFound`].
    pub fn add<R: Record>(&mut self, reply: Reply<R>) -> Result<(), FlowError> {
        let records = reply.into_full().ok_or(FlowError::NotFound)?;
        if !self.grant.fields.contains(&R::SCOPE) {
            return Ok(());
        }
        for record in &records {
            let meta = record.meta();
            if meta.namespace != self.ctx.namespace
                || meta.person != self.ctx.subject
                || meta.status == Status::EnteredInError
            {
                continue;
            }
            let fact = record.fact();
            self.items.push(PacketItem {
                scope: fact.scope,
                presence: fact.presence,
                label: fact.label,
                detail: fact.detail,
                as_of: fact.as_of,
                provenance: meta.provenance,
                verification: meta.verification,
            });
        }
        Ok(())
    }

    /// The finished packet, items in scope then date order.
    pub fn finish(mut self) -> VisitPacket {
        self.items
            .sort_by(|a, b| a.scope.cmp(&b.scope).then(a.as_of.cmp(&b.as_of)));
        VisitPacket {
            recipient: self.grant.recipient.clone(),
            fields: self.grant.fields.clone(),
            expires_at_ms: self.grant.expires_at_ms,
            grant_revision: self.grant.revision,
            items: self.items,
        }
    }
}
