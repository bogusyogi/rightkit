//! Which waiting request a host's one approval card shows: what was dismissed or answered, what
//! is being answered, and when the card opens, stays or closes. Also the owner's ways to answer
//! an unlock. Cards and wording are the host's.

use std::collections::BTreeSet;

use crate::pending::Ask;

/// What the host does with its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Present {
    /// Leave the screen as it is.
    Keep,
    /// Show a card for what is now open.
    Show,
    /// Take the card down.
    Close,
}

/// A card that lists every open request at once.
#[derive(Debug, Default)]
pub struct CardQueue {
    shown: Option<Vec<String>>,
    dismissed: BTreeSet<String>,
}

impl CardQueue {
    pub const fn new() -> Self {
        Self {
            shown: None,
            dismissed: BTreeSet::new(),
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// Names a listed card, so a press can be matched to the list it was drawn with.
    pub fn listing(ids: &[String]) -> String {
        ids.join("\n")
    }

    /// Whether the card shown lists exactly `listing`.
    pub fn shows(&self, listing: &str) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|ids| Self::listing(ids) == listing)
    }

    /// Another card has the slot: nothing is closed, and what was listed is offered again later.
    pub fn yield_slot(&mut self) {
        self.shown = None;
    }

    /// Forgets dismissals of requests that are gone.
    pub fn retain(&mut self, live: impl Fn(&str) -> bool) {
        self.dismissed.retain(|id| live(id));
    }

    pub fn is_dismissed(&self, id: &str) -> bool {
        self.dismissed.contains(id)
    }

    /// `ids` are the open, undismissed requests in the order the card lists them.
    pub fn present(&mut self, ids: &[String]) -> Present {
        if ids.is_empty() {
            return match self.shown.take() {
                Some(_) => Present::Close,
                None => Present::Keep,
            };
        }
        if self.shown.as_deref() == Some(ids) {
            return Present::Keep;
        }
        self.shown = Some(ids.to_vec());
        Present::Show
    }

    /// Takes the card down and does not offer what it listed again; returns what it listed.
    pub fn dismiss_shown(&mut self) -> Option<Vec<String>> {
        let ids = self.shown.take()?;
        self.dismissed.extend(ids.iter().cloned());
        Some(ids)
    }

    /// `id` was answered: it is not offered again. `true` when a card has to come down.
    pub fn answered(&mut self, id: &str) -> bool {
        self.dismissed.insert(id.to_string());
        self.shown.take().is_some()
    }

    /// Forgets everything. `true` when a card has to come down.
    pub fn clear(&mut self) -> bool {
        self.dismissed.clear();
        self.shown.take().is_some()
    }
}

/// Phone message asks, shown one at a time.
#[derive(Default)]
pub struct AskQueue {
    asks: Vec<Ask>,
    settled: BTreeSet<String>,
    busy: BTreeSet<String>,
    announced: BTreeSet<String>,
    /// The ask on the card and how many the card says wait behind it.
    shown: Option<(String, usize)>,
}

pub enum PresentAsk {
    Keep,
    Close,
    /// Show this ask; `more` others wait behind it.
    Show {
        ask: Ask,
        more: usize,
    },
}

impl AskQueue {
    pub const fn new() -> Self {
        Self {
            asks: Vec::new(),
            settled: BTreeSet::new(),
            busy: BTreeSet::new(),
            announced: BTreeSet::new(),
            shown: None,
        }
    }

    pub fn shown(&self) -> Option<&str> {
        self.shown.as_ref().map(|(id, _)| id.as_str())
    }

    /// Takes the engine's waiting list and returns the asks not announced before.
    pub fn take_live(&mut self, live: Vec<Ask>) -> Vec<Ask> {
        let ids: BTreeSet<String> = live.iter().map(|ask| ask.id.clone()).collect();
        self.settled.retain(|id| ids.contains(id));
        self.announced.retain(|id| ids.contains(id));
        self.asks = live
            .into_iter()
            .filter(|ask| !self.settled.contains(&ask.id))
            .collect();
        let fresh: Vec<Ask> = self
            .asks
            .iter()
            .filter(|ask| !self.announced.contains(&ask.id))
            .cloned()
            .collect();
        for ask in &fresh {
            self.announced.insert(ask.id.clone());
        }
        fresh
    }

