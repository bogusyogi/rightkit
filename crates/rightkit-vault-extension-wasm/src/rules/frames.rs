//! Where a fill may go and whether the place is still the same. The background reads the browser's own report of a frame
//! into a [`FrameSnapshot`] and these rules decide. The extension only PROPOSES an origin; the engine and the native host
//! decide with the strict matcher. Everything here is stricter-or-equal, never looser than what the host would accept.

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::no_controls;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameSnapshot {
    pub tab_id: i64,
    pub frame_id: i64,
    pub parent_frame_id: i64,
    pub document_id: Option<String>,
    pub document_lifecycle: Option<String>,
    pub url: String,
    pub error_occurred: bool,
}

/// https only, no userinfo, no IP literal, a real host name. Anything else is refused here so the host never sees it.
pub fn propose_origin(url: &str) -> Result<String, &'static str> {
    let parsed = Url::parse(url).map_err(|_| "bad_url")?;
    if parsed.scheme() != "https" {
        return Err("insecure_page");
    }
    if !parsed.username().is_empty() || parsed.password().is_some_and(|p| !p.is_empty()) {
        return Err("userinfo");
    }
    match parsed.host() {
        Some(Host::Domain(name)) if !name.is_empty() => {}
        _ => return Err("ip_literal"),
    }
    let origin = parsed.origin();
    if !origin.is_tuple() {
        return Err("opaque_origin");
    }
    Ok(origin.ascii_serialization())
}

/// The host name of a URL that [`propose_origin`] accepts.
pub fn host_of(origin: &str) -> String {
    Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FillTarget {
    pub tab_id: i64,
    pub frame_id: i64,
    pub document_id: String,
    pub origin: String,
    pub top_origin: String,
    pub top_document_id: String,
}

/// The top frame, or a frame whose own origin AND every ancestor's origin equal the top origin exactly. `ancestors` are
/// the frames from the target's parent up to the top frame. A cross-origin frame anywhere in the chain, an inactive or
/// errored document, or a missing document id: refused. (The background passes frame 0 only.)
pub fn check_fill_frame(
    top: &FrameSnapshot,
    target: &FrameSnapshot,
    ancestors: &[FrameSnapshot],
) -> Result<FillTarget, &'static str> {
    if top.frame_id != 0 {
        return Err("no_top_frame");
    }
    let top_origin = propose_origin(&top.url)?;
    if target.frame_id == 0 && target.document_id != top.document_id {
        return Err("navigated");
    }
    let chain: &[FrameSnapshot] = if target.frame_id == 0 { &[] } else { ancestors };
    if target.frame_id != 0 {
        // Each ancestor must be the frame the previous one names as its parent, and the walk must end at the top frame.
        let mut child = target;
        for ancestor in chain {
            if child.frame_id == 0 || ancestor.frame_id != child.parent_frame_id {
                return Err("no_top_frame");
            }
            child = ancestor;
        }
        if child.frame_id != 0 || chain.iter().any(|f| f.tab_id != top.tab_id) {
            return Err("no_top_frame");
        }
    }
    for frame in [top, target].into_iter().chain(chain) {
        if frame.tab_id != top.tab_id {
            return Err("other_tab");
        }
        if frame.error_occurred {
            return Err("no_frame");
        }
        if frame.document_lifecycle.as_deref() != Some("active") {
            return Err("frame_not_active");
        }
        if frame.document_id.as_deref().is_none_or(str::is_empty) {
            return Err("no_document_id");
        }
        if propose_origin(&frame.url)? != top_origin {
            return Err("cross_origin_frame");
        }
    }
    Ok(FillTarget {
        tab_id: target.tab_id,
        frame_id: target.frame_id,
        document_id: target.document_id.clone().unwrap_or_default(),
        origin: top_origin.clone(),
        top_origin,
        top_document_id: top.document_id.clone().unwrap_or_default(),
    })
}

/// The frame-change defence: any difference at all between the two reports cancels the fill.
pub fn frame_changed(before: &FillTarget, after: &FillTarget) -> Option<&'static str> {
    if before.tab_id != after.tab_id {
        Some("other_tab")
    } else if before.frame_id != after.frame_id {
        Some("other_frame")
    } else if before.top_document_id != after.top_document_id
        || before.document_id != after.document_id
        || before.top_origin != after.top_origin
        || before.origin != after.origin
    {
        Some("navigated")
    } else {
        None
    }
}

/// The tab and its top frame must agree about where they are: a mismatch is a navigation in flight.
pub fn tab_agrees_with_top(status: Option<&str>, url: Option<&str>, top: &FrameSnapshot) -> bool {
    if status.is_some_and(|s| s != "complete") {
        return false;
    }
    let Some(url) = url else { return true };
    matches!((propose_origin(url), propose_origin(&top.url)), (Ok(a), Ok(b)) if a == b)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub username: String,
}

/// An UPDATE is proposed only when exactly one offered login for this site has that exact user name.
pub fn propose_update<'a>(username: &str, offered: &'a [Summary]) -> Option<&'a Summary> {
    if username.is_empty() {
        return None;
    }
    let mut same = offered.iter().filter(|item| item.username == username);
    match (same.next(), same.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

pub const MAX_PASSWORD_BYTES: usize = 1024;
pub const MAX_USERNAME_CHARS: usize = 256;

/// The limits the host enforces, applied before anything is stored.
pub fn valid_capture_fields(username: &str, password: &str) -> bool {
    !password.is_empty()
        && !password.contains('\0')
        && password.len() <= MAX_PASSWORD_BYTES
        && username.chars().count() <= MAX_USERNAME_CHARS
        && no_controls(username)
}
