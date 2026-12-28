//! The chat card that jumps to one existing device and session. The card names them; it authorizes
//! nothing. It is a hand-off ("Take Over") only when the runner has confirmed that both its input and
//! its screen observation are paused; otherwise it only opens the desktop. A hand-off ends by an
//! explicit Resume, after which the agent reads the current state again before it acts.
//!
//! The pause is written to `take-over.json` in the host app's state folder, so it holds in every
//! process that runs a screen tool: `screen::user_in_control` refuses while it is paused, and
//! `screen.act` stays refused after Resume until a `screen.observe` has succeeded.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Refusal, Result};

/// How long an unopened card can be opened, in seconds.
pub const CARD_SECS: u64 = 600;

/// The exact device and session a card names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub device: String,
    pub session: String,
}

/// What the host sees of the card's target right now.
#[derive(Debug, Clone, Copy)]
pub struct Presence {
    pub device: bool,
    pub session: bool,
}

/// The runner's confirmation of what it has paused. A harness that cannot pause sends none.
#[derive(Debug, Clone)]
pub struct PauseAck {
    pub target: Target,
    pub input: bool,
    pub observation: bool,
}

/// What the card offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
    TakeOver,
    OpenDesktop,
    Expired,
    DeviceGone,
    SessionGone,
}

/// Where a card is. Only an `Offered` card can be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Offered,
    /// The desktop was opened with no hand-off.
    Opened,
    /// The user holds a confirmed hand-off; only Resume ends it.
    Paused,
    /// Resumed; the agent has not read the current state yet.
    Reread,
    Done,
}

/// One card. The clock is the caller's, in unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeOver {
    pub target: Target,
    pub expires: u64,
    pub phase: Phase,
}

fn stale() -> Refusal {
    Refusal::new("stale_card", "this card names another device or session")
}

impl TakeOver {
    pub fn new(target: Target, now: u64) -> Self {
        Self {
            target,
            expires: now.saturating_add(CARD_SECS),
            phase: Phase::Offered,
        }
    }

    pub fn offer(&self, presence: Presence, ack: Option<&PauseAck>, now: u64) -> Offer {
        if now >= self.expires {
            Offer::Expired
        } else if !presence.device {
            Offer::DeviceGone
        } else if !presence.session {
            Offer::SessionGone
        } else if ack.is_some_and(|a| a.target == self.target && a.input && a.observation) {
            Offer::TakeOver
        } else {
            Offer::OpenDesktop
        }
    }

    /// The card as `TakeOverCard` in `@rightkit/system-ui` reads it.
    pub fn view(&self, presence: Presence, ack: Option<&PauseAck>, now: u64) -> serde_json::Value {
        serde_json::json!({
            "target": self.target,
            "offer": self.offer(presence, ack, now),
            "phase": self.phase,
            "expires": self.expires,
        })
    }

    /// The user presses the card. Answers `TakeOver` or `OpenDesktop`; only the first pauses.
    pub fn open(
        &mut self,
        asked: &Target,
        presence: Presence,
        ack: Option<&PauseAck>,
        now: u64,
    ) -> Result<Offer> {
        if *asked != self.target {
            return Err(stale());
        }
        if self.phase != Phase::Offered {
            return Err(Refusal::new("card_used", "this card was already used"));
        }
        let offer = self.offer(presence, ack, now);
        self.phase = match offer {
            Offer::TakeOver => Phase::Paused,
            Offer::OpenDesktop => Phase::Opened,
            Offer::Expired => return Err(Refusal::new("card_expired", "this card has expired")),
            Offer::DeviceGone => {
                return Err(Refusal::new("device_gone", "that device is not reachable"));
            }
            Offer::SessionGone => {
                return Err(Refusal::new(
                    "session_gone",
                    "that session no longer exists",
                ));
            }
        };
        Ok(offer)
    }

    /// The user's explicit Resume. Neither the card's expiry nor a lost device resumes by itself.
    pub fn resume(&mut self, asked: &Target) -> Result<()> {
        if *asked != self.target {
            return Err(stale());
        }
        if self.phase != Phase::Paused {
            return Err(Refusal::new("not_paused", "there is no hand-off to resume"));
        }
        self.phase = Phase::Reread;
        Ok(())
    }

    /// The agent may look: never while the user holds the hand-off.
    pub fn may_observe(&self) -> Result<()> {
        if self.phase == Phase::Paused {
            return Err(Refusal::new(
                "user_in_control",
                "the user has taken over; wait for Resume",
            ));
        }
        Ok(())
    }

    /// The agent may act: not while paused, and not before it has read the current state.
    pub fn may_act(&self) -> Result<()> {
        self.may_observe()?;
        if self.phase == Phase::Reread {
            return Err(Refusal::new(
                "reread_needed",
                "the user had control; call screen.observe again before acting",
            ));
        }
        Ok(())
    }

    /// The agent has read the current state of `asked`.
    pub fn reread(&mut self, asked: &Target) {
        if self.phase == Phase::Reread && *asked == self.target {
            self.phase = Phase::Done;
        }
    }
}

fn path() -> Option<PathBuf> {
    rightkit_app_host::state_root().map(|root| root.join("take-over.json"))
}

