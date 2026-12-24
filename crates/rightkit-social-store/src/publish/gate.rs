//! The publish gate over the store's own connection, so it reads inside the transaction that queues or sends.
use rightkit_db::rusqlite::Connection;
use rightkit_social_publish::queue::{GateVerdict, PostToGate, PublicText, PublishGate};
use rightkit_text_gate::{require_pass, GateClaim, GateHost, GateNames, REFUSED};

use super::PublishStore;
use crate::Fail;

/// The host's claim side of the gate. Neither method has a default. Both get the store's connection and write
/// nothing.
pub trait PublishClaimReview {
    /// The claim annotations of one text of the post. The text gate refuses a number that no claim covers.
    fn claims(
        &self,
        conn: &Connection,
        post: &PostToGate<'_>,
        text: &PublicText,
    ) -> Result<Vec<GateClaim>, Fail>;

    /// The claim check over every text of the post.
    fn claim_check(&self, conn: &Connection, post: &PostToGate<'_>) -> Result<GateVerdict, Fail>;
}

/// [`PublishGate`] for a [`PublishStore`]: the text gate of `rightkit-text-gate` on every text of the post, and
/// the host's claim check.
pub struct StorePublishGate<'a, H: GateHost + ?Sized, R: PublishClaimReview + ?Sized> {
    pub store: &'a PublishStore,
    pub host: &'a H,
    pub names: GateNames,
    pub review: &'a R,
}

impl<H: GateHost + ?Sized, R: PublishClaimReview + ?Sized> PublishGate
    for StorePublishGate<'_, H, R>
{
    fn text_gate(&self, post: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        if post.texts.is_empty() {
            return Ok(GateVerdict::Unknown(
                "the post has no text to check".to_string(),
            ));
        }
        let conn = self.store.conn();
        for text in post.texts {
            let claims = self.review.claims(conn, post, text)?;
            if let Err(refusal) = require_pass(
                conn,
                self.host,
                &self.names,
                post.scope,
                post.entry_id,
                &text.text,
                &claims,
            ) {
                let why = format!("{}: {}", text.field, refusal);
                return Ok(if refusal.code == REFUSED {
                    GateVerdict::Refused(why)
                } else {
                    GateVerdict::Unknown(why)
                });
            }
        }
        Ok(GateVerdict::Pass)
    }

    fn claim_check(&self, post: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        self.review.claim_check(self.store.conn(), post)
    }
}
