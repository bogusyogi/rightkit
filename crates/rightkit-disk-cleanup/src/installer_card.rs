//! The card for a mounted installer image: a poll that keeps one card, forgets a dismissed drive
//! once it goes, and one eject at a time whose error stays on the card. The host asks its engine
//! for the images and the eject ([`crate::eject_windows`]), and draws the card.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::eject_windows::InstallerImage;

/// What the card asks of its host.
pub trait ImageCardHost: Sync {
    /// The preference that turns the card on.
    fn enabled(&self) -> bool;
    fn engine_running(&self) -> bool;
    /// A read from the engine; `None` when it did not answer.
    fn ask(&self, method: &str, params: Value, within: Duration) -> Option<Value>;
    /// An action on the engine; the error is what the card shows.
    fn act(&self, method: &str, params: Value, within: Duration) -> Result<(), String>;
    /// The card changed.
    fn changed(&self);
    fn thread_failed(&self, reason: &str);
}

/// The host's method names, times and thread names.
#[derive(Clone, Copy, Debug)]
pub struct ImageCardConfig {
    /// Answers `[{"mount":..,"installer":..}]`.
    pub list_method: &'static str,
    /// Takes `{"mount":..}`.
    pub eject_method: &'static str,
    pub poll: Duration,
    pub list_within: Duration,
    pub eject_within: Duration,
    pub poll_thread: &'static str,
    pub eject_thread: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallerCard {
    pub image: InstallerImage,
    /// Why the last eject of this image failed.
    pub problem: Option<String>,
}

impl InstallerCard {
    /// The drive without its trailing separator, like `E:`.
    pub fn drive(&self) -> &str {
        self.image.mount.trim_end_matches(['\\', '/'])
    }
}

/// What a person can answer the card with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageChoice {
    Eject,
    Dismiss,
}

impl InstallerCard {
    /// The answers on offer: none while an eject runs.
    pub fn choices(&self, busy: bool) -> &'static [ImageChoice] {
        if busy {
            &[]
        } else {
            &[ImageChoice::Eject, ImageChoice::Dismiss]
        }
    }
}

struct Model {
    card: Option<InstallerCard>,
    dismissed: BTreeSet<String>,
    busy: bool,
}

pub struct ImageCardFlow<H: ImageCardHost + 'static> {
    host: H,
    config: ImageCardConfig,
    model: Mutex<Model>,
    started: AtomicBool,
    /// Raised by each stop. A poller ends when it is not the one it was started under, so one that is still inside
    /// its look when polling is started again does not stay beside the new one.
    run: AtomicU64,
    wake: (Mutex<()>, Condvar),
}

fn card_for(found: &[InstallerImage], dismissed: &BTreeSet<String>) -> Option<InstallerCard> {
    found
        .iter()
        .find(|image| !dismissed.contains(&image.mount))
        .map(|image| InstallerCard {
            image: image.clone(),
            problem: None,
        })
}

