//! The chat card that jumps to one existing device and session. The card names them; it authorizes
//! nothing. It is a hand-off ("Take Over") only when the runner has confirmed that both its input and
//! its screen observation are paused; otherwise it only opens the desktop. A hand-off ends by an
//! explicit Resume, after which the agent reads the current state again before it acts.
//!
//! The runner is this crate's screen tools. `take` asks it to pause one chat: the pause is written
//! to `take-over.json` in the host app's state folder, so new calls of that chat are refused in
//! every process that runs a screen tool, and `take` then waits for the calls already running to
//! return (each holds a shared file lock). Only then is there a [`PauseAck`]. A screen action
//! presses and releases its keys and buttons within its own call, and a standing foreground lease
//! is ended. After Resume that chat's `screen.act` stays refused until that chat's own
//! `screen.observe` has succeeded. Other chats are not paused; a caller that does not say which
//! chat it is could be the paused one, so it is refused while any chat is paused.
//!
//! The pause covers these tools only: not a terminal, and not an agent's own screen control.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{Refusal, Result};

/// How long an unopened card can be opened, in seconds.
pub const CARD_SECS: u64 = 600;

/// How long a pause waits for the chat's running calls to return.
const DRAIN: Duration = Duration::from_secs(10);

/// Whether this build has screen tools to pause.
const RUNNER_BUILT: bool = cfg!(any(target_os = "macos", windows));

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
    /// The chat runs on this computer, so this computer's screen tools are the ones it uses.
    pub local: bool,
}

/// The runner's confirmation of what it has paused, made only by the pause itself. It holds only in
/// the process that made it, and only while that same pause (its generation) is still on file.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PauseAck {
    pub target: Target,
    pub input: bool,
    pub observation: bool,
    pub generation: u64,
    process: u32,
    file: PathBuf,
}

impl PauseAck {
    fn holds(&self, target: &Target) -> bool {
        self.target == *target
            && self.input
            && self.observation
            && self.process == std::process::id()
            && load(&self.file).is_ok_and(|cards| {
                cards.iter().any(|card| {
                    card.target == self.target
                        && card.phase == Phase::Paused
                        && card.generation == self.generation
                })
            })
    }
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
    /// Which pause this is; 0 before there is one.
    #[serde(default)]
    pub generation: u64,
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
            generation: 0,
        }
    }

    pub fn offer(&self, presence: Presence, ack: Option<&PauseAck>, now: u64) -> Offer {
        if now >= self.expires {
            Offer::Expired
        } else if !presence.device {
            Offer::DeviceGone
        } else if !presence.session {
            Offer::SessionGone
        } else if ack.is_some_and(|a| a.holds(&self.target)) {
            Offer::TakeOver
        } else {
            Offer::OpenDesktop
        }
    }

    /// The card as `TakeOverCard` in `@rightkit/system-ui` reads it.
    pub fn view(&self, presence: Presence, ack: Option<&PauseAck>, now: u64) -> serde_json::Value {
        let mut offer = self.offer(presence, ack, now);
        // The button asks the runner to pause (`take`); "You have control" needs its answer.
        if offer == Offer::OpenDesktop
            && self.phase == Phase::Offered
            && presence.local
            && RUNNER_BUILT
        {
            offer = Offer::TakeOver;
        }
        serde_json::json!({
            "target": self.target,
            "offer": offer,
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
            Offer::TakeOver => {
                self.generation = ack.map_or(0, |a| a.generation);
                Phase::Paused
            }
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

fn folder() -> Option<PathBuf> {
    rightkit_app_host::state_root()
}

fn file_in(dir: &Path) -> PathBuf {
    dir.join("take-over.json")
}

fn unreadable() -> Refusal {
    Refusal::new("user_in_control", "the take-over state cannot be read")
}

fn failed() -> Refusal {
    Refusal::new("write_failed", "the take-over state could not be saved")
}

/// The pauses on file. A file that cannot be read or parsed is an error, so the gates fail closed.
fn load(path: &Path) -> Result<Vec<TakeOver>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unreadable()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(unreadable()),
    }
}

fn lock_file(dir: &Path, name: &str) -> std::io::Result<File> {
    rightkit_fs::ensure_private_dir(dir).map_err(std::io::Error::other)?;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("take-over.{name}.lock")))
}

/// The lock one chat's running calls share. Ids that map to one name only wait for each other.
fn session_lock(dir: &Path, session: &str) -> std::io::Result<File> {
    let name: String = session
        .chars()
        .take(128)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    lock_file(dir, &format!("chat-{name}"))
}

