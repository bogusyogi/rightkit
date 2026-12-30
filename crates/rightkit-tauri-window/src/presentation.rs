/// How an extension wants the app's windows presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presentation {
    pub hidden: bool,
    pub pill_capturable: bool,
}

impl Presentation {
    /// The answer for [`crate::lifecycle::set_owner_reveal`]: a hidden session holds back both
    /// reveals.
    pub fn owner_reveal(self) -> (bool, bool) {
        (self.hidden, self.hidden)
    }
}

static PRESENTATION: std::sync::OnceLock<Option<Presentation>> = std::sync::OnceLock::new();

/// Record the first presentation, evaluating the host only once.
pub fn try_set(make: impl FnOnce() -> Option<Presentation>) -> bool {
    let mut first = false;
    PRESENTATION.get_or_init(|| {
        first = true;
        make()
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