    /// What to do with the card. With `yielding` another card has the slot: nothing is drawn or
    /// closed, and the ask is offered again later.
    pub fn present(&mut self, yielding: bool) -> PresentAsk {
        if yielding {
            self.shown = None;
            return PresentAsk::Keep;
        }
        let mut open = self
            .asks
            .iter()
            .filter(|ask| !self.busy.contains(&ask.id) && !self.settled.contains(&ask.id));
        let Some(first) = open.next().cloned() else {
            return match self.shown.take() {
                Some(_) => PresentAsk::Close,
                None => PresentAsk::Keep,
            };
        };
        let more = open.count();
        let showing = Some((first.id.clone(), more));
        if self.shown == showing {
            return PresentAsk::Keep;
        }
        self.shown = showing;
        PresentAsk::Show { ask: first, more }
    }

    /// The owner put the ask away without answering it.
    pub fn settle(&mut self, id: String) {
        self.settled.insert(id);
    }

    /// `false` when `id` is already being answered.
    pub fn begin(&mut self, id: &str) -> bool {
        self.busy.insert(id.to_string())
    }

    pub fn finish(&mut self, id: &str, answered: bool) {
        self.busy.remove(id);
        if answered {
            self.settled.insert(id.to_string());
        }
    }

    /// Drops the waiting list. `true` when a card has to come down.
    pub fn detach(&mut self) -> bool {
        self.asks.clear();
        self.shown.take().is_some()
    }
}

/// How the owner can answer an unlock.
#[derive(Clone, Copy, Debug)]
pub struct UnlockWays {
    pub pin_set: bool,
    /// A Windows Hello owner key is enrolled.
    pub owner_key: bool,
    /// The owner's chosen check: `hello`, `pin`, or anything else for either.
    pub mode: &'static str,
}

impl UnlockWays {
    pub fn can_unlock(&self) -> bool {
        self.pin_set || self.owner_key
    }

    pub fn uses_hello(&self) -> bool {
        self.owner_key && (self.mode != "pin" || !self.pin_set)
    }

    pub fn offers_reset(&self) -> bool {
        self.owner_key && self.mode != "hello"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    fn ask(id: &str) -> Ask {
        Ask {
            id: id.to_string(),
            device: String::new(),
            chat: String::new(),
            preview: String::new(),
        }
    }

    #[test]
    fn a_card_opens_once_and_a_dismissed_request_stays_away() {
        let mut queue = CardQueue::new();
        assert_eq!(queue.present(&ids(&["a"])), Present::Show);
        assert_eq!(queue.present(&ids(&["a"])), Present::Keep);
        assert_eq!(queue.dismiss_shown(), Some(ids(&["a"])));
        assert!(queue.is_dismissed("a"));
        queue.retain(|_| false);
        assert!(!queue.is_dismissed("a"));
        assert_eq!(queue.present(&[]), Present::Keep);
    }

    #[test]
    fn an_ask_being_answered_is_not_shown() {
        let mut queue = AskQueue::new();
        assert_eq!(queue.take_live(vec![ask("a"), ask("b")]).len(), 2);
        assert!(matches!(
            queue.present(false),
            PresentAsk::Show { more: 1, .. }
        ));
        assert!(queue.begin("a"));
        assert!(!queue.begin("a"));
        assert!(matches!(
            queue.present(false),
            PresentAsk::Show { more: 0, .. }
        ));
        queue.finish("a", true);
        assert!(queue.take_live(vec![ask("a"), ask("b")]).is_empty());
    }

    #[test]
    fn the_card_is_shown_again_when_the_waiting_count_changes() {
        let mut queue = AskQueue::new();
        queue.take_live(vec![ask("a")]);
        assert!(matches!(
            queue.present(false),
            PresentAsk::Show { more: 0, .. }
        ));
        queue.take_live(vec![ask("a"), ask("b")]);
        assert!(matches!(
            queue.present(false),
            PresentAsk::Show { more: 1, .. }
        ));
        assert!(matches!(queue.present(false), PresentAsk::Keep));
        queue.take_live(vec![ask("a")]);
        assert!(matches!(
            queue.present(false),
            PresentAsk::Show { more: 0, .. }
        ));
        assert_eq!(queue.shown(), Some("a"));
    }

    #[test]
    fn the_chosen_check_decides_the_way() {
        let both = |mode| UnlockWays {
            pin_set: true,
            owner_key: true,
            mode,
        };
        assert!(!both("pin").uses_hello() && both("pin").offers_reset());
        assert!(both("hello").uses_hello() && !both("hello").offers_reset());
    }
}