/// Keeps this chat's pause (`Paused`, `Reread`) on file and removes it in every other phase.
fn save(dir: &Path, card: &TakeOver) -> Result<()> {
    let writing = lock_file(dir, "state").map_err(|_| failed())?;
    writing.lock().map_err(|_| failed())?;
    let path = file_in(dir);
    let mut cards = load(&path)?;
    cards.retain(|kept| kept.target.session != card.target.session);
    if matches!(card.phase, Phase::Paused | Phase::Reread) {
        cards.push(card.clone());
    }
    if cards.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed()),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec(&cards).map_err(|_| failed())?;
    rightkit_fs::atomic_write_with_options(
        &path,
        rightkit_fs::AtomicWriteOptions {
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, &bytes),
    )
    .map_err(|_| failed())
}

/// The runner's pause: refuse new calls of this chat, then wait until none is running.
fn pause_in(dir: &Path, card: &TakeOver, wait: Duration) -> Result<PauseAck> {
    let mut paused = card.clone();
    paused.phase = Phase::Paused;
    paused.generation = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |since| since.as_nanos() as u64);
    save(dir, &paused)?;
    let drained = || -> std::io::Result<bool> {
        let until = Instant::now() + wait;
        for file in [
            session_lock(dir, &paused.target.session)?,
            lock_file(dir, "unnamed")?,
        ] {
            while file.try_lock().is_err() {
                if Instant::now() >= until {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Ok(true)
    };
    if !matches!(drained(), Ok(true)) {
        paused.phase = Phase::Done;
        save(dir, &paused)?;
        return Err(Refusal::new(
            "action_running",
            "a screen action of that chat has not finished, so nothing was taken over; try again",
        ));
    }
    Ok(PauseAck {
        target: paused.target.clone(),
        input: true,
        observation: true,
        generation: paused.generation,
        process: std::process::id(),
        file: file_in(dir),
    })
}

/// The user presses the card's button. For a chat on this computer the runner is asked to pause
/// first, and the hand-off is taken only with its answer; the pause is then already on file.
pub fn take(card: &mut TakeOver, asked: &Target, presence: Presence, now: u64) -> Result<Offer> {
    let usable = *asked == card.target
        && card.phase == Phase::Offered
        && card.offer(presence, None, now) == Offer::OpenDesktop;
    if !(usable && presence.local && RUNNER_BUILT) {
        return card.open(asked, presence, None, now);
    }
    let dir = folder().ok_or_else(failed)?;
    let ack = pause_in(&dir, card, DRAIN)?;
    crate::screen::lease_end();
    card.open(asked, presence, Some(&ack), now)
}

/// Writes the pause after `resume`. The host calls this before it tells the user so.
pub fn publish(card: &TakeOver) -> Result<()> {
    save(&folder().ok_or_else(failed)?, card)
}

/// The pause on file for `target`, for the host that shows and resumes it.
pub fn current(target: &Target) -> Result<Option<TakeOver>> {
    let Some(dir) = folder() else {
        return Ok(None);
    };
    Ok(load(&file_in(&dir))?
        .into_iter()
        .find(|card| card.target == *target))
}

/// Who is calling, from the client key of the running call (`approvals::current_client`).
enum Caller<'a> {
    Chat(&'a str),
    /// The engine's own agent for the owner's task: no chat.
    OwnAgent,
    /// Could be any chat.
    Unnamed,
}

fn caller(client: &str) -> Caller<'_> {
    match client
        .strip_prefix("chat:")
        .or_else(|| client.strip_prefix("agent:chat:"))
    {
        Some(id) => Caller::Chat(id),
        None if client == "agent" => Caller::OwnAgent,
        None => Caller::Unnamed,
    }
}

/// Whether `client` may look (`act` false) or act now.
fn check_in(dir: &Path, client: &str, act: bool) -> Result<()> {
    let caller = caller(client);
    if matches!(caller, Caller::OwnAgent) {
        return Ok(());
    }
    for card in load(&file_in(dir))? {
        match caller {
            Caller::Chat(id) if card.target.session == id => {
                if act {
                    card.may_act()?;
                } else {
                    card.may_observe()?;
                }
            }
            Caller::Unnamed => card.may_observe()?,
            _ => {}
        }
    }
    Ok(())
}

/// Held for as long as a tool call runs; a pause waits for it to be dropped.
pub(crate) struct Running {
    _lock: Option<File>,
}

fn enter_in(dir: &Path, client: &str) -> Result<Running> {
    let lock = match caller(client) {
        Caller::Chat(id) => Some(session_lock(dir, id)),
        Caller::Unnamed => Some(lock_file(dir, "unnamed")),
        Caller::OwnAgent => None,
    };
    let lock = lock.transpose().map_err(|_| unreadable())?;
    if let Some(lock) = &lock {
        lock.lock_shared().map_err(|_| unreadable())?;
    }
    check_in(dir, client, false)?;
    Ok(Running { _lock: lock })
}

/// Marks a call that reads or drives the screen as running, or refuses it.
pub(crate) fn enter() -> Result<Running> {
    match folder() {
        Some(dir) => enter_in(&dir, &crate::approvals::current_client()),
        None => Ok(Running { _lock: None }),
    }
}

fn check(act: bool) -> Result<()> {
    folder().map_or(Ok(()), |dir| {
        check_in(&dir, &crate::approvals::current_client(), act)
    })
}

pub(crate) fn check_observe() -> Result<()> {
    check(false)
}

pub(crate) fn check_act() -> Result<()> {
    check(true)
}

/// A `screen.observe` succeeded: this chat's resumed hand-off is over.
pub(crate) fn observed() {
    if let Some(dir) = folder() {
        observed_in(&dir, &crate::approvals::current_client());
    }
}

fn observed_in(dir: &Path, client: &str) {
    let Caller::Chat(id) = caller(client) else {
        return;
    };
    let cards = load(&file_in(dir)).unwrap_or_default();
    if let Some(mut card) = cards.into_iter().find(|c| c.target.session == id) {
        let target = card.target.clone();
        card.reread(&target);
        // A file that cannot be written keeps acting refused.
        let _ = save(dir, &card);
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
        local: true,
    };

    fn folder_for(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-take-over-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn pause(dir: &Path, card: &TakeOver) -> Result<PauseAck> {
        pause_in(dir, card, Duration::from_millis(100))
    }

    #[test]
    fn an_ack_holds_only_for_its_chat_and_its_own_pause() {
        let dir = folder_for("ack");
        let card = TakeOver::new(target("s1"), 100);
        let first = pause(&dir, &card).unwrap();
        assert_eq!(card.offer(HERE, Some(&first), 101), Offer::TakeOver);
        let other = TakeOver::new(target("s2"), 100);
        assert_eq!(other.offer(HERE, Some(&first), 101), Offer::OpenDesktop);
        let second = pause(&dir, &card).unwrap();
        assert_eq!(card.offer(HERE, Some(&first), 101), Offer::OpenDesktop);
        assert_eq!(card.offer(HERE, Some(&second), 101), Offer::TakeOver);
        let elsewhere = PauseAck {
            process: second.process.wrapping_add(1),
            ..second.clone()
        };
        assert_eq!(card.offer(HERE, Some(&elsewhere), 101), Offer::OpenDesktop);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_running_call_prevents_the_ack_and_leaves_no_pause() {
        let dir = folder_for("running");
        let card = TakeOver::new(target("s1"), 100);
        let running = enter_in(&dir, "chat:s1").unwrap();
        assert_eq!(pause(&dir, &card).unwrap_err().code, "action_running");
        assert!(check_in(&dir, "chat:s1", true).is_ok());
        drop(running);
        pause(&dir, &card).unwrap();
        assert_eq!(
            enter_in(&dir, "chat:s1").err().unwrap().code,
            "user_in_control"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_pause_and_the_fresh_read_are_per_chat() {
        let dir = folder_for("per-chat");
        let mut card = TakeOver::new(target("s1"), 100);
        let ack = pause(&dir, &card).unwrap();
        card.open(&target("s1"), HERE, Some(&ack), 101).unwrap();
        let code = |client: &str, act| check_in(&dir, client, act).map_err(|e| e.code);
        assert_eq!(code("chat:s1", false), Err("user_in_control"));
        assert_eq!(code("agent:chat:s1", true), Err("user_in_control"));
        assert_eq!(code("local:cli", false), Err("user_in_control"));
        assert_eq!(code("chat:s2", true), Ok(()));
        card.resume(&target("s1")).unwrap();
        save(&dir, &card).unwrap();
        observed_in(&dir, "chat:s2");
        assert_eq!(code("chat:s1", false), Ok(()));
        assert_eq!(code("chat:s1", true), Err("reread_needed"));
        observed_in(&dir, "chat:s1");
        assert_eq!(code("chat:s1", true), Ok(()));
        std::fs::write(file_in(&dir), b"half").unwrap();
        assert_eq!(code("chat:s1", false), Err("user_in_control"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stale_expired_and_replayed_cards_are_refused() {
        let dir = folder_for("stale");
        let mut card = TakeOver::new(target("s1"), 100);
        let ack = pause(&dir, &card).unwrap();
        assert_eq!(card.resume(&target("s1")).unwrap_err().code, "not_paused");
        let stale = card.open(&target("s2"), HERE, Some(&ack), 101);
        assert_eq!(stale.unwrap_err().code, "stale_card");
        let late = card.open(&target("s1"), HERE, Some(&ack), 100 + CARD_SECS);
        assert_eq!(late.unwrap_err().code, "card_expired");
        card.open(&target("s1"), HERE, Some(&ack), 101).unwrap();
        let again = card.open(&target("s1"), HERE, Some(&ack), 102);
        assert_eq!(again.unwrap_err().code, "card_used");
        assert_eq!(card.resume(&target("s2")).unwrap_err().code, "stale_card");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
