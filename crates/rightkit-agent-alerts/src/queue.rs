//! One card at a time: what is showing, what waits behind it, and how long each stays while a
//! pointer rests on it or something else holds the screen. Times are Unix seconds from the
//! caller.

use std::collections::VecDeque;

/// Something shown for a fixed time.
pub trait Timed {
    fn seconds(&self) -> u64;
}

/// The most cards that wait; the oldest is dropped.
const WAITING_LIMIT: usize = 8;
/// The pause between one card leaving and the next appearing.
const BETWEEN: f64 = 0.65;

#[derive(Debug)]
pub struct CardQueue<T> {
    current: Option<(T, f64)>,
    waiting: VecDeque<T>,
    held: Option<f64>,
    hovered: bool,
    paused: bool,
    after: f64,
}

impl<T> Default for CardQueue<T> {
    fn default() -> Self {
        Self {
            current: None,
            waiting: VecDeque::new(),
            held: None,
            hovered: false,
            paused: false,
            after: 0.0,
        }
    }
}

impl<T: Timed> CardQueue<T> {
    /// Shows `card`, or queues it while another is up or held.
    pub fn raise(&mut self, card: T, now: f64) {
        if self.held.is_some() || self.current.as_ref().is_some_and(|(_, until)| now < *until) {
            self.waiting.push_back(card);
            if self.waiting.len() > WAITING_LIMIT {
                self.waiting.pop_front();
            }
        } else {
            let until = now + card.seconds() as f64;
            self.current = Some((card, until));
            self.settle(now);
        }
    }

    fn settle(&mut self, now: f64) {
        let Some((_, until)) = self.current.as_mut() else {
            self.held = None;
            return;
        };
        match (self.hovered || self.paused, self.held) {
            (true, None) => self.held = Some((*until - now).max(0.0)),
            (false, Some(left)) => {
                *until = now + left;
                self.held = None;
            }
            _ => {}
        }
    }

    /// The pointer rests on the card, or left it.
    pub fn set_hovered(&mut self, hovered: bool, now: f64) {
        self.hovered = hovered;
        self.settle(now);
    }

    /// Something else holds the screen, or let go of it.
    pub fn set_paused(&mut self, paused: bool, now: f64) {
        if paused != self.paused {
            self.paused = paused;
            self.settle(now);
        }
    }

    /// Takes the showing card down and brings up the next one after a short gap.
    pub fn next(&mut self, now: f64) {
        self.held = None;
        self.hovered = false;
        self.after = now + BETWEEN;
        let after = self.after;
        self.current = self.waiting.pop_front().map(|card| {
            let until = after + card.seconds() as f64;
            (card, until)
        });
    }

    /// Drops every waiting and showing card `keep` refuses.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool, now: f64) {
        self.waiting.retain(|card| keep(card));
        if self.current.as_ref().is_some_and(|(card, _)| !keep(card)) {
            self.held = None;
            self.current = self.waiting.pop_front().map(|card| {
                let until = now + card.seconds() as f64;
                (card, until)
            });
        }
    }

    pub fn showing(&self) -> Option<&T> {
        self.current.as_ref().map(|(card, _)| card)
    }

    /// Seconds until the gap before the next card ends.
    pub fn gap(&self, now: f64) -> Option<f64> {
        self.current.as_ref()?;
        let left = self.after - now;
        (left > 0.0).then_some(left)
    }

    /// The card to draw and the share of its time left. A card whose time is up is taken down.
    pub fn draw(&mut self, now: f64) -> Option<(&T, Option<f32>)> {
        if now < self.after {
            return None;
        }
        let expired = self.held.is_none()
            && self
                .current
                .as_ref()
                .is_some_and(|(_, until)| now >= *until);
        if expired {
            self.next(now);
            return None;
        }
        let held = self.held;
        self.current.as_ref().map(|(card, until)| {
            let left = held.unwrap_or_else(|| *until - now);
            let total = card.seconds() as f64;
            let share = (total > 0.0).then(|| (left / total).clamp(0.0, 1.0) as f32);
            (card, share)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Timed for u64 {
        fn seconds(&self) -> u64 {
            *self
        }
    }

    #[test]
    fn a_second_card_waits_for_the_first_and_the_gap() {
        let mut queue = CardQueue::default();
        queue.raise(5u64, 100.0);
        queue.raise(6u64, 101.0);
        assert_eq!(queue.showing(), Some(&5));
        assert!(queue.draw(105.0).is_none());
        assert_eq!(queue.showing(), Some(&6));
        assert!(queue.draw(105.5).is_none());
        assert_eq!(queue.draw(105.65), Some((&6, Some(1.0))));
    }

    #[test]
    fn a_held_card_keeps_its_remaining_time() {
        let mut queue = CardQueue::default();
        queue.raise(10u64, 0.0);
        queue.set_hovered(true, 4.0);
        assert_eq!(queue.draw(60.0), Some((&10, Some(0.6))));
        queue.set_hovered(false, 60.0);
        assert!(queue.draw(65.0).is_some());
        assert!(queue.draw(66.0).is_none());
    }
}