/// The hand-off on file. A file that cannot be read or parsed is an error, so the gates fail closed.
fn load(path: &Path) -> Result<Option<TakeOver>> {
    let unreadable = || Refusal::new("user_in_control", "the take-over state cannot be read");
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| unreadable()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unreadable()),
    }
}

/// Keeps the pause (`Paused`, `Reread`) on file and removes it in every other phase.
fn save(path: &Path, card: &TakeOver) -> Result<()> {
    let failed = || Refusal::new("write_failed", "the take-over state could not be saved");
    if !matches!(card.phase, Phase::Paused | Phase::Reread) {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed()),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        rightkit_fs::ensure_private_dir(dir).map_err(|_| failed())?;
    }
    let bytes = serde_json::to_vec(card).map_err(|_| failed())?;
    rightkit_fs::atomic_write_with_options(
        path,
        rightkit_fs::AtomicWriteOptions {
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, &bytes),
    )
    .map_err(|_| failed())
}

/// Writes the pause after `open` or `resume`. The host calls this before it tells the user they
/// have control.
pub fn publish(card: &TakeOver) -> Result<()> {
    let path = path().ok_or_else(|| Refusal::new("write_failed", "there is no state folder"))?;
    save(&path, card)
}

/// The hand-off on file, for the host that resumes it.
pub fn current() -> Result<Option<TakeOver>> {
    path().map_or(Ok(None), |p| load(&p))
}

pub(crate) fn check_observe() -> Result<()> {
    current()?.map_or(Ok(()), |card| card.may_observe())
}

pub(crate) fn check_act() -> Result<()> {
    current()?.map_or(Ok(()), |card| card.may_act())
}

/// A `screen.observe` succeeded: a resumed hand-off is over.
pub(crate) fn observed() {
    if let Some(path) = path() {
        observed_at(&path);
    }
}

fn observed_at(path: &Path) {
    if let Ok(Some(mut card)) = load(path) {
        let target = card.target.clone();
        card.reread(&target);
        // A file that cannot be removed keeps acting refused.
        let _ = save(path, &card);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(session: &str) -> Target {
        Target {
            device: "device-a".into(),
            session: session.into(),
        }
    }

    const HERE: Presence = Presence {
        device: true,
        session: true,
    };

    fn ack(input: bool, observation: bool) -> PauseAck {
        PauseAck {
            target: target("s1"),
            input,
            observation,
        }
    }

    #[test]
    fn take_over_needs_both_pauses_confirmed_for_this_session() {
        let card = TakeOver::new(target("s1"), 100);
        let offer = |a: Option<&PauseAck>| card.offer(HERE, a, 101);
        assert_eq!(offer(Some(&ack(true, true))), Offer::TakeOver);
        assert_eq!(offer(Some(&ack(true, false))), Offer::OpenDesktop);
        assert_eq!(offer(Some(&ack(false, true))), Offer::OpenDesktop);
        assert_eq!(offer(None), Offer::OpenDesktop);
        let other = PauseAck {
            target: target("s2"),
            ..ack(true, true)
        };
        assert_eq!(offer(Some(&other)), Offer::OpenDesktop);
        let gone = Presence {
            device: false,
            session: true,
        };
        assert_eq!(card.offer(gone, None, 101), Offer::DeviceGone);
        assert_eq!(card.offer(HERE, None, 100 + CARD_SECS), Offer::Expired);
    }

    #[test]
    fn stale_expired_and_replayed_cards_are_refused() {
        let ack = ack(true, true);
        let mut card = TakeOver::new(target("s1"), 100);
        assert_eq!(card.resume(&target("s1")).unwrap_err().code, "not_paused");
        let stale = card.open(&target("s2"), HERE, Some(&ack), 101);
        assert_eq!(stale.unwrap_err().code, "stale_card");
        let late = card.open(&target("s1"), HERE, Some(&ack), 100 + CARD_SECS);
        assert_eq!(late.unwrap_err().code, "card_expired");
        card.open(&target("s1"), HERE, Some(&ack), 101).unwrap();
        let again = card.open(&target("s1"), HERE, Some(&ack), 102);
        assert_eq!(again.unwrap_err().code, "card_used");
        assert_eq!(card.resume(&target("s2")).unwrap_err().code, "stale_card");
    }

    #[test]
    fn the_filed_pause_holds_until_resume_and_a_fresh_read() {
        let dir = std::env::temp_dir().join(format!("rk-take-over-{}", std::process::id()));
        let file = dir.join("take-over.json");
        let mut card = TakeOver::new(target("s1"), 100);
        card.open(&target("s1"), HERE, Some(&ack(true, true)), 101)
            .unwrap();
        save(&file, &card).unwrap();
        let held = load(&file).unwrap().unwrap();
        assert_eq!(held.may_observe().unwrap_err().code, "user_in_control");
        observed_at(&file);
        assert_eq!(load(&file).unwrap().unwrap().phase, Phase::Paused);
        card.resume(&target("s1")).unwrap();
        save(&file, &card).unwrap();
        let resumed = load(&file).unwrap().unwrap();
        assert!(resumed.may_observe().is_ok());
        assert_eq!(resumed.may_act().unwrap_err().code, "reread_needed");
        observed_at(&file);
        assert_eq!(load(&file).unwrap(), None);
        std::fs::write(&file, b"half").unwrap();
        assert_eq!(load(&file).unwrap_err().code, "user_in_control");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
