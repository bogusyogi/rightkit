//! What a webview the shell builds answers when a page asks for a device.
//!
//! wry grants a capture request on macOS when a webview has no handler, so a page got the camera and
//! the microphone with no question from the app. In an app window camera, microphone and display
//! capture are refused unless the host allowed that one with [`crate::ShellBuilder::allow_capture`],
//! and then only the app's own pages get it. A content window holds remote pages: it is refused every
//! device permission.
//!
//! A window declared in `tauri.conf.json` is built by Tauri, not by the shell, and keeps wry's answer.

use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::Url;

/// An app window's answer. `own_page`: the page asking is the app's own.
pub(crate) fn app_window(
    kind: PermissionKind,
    own_page: bool,
    allowed: &[PermissionKind],
) -> PermissionResponse {
    match kind {
        PermissionKind::Camera | PermissionKind::Microphone | PermissionKind::DisplayCapture => {
            if own_page && allowed.contains(&kind) {
                // Not `Default`: WebKit would ask over the system's own question.
                PermissionResponse::Allow
            } else {
                PermissionResponse::Deny
            }
        }
        _ => PermissionResponse::Default,
    }
}

/// A content window's answer. Media keys, autoplay and pointer lock stay with the platform, so
/// protected video plays.
pub(crate) fn content_window(kind: PermissionKind) -> PermissionResponse {
    match kind {
        PermissionKind::MediaKeySystemAccess
        | PermissionKind::Autoplay
        | PermissionKind::PointerLock
        | PermissionKind::Other => PermissionResponse::Default,
        _ => PermissionResponse::Deny,
    }
}

/// Whether `url` is a page of the app: its own protocol, or in a dev build its dev server.
pub(crate) fn is_app_page(url: &Url, dev_url: Option<&Url>) -> bool {
    let own_protocol = match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        // Windows and Android serve the app's protocol under this host.
        "http" | "https" if cfg!(any(windows, target_os = "android")) => {
            url.host_str() == Some("tauri.localhost")
        }
        _ => false,
    };
    own_protocol || dev_url.is_some_and(|dev| dev.origin() == url.origin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_needs_the_hosts_word_and_the_apps_own_page() {
        let allowed = [PermissionKind::Microphone];
        let answer = |kind, own| app_window(kind, own, &allowed);
        assert_eq!(
            answer(PermissionKind::Microphone, true),
            PermissionResponse::Allow
        );
        assert_eq!(
            answer(PermissionKind::Microphone, false),
            PermissionResponse::Deny
        );
        assert_eq!(
            answer(PermissionKind::Camera, true),
            PermissionResponse::Deny
        );
        assert_eq!(
            answer(PermissionKind::DisplayCapture, true),
            PermissionResponse::Deny
        );
        assert_eq!(
            answer(PermissionKind::Autoplay, false),
            PermissionResponse::Default
        );
    }

    #[test]
    fn a_content_window_is_refused_devices_and_keeps_protected_video() {
        for kind in [
            PermissionKind::Camera,
            PermissionKind::Microphone,
            PermissionKind::Geolocation,
            PermissionKind::ClipboardRead,
        ] {
            assert_eq!(content_window(kind), PermissionResponse::Deny, "{kind:?}");
        }
        assert_eq!(
            content_window(PermissionKind::MediaKeySystemAccess),
            PermissionResponse::Default
        );
    }

    #[test]
    fn only_the_apps_own_pages_are_its_own() {
        let url = |text: &str| Url::parse(text).unwrap();
        let dev = url("http://localhost:1420/");
        assert!(is_app_page(&url("tauri://localhost/index.html"), None));
        assert!(is_app_page(&url("http://localhost:1420/a"), Some(&dev)));
        assert!(!is_app_page(&url("http://localhost:1420/a"), None));
        assert!(!is_app_page(&url("https://content.example/"), Some(&dev)));
        assert!(!is_app_page(&url("tauri://evil.example/"), None));
    }
}
