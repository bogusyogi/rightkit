//! The notification centre of a host with its own card surface: asks that hold the surface, in
//! the order of their slots, ahead of a [`CardQueue`]; system toasts when the surface cannot be
//! used. The host words, draws, sounds and acts. No lock is held while the host is called.

use crate::queue::{CardQueue, Timed};
use crate::toasts::RecentToasts;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A card that leaves on its own.
pub trait Card: Timed + Clone {
    /// Asked for by the person, so kept while notifications are off.
    fn preview(&self) -> bool;
}

pub trait NoticeHost<C> {
    /// The title and body of the card as a system toast.
    fn words(&self, card: &C) -> (String, String);
    fn send_toast(&self, title: &str, body: &str);
    /// A toast was left out because the same one was just sent.
    fn repeated_toast(&self, card: &C);
    /// Plays the card's sound, if it has one that is wanted.
    fn chime(&self, card: &C);
    /// Something changed; the surface should be drawn again.
    fn wake(&self);
    /// A card that stays a card even when toasts are preferred.
    fn surface_only(&self, card: &C) -> bool;
    /// A card from [`Notices::deliver`] is about to be shown or sent.
    fn delivering(&self, card: &C);
}

/// What holds the surface.
pub enum Shown<P, C> {
    Ask(P),
    /// The card and the share of its time left.
    Card(C, Option<f32>),
}

/// What a click landed on.
pub enum Target<S, P, C> {
    Ask(S, P),
    Card(Option<C>),
}

struct State<S, P, C> {
    asks: BTreeMap<S, P>,
    cards: CardQueue<C>,
}

/// `S` names the ask slots; the smallest is shown first.
pub struct Notices<S, P, C> {
    state: Mutex<Option<State<S, P, C>>>,
    pending: AtomicBool,
    toast_channel: AtomicBool,
    hidden: AtomicBool,
    recent: Mutex<RecentToasts>,
}

fn now() -> f64 {
    rightkit_time::unix_millis_now().max(0) as f64 / 1000.0
}

