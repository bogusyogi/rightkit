//! The seam a second binary (a QA or developer entry point) uses to add to an app's startup: extra
//! builder wiring and, optionally, how its windows are presented.

/// The builder an app's `run` hands to its extension.
pub type Builder = tauri::Builder<tauri::Wry>;

/// How an extension wants the app's windows presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presentation {
    pub hidden: bool,
    pub pill_capturable: bool,
}

pub trait StartupExtension {
    fn attach(&self, builder: Builder) -> Builder;

    fn presentation(&self) -> Option<Presentation> {
        None
    }
}

static PRESENTATION: std::sync::OnceLock<Option<Presentation>> = std::sync::OnceLock::new();

/// Record the extension's presentation. The first call wins for the life of the process.
pub fn set_presentation(extension: &dyn StartupExtension) {
    try_set_presentation(extension);
}

/// [`set_presentation`], saying whether this call was the first. A `run` that must start the app
/// only once returns when this is `false`.
pub fn try_set_presentation(extension: &dyn StartupExtension) -> bool {
    let mut first = false;
    PRESENTATION.get_or_init(|| {
        first = true;
        extension.presentation()
    });
    first
}

/// Whether the recorded presentation hides the windows: `false` before [`set_presentation`] or when
/// the extension has no presentation.
pub fn hidden() -> bool {
    presentation().is_some_and(|presentation| presentation.hidden)
}

/// The recorded presentation, `None` before [`set_presentation`] or when the extension has none.
pub fn presentation() -> Option<Presentation> {
    PRESENTATION.get().copied().flatten()
}

/// The extension of the shipped app: adds nothing.
pub struct NoExtension;

impl StartupExtension for NoExtension {
    fn attach(&self, builder: Builder) -> Builder {
        builder
    }
}

#[cfg(test)]
mod tests {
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
}
