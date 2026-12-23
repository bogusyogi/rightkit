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

    /// Takes the card down and does not offer what it listed again. `false` when none was shown.
    pub fn dismiss_shown(&mut self) -> bool {
        match self.shown.take() {
            Some(ids) => {
                self.dismissed.extend(ids);
                true
            }
            None => false,
        }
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
    shown: Option<String>,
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
        self.shown.as_deref()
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
        if self.shown.as_deref() == Some(first.id.as_str()) {
            return PresentAsk::Keep;
        }
        self.shown = Some(first.id.clone());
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
