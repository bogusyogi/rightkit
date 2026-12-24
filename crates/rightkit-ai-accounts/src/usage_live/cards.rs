//! What a reading's card holds, by the ring it is shown for, and the names of the places a
//! reading comes from.

use super::model::Provider;

/// The card of one ring. The two providers' own rings carry their names; an extra account's ring
/// carries the account's name, or `Claude (<folder>)` when it has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingCard {
    /// The provider whose own ring this is, and whose running sessions the card lists.
    pub provider: Option<Provider>,
    /// Claude's usage answer carries no renewal date, so the card says so.
    pub renewal_unreported: bool,
}

impl RingCard {
    pub fn named(name: &str) -> Self {
        Self {
            provider: Provider::ALL
                .into_iter()
                .find(|provider| provider.name() == name),
            renewal_unreported: name.starts_with(Provider::Claude.name()),
        }
    }

    /// Claude's own ring is read from several sources, so its card names the one used.
    pub fn names_source(self) -> bool {
        self.provider == Some(Provider::Claude)
    }

    /// The busy-poll interval of `seconds` for [`super::Usage::age_matters`]; Claude's own ring
    /// has none.
    pub fn busy_poll(self, seconds: u64) -> Option<u64> {
        (self.provider != Some(Provider::Claude)).then_some(seconds)
    }
}

/// The name of the source a reading came from ([`super::Usage::source`]); `None` for a saved
/// reading or a source with no name.
pub fn source_name(source: &str) -> Option<&'static str> {
    match source {
        "desktop_cache" => Some("Claude Desktop"),
        "claude_cli" => Some("Claude CLI"),
        "endpoint" => Some("Anthropic"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_card_follows_the_name_it_is_shown_under() {
        let claude = RingCard::named("Claude");
        assert_eq!(claude.provider, Some(Provider::Claude));
        assert!(claude.renewal_unreported && claude.names_source());
        assert_eq!(claude.busy_poll(30), None);
        let codex = RingCard::named("Codex");
        assert_eq!(codex.provider, Some(Provider::Codex));
        assert!(!codex.renewal_unreported && !codex.names_source());
        assert_eq!(codex.busy_poll(30), Some(30));
        let profile = RingCard::named("Claude (work)");
        assert_eq!(profile.provider, None);
        assert!(profile.renewal_unreported && !profile.names_source());
        assert_eq!(profile.busy_poll(30), Some(30));
        assert!(!RingCard::named("Work").renewal_unreported);
    }

    #[test]
    fn only_a_live_source_has_a_name() {
        assert_eq!(source_name("desktop_cache"), Some("Claude Desktop"));
        assert_eq!(source_name("claude_cli"), Some("Claude CLI"));
        assert_eq!(source_name("endpoint"), Some("Anthropic"));
        assert_eq!(source_name(""), None);
    }
}