impl<H: ImageCardHost + 'static> ImageCardFlow<H> {
    pub const fn new(host: H, config: ImageCardConfig) -> Self {
        Self {
            host,
            config,
            model: Mutex::new(Model {
                card: None,
                dismissed: BTreeSet::new(),
                busy: false,
            }),
            started: AtomicBool::new(false),
            run: AtomicU64::new(0),
            wake: (Mutex::new(()), Condvar::new()),
        }
    }

    fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fetch(&self) -> Option<Vec<InstallerImage>> {
        if !self.host.engine_running() {
            return None;
        }
        let value = self
            .host
            .ask(self.config.list_method, json!({}), self.config.list_within)?;
        Some(
            value
                .as_array()?
                .iter()
                .filter_map(|item| {
                    Some(InstallerImage {
                        mount: item.get("mount")?.as_str()?.to_string(),
                        installer: item.get("installer")?.as_str()?.to_string(),
                    })
                })
                .collect(),
        )
    }

    fn look(&self) {
        let changed = if self.host.enabled() {
            let Some(found) = self.fetch() else { return };
            let mut guard = self.model();
            let model = &mut *guard;
            model
                .dismissed
                .retain(|mount| found.iter().any(|image| &image.mount == mount));
            let before = model.card.clone();
            if model
                .card
                .as_ref()
                .is_some_and(|card| !found.iter().any(|image| image.mount == card.image.mount))
            {
                model.card = None;
            }
            if model.card.is_none() && !model.busy {
                model.card = card_for(&found, &model.dismissed);
            }
            model.card != before
        } else {
            self.model().card.take().is_some()
        };
        if changed {
            self.host.changed();
        }
    }

    fn poller(&self, run: u64) {
        let ended = || self.run.load(Ordering::SeqCst) != run;
        while !ended() {
            self.look();
            let guard = self.wake.0.lock().unwrap_or_else(PoisonError::into_inner);
            if ended() {
                return;
            }
            drop(
                self.wake
                    .1
                    .wait_timeout_while(guard, self.config.poll, |_| !ended())
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }

    /// Starts polling, once until [`ImageCardFlow::stop`]. `prepare` runs before the first poll
    /// of a start that takes effect.
    pub fn start(&'static self, prepare: impl FnOnce()) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let run = self.run.load(Ordering::SeqCst);
        prepare();
        if let Err(error) = std::thread::Builder::new()
            .name(self.config.poll_thread.into())
            .spawn(move || self.poller(run))
        {
            self.host.thread_failed(&error.to_string());
        }
    }

    pub fn stop(&self) {
        {
            let _guard = self.wake.0.lock().unwrap_or_else(PoisonError::into_inner);
            self.run.fetch_add(1, Ordering::SeqCst);
        }
        self.wake.1.notify_all();
        self.started.store(false, Ordering::SeqCst);
    }

    /// The card shown and whether an eject is running.
    pub fn view(&self) -> Option<(InstallerCard, bool)> {
        let model = self.model();
        model.card.clone().map(|card| (card, model.busy))
    }

    pub fn card_up(&self) -> bool {
        self.model().card.is_some()
    }

    /// Takes the card down until its drive goes and comes back.
    pub fn dismiss(&self) {
        let mut model = self.model();
        if let Some(card) = model.card.take() {
            model.dismissed.insert(card.image.mount);
        }
        drop(model);
        self.host.changed();
    }

    /// Ejects the card's image in the background; ignored while an eject runs.
    pub fn eject(&'static self) {
        let mut model = self.model();
        if model.busy {
            return;
        }
        let Some(mount) = model.card.as_ref().map(|card| card.image.mount.clone()) else {
            return;
        };
        model.busy = true;
        if let Some(card) = model.card.as_mut() {
            card.problem = None;
        }
        drop(model);
        self.host.changed();
        self.spawn_eject(mount);
    }

    fn spawn_eject(&'static self, mount: String) {
        let spawned = std::thread::Builder::new()
            .name(self.config.eject_thread.into())
            .spawn(move || {
                let outcome = self.host.act(
                    self.config.eject_method,
                    json!({ "mount": &mount }),
                    self.config.eject_within,
                );
                let mut model = self.model();
                model.busy = false;
                let for_this = model
                    .card
                    .as_ref()
                    .is_some_and(|card| card.image.mount == mount);
                match outcome {
                    Ok(()) => {
                        model.dismissed.insert(mount.clone());
                        if for_this {
                            model.card = None;
                        }
                    }
                    Err(problem) => {
                        if let Some(card) =
                            model.card.as_mut().filter(|card| card.image.mount == mount)
                        {
                            card.problem = Some(problem);
                        }
                    }
                }
                drop(model);
                self.host.changed();
            });
        if spawned.is_err() {
            self.model().busy = false;
            self.host.changed();
        }
    }
}

#[cfg(test)]
mod choice_tests {
    use super::{ImageChoice, InstallerCard};
    use crate::eject_windows::InstallerImage;

    #[test]
    fn a_running_eject_offers_no_answer() {
        let card = InstallerCard {
            image: InstallerImage {
                mount: "E:\\".into(),
                installer: "setup.exe".into(),
            },
            problem: None,
        };
        assert_eq!(card.choices(true), &[] as &[ImageChoice]);
        assert_eq!(
            card.choices(false),
            &[ImageChoice::Eject, ImageChoice::Dismiss]
        );
    }
}
