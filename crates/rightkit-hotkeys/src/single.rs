//! One global shortcut kept in step with what a host wants, with the person's answer about
//! another program that uses it.

use crate::{parse_chord, Chord};

/// The registration calls [`SingleHotkey`] makes.
pub trait SingleRegistrar {
    fn register_one(&mut self, chord: &Chord) -> Result<(), String>;
    /// Releases `chord`; the registrar reports its own failure.
    fn release_one(&mut self, chord: &Chord);
}

/// Why the shortcut is not working, if it is not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SingleStatus {
    #[default]
    Clear,
    /// The person left the shortcut to the other program.
    KeptByOther,
    InUse,
}

/// What one [`SingleHotkey::sync`] left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SingleSync {
    /// Nothing differs from the last look.
    Unchanged,
    /// No shortcut is wanted.
    Off,
    /// The wanted text names no chord.
    Unreadable,
    Kept,
    Held,
    /// The system refused it; `chord` is what was asked for.
    Refused {
        chord: String,
        why: String,
    },
}

#[derive(Debug, Default)]
pub struct SingleHotkey {
    held: Option<Chord>,
    text: String,
    answer: Option<bool>,
    status: SingleStatus,
}

impl SingleHotkey {
    pub fn status(&self) -> SingleStatus {
        self.status
    }

    /// Makes the registration match `want`, the host's stored spelling; `chord_text` turns it
    /// into this crate's. `answer` is the person's answer about a clash: `Some(false)` leaves
    /// the shortcut to the other program.
    pub fn sync(
        &mut self,
        registrar: &mut impl SingleRegistrar,
        want: Option<&str>,
        chord_text: impl FnOnce(&str) -> Option<String>,
        answer: Option<bool>,
    ) -> SingleSync {
        let wanted = want.unwrap_or_default();
        if wanted == self.text
            && self.answer == answer
            && (want.is_none() || self.held.is_some() || self.status != SingleStatus::Clear)
        {
            return SingleSync::Unchanged;
        }
        if let Some(old) = self.held.take() {
            registrar.release_one(&old);
        }
        self.text = wanted.to_string();
        let Some(text) = want else {
            self.status = SingleStatus::Clear;
            return SingleSync::Off;
        };
        let Some(spelt) = chord_text(text) else {
            self.status = SingleStatus::Clear;
            return SingleSync::Unreadable;
        };
        self.answer = answer;
        if answer == Some(false) {
            self.status = SingleStatus::KeptByOther;
            return SingleSync::Kept;
        }
        let outcome = parse_chord(&spelt)
            .map_err(|error| error.to_string())
            .and_then(|chord| registrar.register_one(&chord).map(|()| chord));
        match outcome {
            Ok(chord) => {
                self.held = Some(chord);
                self.status = SingleStatus::Clear;
                SingleSync::Held
            }
            Err(why) => {
                self.status = SingleStatus::InUse;
                SingleSync::Refused { chord: spelt, why }
            }
        }
    }
}

/// [`SingleRegistrar`] over this crate's own hotkey thread, started at the first
/// registration. `pressed` runs on that thread.
#[cfg(windows)]
pub struct GlobalSingle {
    keys: Option<crate::windows::GlobalHotkeys>,
    pressed: fn(),
    release_failed: fn(&str),
}

#[cfg(windows)]
impl GlobalSingle {
    pub const fn new(pressed: fn(), release_failed: fn(&str)) -> Self {
        Self {
            keys: None,
            pressed,
            release_failed,
        }
    }
}

#[cfg(windows)]
impl SingleRegistrar for GlobalSingle {
    fn register_one(&mut self, chord: &Chord) -> Result<(), String> {
        if self.keys.is_none() {
            let pressed = self.pressed;
            self.keys = crate::windows::GlobalHotkeys::new(move |_| pressed()).ok();
        }
        match &self.keys {
            Some(keys) => keys
                .register(chord)
                .map(|_| ())
                .map_err(|error| error.message()),
            None => Err("no hot key loop".to_string()),
        }
    }

    fn release_one(&mut self, chord: &Chord) {
        if let Some(keys) = &self.keys {
            if let Err(error) = keys.unregister(chord) {
                (self.release_failed)(&format!("{error:?}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        taken: bool,
        registered: usize,
        released: usize,
    }

    impl SingleRegistrar for Fake {
        fn register_one(&mut self, _: &Chord) -> Result<(), String> {
            self.registered += 1;
            if self.taken {
                Err("taken".into())
            } else {
                Ok(())
            }
        }
        fn release_one(&mut self, _: &Chord) {
            self.released += 1;
        }
    }

    fn spelt(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[test]
    fn it_registers_once_and_releases_when_no_longer_wanted() {
        let (mut one, mut fake) = (SingleHotkey::default(), Fake::default());
        let want = Some("Ctrl+Space");
        assert_eq!(one.sync(&mut fake, want, spelt, None), SingleSync::Held);
        assert_eq!(
            one.sync(&mut fake, want, spelt, None),
            SingleSync::Unchanged
        );
        assert_eq!(one.sync(&mut fake, None, spelt, None), SingleSync::Off);
        assert_eq!((fake.registered, fake.released), (1, 1));
    }

    #[test]
    fn a_refusal_waits_for_a_change_and_a_kept_shortcut_is_not_asked_for() {
        let (mut one, mut fake) = (SingleHotkey::default(), Fake::default());
        fake.taken = true;
        let want = Some("Ctrl+Space");
        assert!(matches!(
            one.sync(&mut fake, want, spelt, None),
            SingleSync::Refused { .. }
        ));
        assert_eq!(
            one.sync(&mut fake, want, spelt, None),
            SingleSync::Unchanged
        );
        assert_eq!(
            one.sync(&mut fake, want, spelt, Some(false)),
            SingleSync::Kept
        );
        assert_eq!(one.status(), SingleStatus::KeptByOther);
        assert_eq!(fake.registered, 1);
    }
}
