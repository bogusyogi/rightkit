//! The channel decides whether a build may upgrade data, so its rules are pinned here.

use super::*;

fn raw(requested: &str, overrides: &str, dirty: &str) -> BuildInfo {
    from_raw(RawBuild {
        version: "0.1.0",
        requested,
        overrides,
        commit: "0123456789abcdef0123456789abcdef01234567",
        short: "0123456",
        dirty,
        time: "2026-10-12T08:30:00Z",
        profile: "dev",
    })
}

#[test]
fn channel_is_release_only_when_requested_and_without_overrides() {
    assert_eq!(decide_channel("release", false), Channel::Release);
    assert_eq!(decide_channel("release", true), Channel::Dev);
    assert_eq!(decide_channel("dev", false), Channel::Dev);
    assert_eq!(decide_channel("", false), Channel::Dev);
    assert_eq!(decide_channel("Release!", false), Channel::Dev);
}

#[test]
fn fields_parse_and_render() {
    let info = raw("release", "0", "0");
    assert_eq!(info.channel, Channel::Release);
    assert_eq!(info.dirty, Some(false));
    assert!(!info.overrides);
    let line = info.log_line();
    assert!(line.starts_with("build version=0.1.0 channel=release commit=0123456789abcdef"));
    assert!(line.contains("profile=dev"));

    let dirty = raw("release", "1", "1");
    assert_eq!(dirty.channel, Channel::Dev);
    assert_eq!(dirty.dirty, Some(true));
    assert!(dirty.log_line().contains("dirty=yes"));
    assert_eq!(raw("dev", "0", "unknown").dirty, None);
}

#[test]
fn serializes_for_the_ui() {
    let json = serde_json::to_value(raw("release", "0", "0")).unwrap();
    assert_eq!(json["channel"], "release");
    assert_eq!(json["commit_short"], "0123456");
    assert_eq!(json["version"], "0.1.0");
    for key in ["commit", "dirty", "build_time", "profile", "overrides"] {
        assert!(json.get(key).is_some(), "{key}");
    }
}
