//! One payload check for every platform: [`check_post`] picks the platform module's `check`, then checks the
//! follow-up comment. A platform with no check is refused.

use crate::comment;
use crate::platforms::{
    bluesky, facebook, instagram, linkedin, mastodon, pinterest, threads, tiktok, x, youtube,
};
use crate::wire::PublishPayload;
use crate::Fail;

/// Refuses a payload `platform` cannot post, before a job or a request exists. `remote_account` is the
/// platform's own account id (LinkedIn, Threads, Facebook and Instagram check it).
pub fn check_post(
    platform: &str,
    payload: &PublishPayload,
    remote_account: &str,
) -> Result<(), Fail> {
    match platform {
        bluesky::PLATFORM => bluesky::check(payload),
        mastodon::PLATFORM => mastodon::check(payload),
        linkedin::PLATFORM => linkedin::check(payload, remote_account),
        threads::PLATFORM => threads::check(payload, remote_account),
        facebook::PLATFORM => facebook::check(payload, remote_account),
        x::PLATFORM => x::check(payload),
        instagram::PLATFORM => instagram::check(payload, remote_account),
        youtube::PLATFORM => youtube::check(payload),
        tiktok::PLATFORM => tiktok::check(payload),
        pinterest::PLATFORM => pinterest::check(payload),
        other => Err((
            "platform_unsupported",
            format!("no publish check for {other}"),
        )),
    }?;
    comment::check(platform, payload)
}