impl<S: Ord + Copy, P: Clone, C: Card> Default for Notices<S, P, C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Ord + Copy, P: Clone, C: Card> Notices<S, P, C> {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            pending: AtomicBool::new(false),
            toast_channel: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            recent: Mutex::new(RecentToasts::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<State<S, P, C>>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(&self, run: impl FnOnce(&mut State<S, P, C>) -> T) -> T {
        run(self.lock().get_or_insert_with(|| State {
            asks: BTreeMap::new(),
            cards: CardQueue::default(),
        }))
    }

    fn changed(&self, host: &impl NoticeHost<C>) {
        self.pending.store(true, Ordering::Relaxed);
        host.wake();
    }

    /// The surface is hidden, so cards go out as toasts.
    pub fn set_hidden(&self, hidden: bool) {
        self.hidden.store(hidden, Ordering::Relaxed);
    }

    /// The person prefers system toasts to cards.
    pub fn set_toast_channel(&self, toast: bool) {
        self.toast_channel.store(toast, Ordering::Relaxed);
    }

    pub fn toast_channel(&self) -> bool {
        self.toast_channel.load(Ordering::Relaxed)
    }

    fn hidden(&self) -> bool {
        self.hidden.load(Ordering::Relaxed)
    }

    fn toast_out(&self, host: &impl NoticeHost<C>, card: &C) {
        let (title, body) = host.words(card);
        if !card.preview() {
            let allowed = self
                .recent
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .allow(&title, &body, now() as u64);
            if !allowed {
                host.repeated_toast(card);
                return;
            }
        }
        host.send_toast(&title, &body);
    }

    /// The card's sound, and its toast when `toast`.
    pub fn announce(&self, host: &impl NoticeHost<C>, card: &C, toast: bool) {
        host.chime(card);
        if toast {
            self.toast_out(host, card);
        }
    }

    /// Fills or empties an ask slot. A filled slot holds the card queue.
    pub fn set_ask(&self, host: &impl NoticeHost<C>, slot: S, panel: Option<P>) {
        if panel.is_none() && self.lock().is_none() {
            return;
        }
        self.with(|state| match panel {
            Some(panel) => {
                state.asks.insert(slot, panel);
                state.cards.set_paused(true, now());
            }
            None => {
                state.asks.remove(&slot);
            }
        });
        self.changed(host);
    }

    /// Empties an ask slot only when what it holds is the caller's, so a source that leaves does
    /// not take down a card another one put there.
    pub fn close_ask(&self, host: &impl NoticeHost<C>, slot: S, own: impl FnOnce(&P) -> bool) {
        let removed = match self.lock().as_mut() {
            Some(state) if state.asks.get(&slot).is_some_and(own) => {
                state.asks.remove(&slot).is_some()
            }
            _ => false,
        };
        if removed {
            self.changed(host);
        }
    }

    pub fn raise(&self, host: &impl NoticeHost<C>, card: C) {
        self.with(|state| state.cards.raise(card, now()));
        self.changed(host);
    }

    /// Sends the plain toast when toasts are preferred, else raises the card.
    pub fn toast_or_raise(
        &self,
        host: &impl NoticeHost<C>,
        title: &str,
        body: &str,
        card: impl FnOnce() -> C,
    ) {
        if self.toast_channel() {
            host.send_toast(title, body);
            return;
        }
        self.raise(host, card());
    }

    /// Sounds the card, then sends it the way the person can see it.
    pub fn announce_and_raise(&self, host: &impl NoticeHost<C>, card: C) {
        let toast = self.toast_channel();
        self.announce(host, &card, toast);
        if toast {
            return;
        }
        if self.hidden() {
            self.toast_out(host, &card);
            return;
        }
        self.raise(host, card);
    }

    /// Sounds and raises the card, or drops it while the surface is hidden.
    pub fn raise_on_surface(&self, host: &impl NoticeHost<C>, card: C) {
        if self.hidden() {
            return;
        }
        self.announce(host, &card, false);
        self.raise(host, card);
    }

    /// One round of new cards: all as toasts when toasts are preferred or the surface is
    /// hidden, else the last as a card. Returns whether the surface should be drawn.
    pub fn deliver(&self, host: &impl NoticeHost<C>, raised: Vec<C>, enabled: bool) -> bool {
        self.with(|_| ());
        let pending = self.pending.swap(false, Ordering::Relaxed);
        let Some(last) = raised.last().cloned() else {
            return pending;
        };
        if !enabled {
            return pending;
        }
        let hidden = self.hidden();
        if self.toast_channel() || hidden {
            let mut carded = false;
            for each in raised {
                host.delivering(&each);
                if !host.surface_only(&each) {
                    self.announce(host, &each, true);
                } else if !hidden {
                    self.announce(host, &each, false);
                    self.with(|state| state.cards.raise(each, now()));
                    carded = true;
                }
            }
            return pending || carded;
        }
        host.delivering(&last);
        self.announce(host, &last, false);
        self.with(|state| state.cards.raise(last, now()));
        true
    }

    /// What to draw now. `keep_all` is false while notifications are off, `held` while
    /// something else holds the screen.
    pub fn shown(&self, keep_all: bool, held: bool) -> Option<Shown<P, C>> {
        let mut guard = self.lock();
        let state = guard.as_mut()?;
        if let Some(panel) = state.asks.values().next().cloned() {
            state.cards.set_paused(true, now());
            return Some(Shown::Ask(panel));
        }
        if !keep_all {
            state.cards.retain(Card::preview, now());
        }
        state.cards.set_paused(held, now());
        let (card, life) = state.cards.draw(now())?;
        Some(Shown::Card(card.clone(), life))
    }

    /// Milliseconds until the gap before the next card ends.
    pub fn gap_ms(&self) -> Option<u32> {
        let left = self.lock().as_ref()?.cards.gap(now())?;
        Some((left * 1000.0).ceil() as u32)
    }

    pub fn showing(&self) -> Option<C> {
        self.lock()
            .as_ref()
            .and_then(|state| state.cards.showing().cloned())
    }

    /// Whether anything wants the surface.
    pub fn pending(&self, enabled: bool) -> bool {
        self.lock().as_ref().is_some_and(|state| {
            !state.asks.is_empty()
                || state
                    .cards
                    .showing()
                    .is_some_and(|card| enabled || card.preview())
        })
    }

    pub fn hover(&self, on: bool) {
        if let Some(state) = self.lock().as_mut() {
            state.cards.set_hovered(on, now());
        }
    }

    pub fn target(&self) -> Target<S, P, C> {
        let guard = self.lock();
        let Some(state) = guard.as_ref() else {
            return Target::Card(None);
        };
        match state.asks.iter().next() {
            Some((slot, panel)) => Target::Ask(*slot, panel.clone()),
            None => Target::Card(state.cards.showing().cloned()),
        }
    }

    pub fn dismiss(&self) {
        if let Some(state) = self.lock().as_mut() {
            state.cards.next(now());
        }
    }
}
