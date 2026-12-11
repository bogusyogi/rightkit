//! Shared build identity (Orthic-Labs/rightkit#503).
//!
//! In the app: `static BUILD: ... = rightkit_identity::build_identity!();` after a `build.rs` that
//! calls [`build_script::emit`] (or sets the same variables another way). Unset variables become
//! `unknown`.
//!
//! The commit, the dirty flag and the build time are never compiled in: they would make every
//! commit a different build. The compile-time values are the profile and the channel; the rest come
//! from [`BuildIdentity::with_runtime_override`] when the running app supplies them.

use serde::{Deserialize, Serialize};

pub const ENV_GIT_REV: &str = "RIGHTKIT_GIT_REV";
pub const ENV_GIT_DIRTY: &str = "RIGHTKIT_GIT_DIRTY";
pub const ENV_PROFILE: &str = "RIGHTKIT_BUILD_PROFILE";
pub const ENV_CHANNEL: &str = "RIGHTKIT_CHANNEL";
pub const ENV_UTC: &str = "RIGHTKIT_BUILD_UTC";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildIdentity {
    pub version: String,
    pub git_rev: String,
    pub dirty: bool,
    pub profile: String,
    pub channel: String,
    /// `YYYY-MM-DDTHH:MM:SSZ`, or `unknown`.
    pub built_utc: String,
}

impl BuildIdentity {
    /// Build from compile-time `option_env!` values (use [`build_identity!`](crate::build_identity)).
    pub fn from_compile_time(
        git_rev: Option<&str>,
        dirty: Option<&str>,
        profile: Option<&str>,
        channel: Option<&str>,
        built_utc: Option<&str>,
        version: &str,
    ) -> Self {
        let fallback_profile = "release";
        BuildIdentity {
            version: version.to_string(),
            git_rev: git_rev.unwrap_or("unknown").to_string(),
            dirty: parse_bool(dirty),
            profile: profile.unwrap_or(fallback_profile).to_string(),
            channel: channel.unwrap_or("unknown").to_string(),
            built_utc: built_utc.unwrap_or("unknown").to_string(),
        }
    }

    /// Apply a run-time override. `get` looks up the same variable names as the compile-time
    /// path (for example `std::env::var(k).ok()`); a present value wins.
    pub fn with_runtime_override(mut self, get: impl Fn(&str) -> Option<String>) -> Self {
        if let Some(v) = get(ENV_GIT_REV) {
            self.git_rev = v;
        }
        if let Some(v) = get(ENV_GIT_DIRTY) {
            self.dirty = parse_bool(Some(&v));
        }
        if let Some(v) = get(ENV_PROFILE) {
            self.profile = v;
        }
        if let Some(v) = get(ENV_CHANNEL) {
            self.channel = v;
        }
        if let Some(v) = get(ENV_UTC) {
            self.built_utc = v;
        }
        self
    }

    /// `1.2.3+abc1234-dirty (release, beta, 2026-10-18T09:00:00Z)`.
    pub fn display(&self) -> String {
        let short: String = self.git_rev.chars().take(7).collect();
        format!(
            "{}+{}{} ({}, {}, {})",
            self.version,
            short,
            if self.dirty { "-dirty" } else { "" },
            self.profile,
            self.channel,
            self.built_utc
        )
    }
}

fn parse_bool(v: Option<&str>) -> bool {
    matches!(
        v.map(str::trim),
        Some("1") | Some("true") | Some("yes") | Some("dirty")
    )
}

/// Expands in the calling crate, so `env!("CARGO_PKG_VERSION")` is the app's version.
#[macro_export]
macro_rules! build_identity {
    () => {
        $crate::BuildIdentity::from_compile_time(
            None,
            None,
            option_env!("RIGHTKIT_BUILD_PROFILE"),
            option_env!("RIGHTKIT_CHANNEL"),
            None,
            env!("CARGO_PKG_VERSION"),
        )
    };
}

/// Format Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn utc_stamp(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let rem = unix % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// For a `build.rs`: prints `cargo:rustc-env` lines for the build profile and the channel. A
/// variable already set in the environment wins over the value computed here. It runs no `git` and
/// reads no clock: the commit, the dirty flag and the build time are not compile-time inputs, so
/// one source tree is one build; supply them at run time through
/// [`BuildIdentity::with_runtime_override`].
pub mod build_script {
    use super::*;

    pub fn emit() {
        let profile = std::env::var(ENV_PROFILE)
            .ok()
            .or_else(|| std::env::var("PROFILE").ok())
            .unwrap_or_else(|| "unknown".into());
        let channel = std::env::var(ENV_CHANNEL).unwrap_or_else(|_| "dev".into());
        println!("cargo:rustc-env={ENV_PROFILE}={profile}");
        println!("cargo:rustc-env={ENV_CHANNEL}={channel}");
        for v in [ENV_PROFILE, ENV_CHANNEL] {
            println!("cargo:rerun-if-env-changed={v}");
        }
    }
}
