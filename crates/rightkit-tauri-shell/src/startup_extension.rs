//! The seam a second binary (a QA or developer entry point) uses to add to an app's startup: extra
//! builder wiring and, optionally, how its windows are presented.

/// The builder an app's `run` hands to its extension.
pub type Builder = tauri::Builder<tauri::Wry>;

pub use rightkit_tauri_window::presentation::{hidden, presentation, Presentation};

pub trait StartupExtension {
    fn attach(&self, builder: Builder) -> Builder;

    fn presentation(&self) -> Option<Presentation> {
        None
    }
}

/// Record the extension's presentation. The first call wins for the life of the process.
pub fn set_presentation(extension: &dyn StartupExtension) {
    try_set_presentation(extension);
}

/// [`set_presentation`], saying whether this call was the first. A `run` that must start the app
/// only once returns when this is `false`.
pub fn try_set_presentation(extension: &dyn StartupExtension) -> bool {
    rightkit_tauri_window::presentation::try_set(|| extension.presentation())
}

/// [`try_set_presentation`] for an app's `start`: when the first presentation is hidden (a test
/// session), the shell's reveals are also held back from the owner
/// ([`crate::lifecycle::set_owner_reveal`]). `false` when a presentation was already recorded.
///
/// A hidden session must not answer for the installed app: start no command service in it.
pub fn begin_session(extension: &dyn StartupExtension) -> bool {
    if !try_set_presentation(extension) {
        return false;
    }
    if hidden() {
        crate::lifecycle::set_owner_reveal(|| (true, true));
    }
    true
}

/// Call from the app's `setup`: a hidden session runs under the macOS Accessory policy (no Dock
/// icon, no menu bar). Nothing otherwise, and nothing on other platforms.
pub fn apply_hidden_session(app: &mut tauri::App<tauri::Wry>) {
    #[cfg(target_os = "macos")]
    if hidden() {
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// The extension of the shipped app: adds nothing.
pub struct NoExtension;

impl StartupExtension for NoExtension {
    fn attach(&self, builder: Builder) -> Builder {
        builder
    }
}

/// How the windows are presented: the extension's presentation, else what an owner session asks.
/// `owner_hidden` is read only without an extension presentation: `None` without an owner session,
/// else whether that session is hidden. An owner session may always capture the pill.
pub fn effective_presentation(owner_hidden: impl FnOnce() -> Option<bool>) -> Presentation {
    resolve_presentation(presentation(), owner_hidden)
}

fn resolve_presentation(
    recorded: Option<Presentation>,
    owner_hidden: impl FnOnce() -> Option<bool>,
) -> Presentation {
    recorded.unwrap_or_else(|| {
        let owner = owner_hidden();
        Presentation {
            hidden: owner.unwrap_or(false),
            pill_capturable: owner.is_some(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(hidden: bool, pill_capturable: bool) -> Presentation {
        Presentation {
            hidden,
            pill_capturable,
        }
    }

    #[test]
    fn a_recorded_presentation_wins_over_the_owner_session() {
        let recorded = shown(false, true);
        assert_eq!(
            resolve_presentation(Some(recorded), || panic!("not read")),
            recorded
        );
    }

    #[test]
    fn without_one_the_owner_session_decides() {
        assert_eq!(resolve_presentation(None, || None), shown(false, false));
        assert_eq!(
            resolve_presentation(None, || Some(false)),
            shown(false, true)
        );
        assert_eq!(resolve_presentation(None, || Some(true)), shown(true, true));
    }
}

#[cfg(test)]
mod presentation_once_tests {
    use super::*;

    struct Hidden(bool);

    impl StartupExtension for Hidden {
        fn attach(&self, builder: Builder) -> Builder {
            builder
        }
        fn presentation(&self) -> Option<Presentation> {
            Some(Presentation {
                hidden: self.0,
                pill_capturable: false,
            })
        }
    }

    // One test: the presentation is process-global and set once.
    #[test]
    fn the_first_presentation_wins_and_decides_hidden() {
        assert!(!hidden());
        assert!(try_set_presentation(&Hidden(true)));
        assert!(hidden());
        assert!(!try_set_presentation(&Hidden(false)));
        set_presentation(&NoExtension);
        assert!(hidden());
    }
    #[test]
    fn the_shipped_entry_sets_no_presentation() {
        assert_eq!(NoExtension.presentation(), None);
    }
}
