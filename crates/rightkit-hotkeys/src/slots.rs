//! A fixed list of global shortcuts kept in step with what the host wants: what changed is
//! released, what is missing is registered, and a press is traced back to its place in the list.

use crate::Chord;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The registration calls [`ChordSlots`] makes.
pub trait SlotRegistrar {
    /// Registers `chord` and returns the id its presses arrive with.
    fn register_slot(&self, chord: &Chord) -> Result<i32, String>;
    fn unregister_slot(&self, chord: &Chord) -> Result<(), String>;
}

#[cfg(windows)]
impl SlotRegistrar for crate::windows::GlobalHotkeys {
    fn register_slot(&self, chord: &Chord) -> Result<i32, String> {
        self.register_repeating(chord)
            .map_err(|error| error.message())
    }

    fn unregister_slot(&self, chord: &Chord) -> Result<(), String> {
        self.unregister(chord)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// What one [`ChordSlots::sync`] left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotReport {
    /// How many slots hold a registered chord.
    pub held: usize,
    /// The wanted slots that hold nothing, in slot order.
    pub refused: Vec<usize>,
}

/// Ids are kept apart from the chords: a press arrives on the hotkey thread while a
/// registration from another thread waits on it.
#[derive(Debug, Default)]
pub struct ChordSlots {
    held: Mutex<Vec<Option<Chord>>>,
    ids: Mutex<Vec<Option<i32>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ChordSlots {
    pub const fn new() -> Self {
        Self {
            held: Mutex::new(Vec::new()),
            ids: Mutex::new(Vec::new()),
        }
    }

    /// The slot whose registration has `id`.
    pub fn slot_of(&self, id: i32) -> Option<usize> {
        lock(&self.ids).iter().position(|held| *held == Some(id))
    }

    fn set_id(&self, slot: usize, id: Option<i32>) {
        if let Some(entry) = lock(&self.ids).get_mut(slot) {
            *entry = id;
        }
    }

    /// Makes the registrations match `wanted`. `allow` may hold a slot back before it is
    /// registered; `failed` hears a refused registration and `stuck` a failed release.
    pub fn sync(
        &self,
        registrar: &(impl SlotRegistrar + ?Sized),
        wanted: &[Option<Chord>],
        mut allow: impl FnMut(usize) -> bool,
        mut failed: impl FnMut(usize, &Chord),
        mut stuck: impl FnMut(&str),
    ) -> SlotReport {
        let mut held = lock(&self.held);
        let slots = held.len().max(wanted.len());
        held.resize(slots, None);
        {
            let mut ids = lock(&self.ids);
            let slots = ids.len().max(slots);
            ids.resize(slots, None);
        }
        for (slot, entry) in held.iter_mut().enumerate() {
            let want = wanted.get(slot).and_then(Option::as_ref);
            if let Some(old) = entry.take_if(|old| Some(&*old) != want) {
                if let Err(error) = registrar.unregister_slot(&old) {
                    stuck(&error);
                }
                self.set_id(slot, None);
            }
        }
        let mut refused = Vec::new();
        for (slot, want) in wanted.iter().enumerate() {
            let Some(chord) = want else {
                continue;
            };
            if held[slot].is_some() {
                continue;
            }
            if !allow(slot) {
                refused.push(slot);
                continue;
            }
            match registrar.register_slot(chord) {
                Ok(id) => {
                    self.set_id(slot, Some(id));
                    held[slot] = Some(chord.clone());
                }
                Err(_) => {
                    failed(slot, chord);
                    refused.push(slot);
                }
            }
        }
        SlotReport {
            held: held.iter().flatten().count(),
            refused,
        }
    }
}
