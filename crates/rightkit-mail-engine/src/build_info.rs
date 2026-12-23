//! Build identity: which build is this, and may it upgrade data?
//!
//! The host app's build script records the facts and the app reads them with `env!` in its own
//! crate, then hands them to [`from_raw`]; `MailHostConfig::build` returns the result.
//!
//! CHANNEL: `release` only when the app's build requested it and carried no path override.
//! Every other build is `dev`.

use serde::Serialize;

/// What a build is allowed to do to existing user data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Dev,
    Release,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Dev => "dev",
            Channel::Release => "release",
        }
    }
}

/// Fold the build-script request and the override flag into the channel. A
/// build carrying overrides is never a release.
pub fn decide_channel(requested: &str, overrides: bool) -> Channel {
    if requested.trim() == "release" && !overrides {
        Channel::Release
    } else {
        Channel::Dev
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: String,
    pub channel: Channel,
    pub commit: String,
    pub commit_short: String,
    /// `None` when git could not tell at build time.
    pub dirty: Option<bool>,
    pub build_time: String,
    pub profile: String,
    /// Built with RightKit path overrides in `Cargo.toml`.
    pub overrides: bool,
}

/// The build-script values as text.
pub struct RawBuild<'a> {
    pub version: &'a str,
    pub requested: &'a str,
    pub overrides: &'a str,
    pub commit: &'a str,
    pub short: &'a str,
    pub dirty: &'a str,
    pub time: &'a str,
    pub profile: &'a str,
}

/// Parse the raw build-script values. A plain function, so the channel logic has no build-time input.
pub fn from_raw(raw: RawBuild<'_>) -> BuildInfo {
    let RawBuild {
        version,
        requested,
        overrides,
        commit,
        short,
        dirty,
        time,
        profile,
    } = raw;
    let overrides = overrides == "1";
    BuildInfo {
        version: version.to_string(),
        channel: decide_channel(requested, overrides),
        commit: commit.to_string(),
        commit_short: short.to_string(),
        dirty: match dirty {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        },
        build_time: time.to_string(),
        profile: profile.to_string(),
        overrides,
    }
}

impl BuildInfo {
    /// Full line for the first line of startup.log.
    pub fn log_line(&self) -> String {
        format!(
            "build version={} channel={} commit={} dirty={} time={} profile={} overrides={}",
            self.version,
            self.channel.as_str(),
            self.commit,
            match self.dirty {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            },
            self.build_time,
            self.profile,
            self.overrides
        )
    }
}

#[cfg(test)]
mod tests;
