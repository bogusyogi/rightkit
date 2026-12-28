//! The verdict of a computer with no screen to ask on. It takes without asking only from the
//! owner's own computers, and only what fits its folder, its disk and its hourly limit.

use crate::TrustState;

/// Why a computer without a screen did not take something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadlessKind {
    NoScreen,
    NoInbox,
    NoSpace,
    QuotaFull,
}

impl HeadlessKind {
    pub fn code(self) -> &'static str {
        match self {
            HeadlessKind::NoScreen => "no_screen",
            HeadlessKind::NoInbox => "no_inbox",
            HeadlessKind::NoSpace => "no_space",
            HeadlessKind::QuotaFull => "quota_full",
        }
    }
}

pub type HeadlessEnd = (HeadlessKind, &'static str);

/// What the host answers about this computer. Each is asked only when the verdict needs it.
pub trait HeadlessHost {
    /// The answer of the usual rule, for a peer whose trust is not Ask.
    fn decide(&self) -> Option<bool>;
    /// A folder for received files is required here and is missing.
    fn inbox_missing(&self) -> bool;
    fn own_computer(&self) -> bool;
    fn disk_ok(&self) -> bool;
    /// Count this item against the hourly limit, or say why not.
    fn quota_take(&self) -> Result<(), &'static str>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeadlessAnswer {
    pub answer: Option<bool>,
    /// Taken without anyone being asked.
    pub auto: bool,
}

/// `tagged`: the announce carries the host's tag, which is never taken from an Ask peer here.
pub fn decide(
    trust: TrustState,
    is_message: bool,
    tagged: bool,
    host: &dyn HeadlessHost,
) -> Result<HeadlessAnswer, HeadlessEnd> {
    if trust != TrustState::Ask {
        let answer = host.decide();
        if answer == Some(true) && !is_message && host.inbox_missing() {
            return Err((HeadlessKind::NoInbox, "headless_inbox_missing"));
        }
        return Ok(HeadlessAnswer {
            answer,
            auto: false,
        });
    }
    if tagged {
        return Err((HeadlessKind::NoScreen, "headless_agent_not_auto"));
    }
    if !host.own_computer() {
        return Err((HeadlessKind::NoScreen, "headless_not_own_computer"));
    }
    if host.inbox_missing() {
        return Err((HeadlessKind::NoInbox, "headless_inbox_missing"));
    }
    if !is_message && !host.disk_ok() {
        return Err((HeadlessKind::NoSpace, "headless_disk_reserve"));
    }
    host.quota_take()
        .map_err(|reason| (HeadlessKind::QuotaFull, reason))?;
    Ok(HeadlessAnswer {
        answer: Some(true),
        auto: true,
    })
}

/// Whether `dir` is the shared inbox it claims to be: a real folder of this process's user and of
/// `group`, set-group-id, usable by the owner, readable by the group and closed to others.
#[cfg(unix)]
pub fn shared_inbox_sound(dir: &std::path::Path, owner: u32, group: Option<u32>) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    let mode = meta.mode() & 0o7777;
    meta.is_dir()
        && !meta.file_type().is_symlink()
        && meta.uid() == owner
        && Some(meta.gid()) == group
        && mode & 0o2000 != 0
        && mode & 0o700 == 0o700
        && mode & 0o050 == 0o050
        && mode & 0o020 == 0
        && mode & 0o007 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Host {
        own: bool,
        missing: bool,
        disk: bool,
        quota: bool,
    }

    impl HeadlessHost for Host {
        fn decide(&self) -> Option<bool> {
            Some(true)
        }
        fn inbox_missing(&self) -> bool {
            self.missing
        }
        fn own_computer(&self) -> bool {
            self.own
        }
        fn disk_ok(&self) -> bool {
            self.disk
        }
        fn quota_take(&self) -> Result<(), &'static str> {
            if self.quota { Ok(()) } else { Err("full") }
        }
    }

    fn reason(host: Host, is_message: bool, tagged: bool) -> Result<bool, &'static str> {
        decide(TrustState::Ask, is_message, tagged, &host)
            .map(|a| a.auto)
            .map_err(|e| e.1)
    }

    #[test]
    fn only_an_own_computer_with_room_is_taken() {
        let good = || Host {
            own: true,
            missing: false,
            disk: true,
            quota: true,
        };
        assert_eq!(reason(good(), false, false), Ok(true));
        assert_eq!(reason(good(), false, true), Err("headless_agent_not_auto"));
        assert_eq!(
            reason(
                Host {
                    own: false,
                    ..good()
                },
                false,
                false
            ),
            Err("headless_not_own_computer")
        );
        assert_eq!(
            reason(
                Host {
                    missing: true,
                    ..good()
                },
                true,
                false
            ),
            Err("headless_inbox_missing")
        );
        assert_eq!(
            reason(
                Host {
                    disk: false,
                    ..good()
                },
                false,
                false
            ),
            Err("headless_disk_reserve")
        );
        assert_eq!(
            reason(
                Host {
                    disk: false,
                    ..good()
                },
                true,
                false
            ),
            Ok(true)
        );
        assert_eq!(
            reason(
                Host {
                    quota: false,
                    ..good()
                },
                false,
                false
            ),
            Err("full")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_shared_inbox_open_to_others_or_writable_by_the_group_is_refused() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("rk-send-shared-{}", std::process::id()));
        let inbox = dir.join("inbox");
        std::fs::create_dir_all(&inbox).expect("inbox");
        let meta = std::fs::metadata(&inbox).expect("meta");
        let (owner, group) = (meta.uid(), Some(meta.gid()));
        let sound = |mode: u32| {
            std::fs::set_permissions(&inbox, std::fs::Permissions::from_mode(mode)).expect("mode");
            shared_inbox_sound(&inbox, owner, group)
        };
        assert!(sound(0o2750));
        for mode in [0o750, 0o2770, 0o2755, 0o2700] {
            assert!(!sound(mode), "{mode:o}");
        }
        assert!(sound(0o2750));
        assert!(!shared_inbox_sound(&inbox, owner.wrapping_add(1), group));
        assert!(!shared_inbox_sound(&inbox, owner, None));
        let link = dir.join("link");
        std::os::unix::fs::symlink(&inbox, &link).expect("link");
        assert!(!shared_inbox_sound(&link, owner, group));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
