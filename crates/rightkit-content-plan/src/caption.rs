//! The caption-rule check: one finished caption against the sourced platform rules of its platform.
//!
//! Only the catalog decides the limits (`rightkit-platform-rules`): the caption length in characters
//! (`caption.length`, else `text.length`) and the hashtag maximum (`caption.hashtags`). A platform with no
//! catalog record is `rule_missing`. This module makes NO network call and stores nothing; time comes only
//! from `now`.

use rightkit_platform_rules::Catalog;

use crate::variants::check_catalog;
use crate::Fail;

/// Checks `caption` against the sourced rules of `platform` at the catalog's current revision for it.
///
/// The hashtags are the whitespace-separated words of the caption that start with `#` and are longer than
/// one character. A caption over a limit is refused with the limit's code (`caption_too_long`,
/// `hashtags_too_many`); an unsourced or stale rule is `rule_unsourced` or `rule_stale`.
pub fn check_caption(
    catalog: &Catalog,
    platform: &str,
    caption: &str,
    now: Option<&str>,
) -> Result<(), Fail> {
    if !catalog.rules().iter().any(|rule| rule.platform == platform) {
        return Err((
            "rule_missing",
            format!("no platform rules for {platform} in the rightkit-platform-rules catalog"),
        ));
    }
    let hashtags = caption
        .split_whitespace()
        .filter(|word| word.len() > 1 && word.starts_with('#'))
        .count();
    let rule_revision = catalog.revision_id(platform);
    check_catalog(
        catalog,
        platform,
        caption,
        hashtags,
        None,
        &rule_revision,
        now,
    )
}
