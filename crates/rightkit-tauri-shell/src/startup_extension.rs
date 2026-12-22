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
    PRESENTATION.get_or_init(|| extension.presentation());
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
