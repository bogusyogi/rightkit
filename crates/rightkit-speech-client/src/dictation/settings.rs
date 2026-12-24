use super::{VoiceCode, VoiceFailure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsTarget {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

pub const MACOS_MIC_PRIVACY: SettingsTarget = SettingsTarget {
    program: "open",
    args: &["x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"],
};

pub const WINDOWS_MIC_PRIVACY: SettingsTarget = SettingsTarget {
    program: "explorer.exe",
    args: &["ms-settings:privacy-microphone"],
};

pub const fn mic_privacy_target() -> Option<SettingsTarget> {
    if cfg!(target_os = "macos") {
        Some(MACOS_MIC_PRIVACY)
    } else if cfg!(target_os = "windows") {
        Some(WINDOWS_MIC_PRIVACY)
    } else {
        None
    }
}

/// Open the microphone privacy page through the host's `launch`.
///
/// # Errors
///
/// `Unsupported` when this system has no such page or `launch` could not start it.
pub fn open_mic_privacy<E>(
    launch: impl FnOnce(&'static str, &'static [&'static str]) -> Result<(), E>,
) -> Result<(), VoiceFailure> {
    let target = mic_privacy_target().ok_or_else(|| VoiceFailure::from(VoiceCode::Unsupported))?;
    launch(target.program, target.args).map_err(|_| VoiceCode::Unsupported.into())
}
