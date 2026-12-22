//! Gmail allows each person 6,000 quota units a minute in one project and answers 403 above that,
//! to everything, a click in the app included. Message fetches are counted here per account, and
//! background work waits before the limit so that what the person does still goes through.

use crate::google::Google;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// `messages.get` with the body, and without it (Google's published costs).
pub(crate) const FULL_MESSAGE: u32 = 60;
pub(crate) const MESSAGE_HEADERS: u32 = 20;

const WINDOW: Duration = Duration::from_secs(60);

/// Who is asking. Each class stops at its own share of the minute.
#[derive(Clone, Copy)]
pub(crate) enum Class {
    /// The person waits for it: counted, never held back.
    Person,
    /// Keeping the mailbox current.
    Sync,
    /// Downloading the archive.
    Archive,
}

impl Class {
    const fn limit(self) -> u32 {
        match self {
            Class::Person => u32::MAX,
            Class::Sync => 5_000,
            Class::Archive => 3_000,
        }
    }
}

/// When units were spent, oldest first.
type Spending = VecDeque<(Instant, u32)>;

/// The last minute's spending, per account.
static SPENT: Mutex<Option<HashMap<usize, Spending>>> = Mutex::new(None);

/// Count `units` for the account of `g`, first waiting until its class has room.
pub(crate) async fn spend(g: &Google, units: u32, class: Class) {
    let Some(account) = g.account_key() else {
        // No usable grant: the request itself reports that.
        return;
    };
    while let Some(wait) = take(account, units, class) {
        tokio::time::sleep(wait).await;
    }
}

/// Take `units` now, or say how long until the oldest spending leaves the window.
fn take(account: usize, units: u32, class: Class) -> Option<Duration> {
    let now = Instant::now();
    let mut spent = SPENT.lock().unwrap_or_else(PoisonError::into_inner);
    let entries = spent
        .get_or_insert_with(HashMap::new)
        .entry(account)
        .or_default();
    while entries
        .front()
        .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
    {
        entries.pop_front();
    }
    let used: u32 = entries.iter().map(|(_, units)| units).sum();
    if let Some((oldest, _)) = entries.front() {
        if used.saturating_add(units) > class.limit() {
            let left = WINDOW.saturating_sub(now.duration_since(*oldest));
            return Some(left.max(Duration::from_millis(50)));
        }
    }
    entries.push_back((now, units));
    None
}
