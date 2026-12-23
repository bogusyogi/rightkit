//! What a sender does about a peer that runs an older build: what its hello said, and whether a
//! batch may be sent to it at all.

/// The peer takes a file list before the announce.
pub const CAP_SEND_MANIFEST: &str = "send-manifest";

/// What a peer's hello said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerHello {
    Known {
        build: String,
        caps: Vec<String>,
    },
    /// It is too old to say hello.
    Legacy,
    Unknown,
}

impl PeerHello {
    /// The build it named, if any.
    pub fn build(&self) -> Option<&str> {
        match self {
            PeerHello::Known { build, .. } if !build.is_empty() => Some(build),
            _ => None,
        }
    }
}

/// Why nothing is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate<'a> {
    /// It takes no file list; `build` is `None` for a peer too old to say hello.
    Older { build: Option<&'a str> },
    /// A batch that needs `extra`, to a peer that says it lacks it.
    ExtraUnsupported,
    /// A batch that needs `extra`, to a peer not heard from yet.
    ExtraUnknown,
}

/// `extra` is a capability this batch needs beyond the file list. A peer too old for the list is
/// refused as older whatever else the batch needs.
pub fn gate<'a>(hello: &'a PeerHello, extra: Option<&str>) -> Option<Gate<'a>> {
    match hello {
        PeerHello::Legacy => return Some(Gate::Older { build: None }),
        PeerHello::Known { build, caps } if !caps.iter().any(|c| c == CAP_SEND_MANIFEST) => {
            return Some(Gate::Older {
                build: Some(build.as_str()),
            });
        }
        _ => {}
    }
    let extra = extra?;
    match hello {
        PeerHello::Known { caps, .. } if caps.iter().any(|c| c == extra) => None,
        PeerHello::Known { .. } => Some(Gate::ExtraUnsupported),
        _ => Some(Gate::ExtraUnknown),
    }
}
