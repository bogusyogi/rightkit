//! One numbered read of the installed apps, shared by the views that only show them (summary,
//! detail, leftovers, icons), so each does not read the system again.
//!
//! A held read never authorises a change: an uninstall, or anything else that acts on an app,
//! reads the system afresh (`apps_windows::manage::UninstallHost::inventory`).

use std::sync::{Arc, Mutex};

use super::jobs::lock;

/// One read and its number. A later read has a larger one.
pub struct Snapshot<T> {
    pub number: u64,
    pub apps: Arc<Vec<T>>,
}

impl<T> Clone for Snapshot<T> {
    fn clone(&self) -> Self {
        Self {
            number: self.number,
            apps: self.apps.clone(),
        }
    }
}

struct State<T> {
    /// Numbers handed out, to reads and invalidations.
    issued: u64,
    /// The number of the newest read kept or invalidation; an older read is dropped.
    latest: u64,
    held: Option<Snapshot<T>>,
}

/// The host keeps one for its apps.
pub struct Inventory<T> {
    state: Mutex<State<T>>,
    /// So that views asking while nothing is held wait for one read.
    first: Mutex<()>,
}

impl<T> Default for Inventory<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Inventory<T> {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                issued: 0,
                latest: 0,
                held: None,
            }),
            first: Mutex::new(()),
        }
    }

    /// Reads now and keeps the result, unless a read started later or an invalidation made
    /// since already stands: then this one is dropped, and the newer one (read again when there
    /// is none) is answered instead.
    pub fn refresh(&self, read: impl Fn() -> Vec<T>) -> Snapshot<T> {
        loop {
            let number = {
                let mut state = lock(&self.state);
                state.issued += 1;
                state.issued
            };
            let apps = read();
            let mut state = lock(&self.state);
            if number > state.latest {
                state.latest = number;
                state.held = Some(Snapshot {
                    number,
                    apps: Arc::new(apps),
                });
            }
            if let Some(held) = &state.held {
                return held.clone();
            }
        }
    }

    fn held(&self) -> Option<Snapshot<T>> {
        lock(&self.state).held.clone()
    }

    /// The held read, or a first one.
    pub fn shared(&self, read: impl Fn() -> Vec<T>) -> Snapshot<T> {
        if let Some(held) = self.held() {
            return held;
        }
        let _first = lock(&self.first);
        self.held().unwrap_or_else(|| self.refresh(read))
    }

    /// The held read when every wanted app is in it, else a new one: an app installed since the
    /// read is not taken for a missing one.
    pub fn shared_holding(
        &self,
        read: impl Fn() -> Vec<T>,
        holds_all: impl Fn(&[T]) -> bool,
    ) -> Snapshot<T> {
        match self.held() {
            Some(held) if holds_all(&held.apps) => held,
            Some(_) => self.refresh(read),
            None => self.shared(read),
        }
    }

    /// Whether `number` is still the held read. Work begun on an older one drops its results.
    pub fn is_current(&self, number: u64) -> bool {
        lock(&self.state)
            .held
            .as_ref()
            .is_some_and(|held| held.number == number)
    }

    /// Drops the held read, and any read now under way, after a change to what is installed.
    pub fn invalidate(&self) {
        let mut state = lock(&self.state);
        state.issued += 1;
        state.latest = state.issued;
        state.held = None;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::Inventory;

    #[test]
    fn views_share_one_read_until_a_wanted_app_is_missing_from_it() {
        let inventory = Inventory::new();
        let reads = Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            vec![reads.get()]
        };
        let first = inventory.shared(read);
        assert_eq!(inventory.shared(read).number, first.number);
        let same = inventory.shared_holding(read, |apps| apps.contains(&1));
        assert_eq!((same.number, reads.get()), (first.number, 1));
        let newer = inventory.shared_holding(read, |apps| apps.contains(&2));
        assert_eq!(*newer.apps, [2]);
        assert!(inventory.is_current(newer.number) && !inventory.is_current(first.number));
    }

    #[test]
    fn a_read_that_ends_after_a_later_one_is_dropped() {
        let inventory = Inventory::new();
        let answer = inventory.refresh(|| {
            inventory.refresh(|| vec!["later"]);
            vec!["earlier"]
        });
        assert_eq!(*answer.apps, ["later"]);
        assert_eq!(*inventory.shared(Vec::new).apps, ["later"]);
    }

    #[test]
    fn a_read_under_way_at_an_invalidation_is_dropped_and_made_again() {
        let inventory = Inventory::new();
        let before = inventory.shared(|| vec![1]);
        let reads = Cell::new(0);
        inventory.invalidate();
        assert!(!inventory.is_current(before.number));
        let after = inventory.refresh(|| {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                inventory.invalidate();
            }
            vec![reads.get()]
        });
        assert_eq!(*after.apps, [2]);
    }
}
