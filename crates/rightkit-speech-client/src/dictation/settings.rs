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
