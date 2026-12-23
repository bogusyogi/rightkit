//! Navigation and window-open policy: what a webview may load in place, what leaves for the
//! system browser, and what is refused.
//!
//! Merges host's `external_navigation` broker (an `https://open.<app>.invalid/?target=`
//! hop that the frontend uses to ask the host to open a link) with host's `popup_policy`
//! (web schemes leave the shell; only a size-shaped OAuth popup may become a child window).
//! The decision functions are pure so every platform shares one policy.

use serde::{Deserialize, Serialize};
use tauri::Url;

/// Schemes that may leave the shell for the system handler without a second consent step.
pub const EXTERNAL_SCHEMES: &[&str] = &["http", "https", "mailto"];

/// Schemes a webview loads in place (the app's own content and in-page documents).
const INTERNAL_SCHEMES: &[&str] = &["tauri", "asset", "ipc", "about", "blob", "data", "http-ipc"];

/// OAuth authorization origins allowed to open as an in-app popup (host list, plus the Atlassian
/// and Salesforce sign-in origins). An app adds its own through [`NavPolicy::popup_origins`] or
/// [`popup_origins_from_json`].
pub const OAUTH_POPUP_ORIGINS: &[&str] = &[
    "https://github.com",
    "https://accounts.google.com",
    "https://slack.com",
    "https://login.microsoftonline.com",
    "https://appleid.apple.com",
    "https://mcp.atlassian.com",
    "https://auth.atlassian.com",
    "https://login.salesforce.com",
    "https://test.salesforce.com",
];

/// Headers removed from an OAuth popup's response: a cross-origin opener policy severs `window.opener`,
/// which breaks the OAuth `postMessage` hand-back.
const COOP_HEADERS: &[&str] = &[
    "cross-origin-opener-policy",
    "cross-origin-opener-policy-report-only",
];

/// Remove the cross-origin opener policy headers (case-insensitively) from a response's header map.
/// `None` in, `None` out. For a webview response hook on an OAuth popup.
pub fn strip_coop_headers(
    headers: Option<&std::collections::BTreeMap<String, Vec<String>>>,
) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
    headers.map(|h| {
        h.iter()
            .filter(|(name, _)| !COOP_HEADERS.contains(&name.to_ascii_lowercase().as_str()))
            .map(|(name, values)| (name.clone(), values.clone()))
            .collect()
    })
}

/// Parse an app-settings `popup_allowed_origins` value (a JSON array of origin strings) into popup
/// origins. Invalid entries are ignored: anything that is not a bare `https://host[:port]` origin in
/// canonical form, or a non-array value, yields no entry. Duplicates are dropped.
pub fn popup_origins_from_json(raw: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else { continue };
        let Ok(url) = Url::parse(text) else { continue };
        if url.scheme() != "https" || origin_of(&url).as_deref() != Some(text) {
            continue;
        }
        if !out.iter().any(|o| o == text) {
            out.push(text.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum NavDecision {
    /// Load in the webview.
    Allow,
    /// Hand to the system handler (browser, mail client); the webview stays put.
    External { url: String },
    /// Refuse (unknown or dangerous scheme).
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum WindowOpenDecision {
    External {
        url: String,
    },
    /// An allow-listed popup (OAuth) that may become an in-app child window.
    Popup,
    /// A non-web scheme (for example `example-app:`) that needs the person's consent before the system
    /// handles it. The shell does not open it; an app with a consent surface may confirm it.
    ProtocolConsent {
        scheme: String,
    },
    Deny,
}

#[derive(Debug, Clone)]
pub struct NavPolicy {
    /// Extra hosts served in place, e.g. an app's own `https://app.example` surface.
    pub internal_hosts: Vec<String>,
    /// Allow `localhost` / loopback http(s) as internal. Off in every build: no Cargo feature turns it
    /// on. An app that must reach a local server sets it in its own code.
    pub allow_loopback: bool,
    /// host-style broker host. `https://<host>/?target=<url>` navigates nothing and asks the
    /// shell to open `target` externally (only when `target` has an external scheme).
    pub broker_host: Option<String>,
    /// Origins (scheme://host`[:port]`) allowed to open popup windows in-app.
    pub popup_origins: Vec<String>,
    /// Extra schemes the host serves as its own content, loaded in place like `tauri:` (a custom
    /// protocol registered by the app). Empty by default; add with [`NavPolicy::with_internal_scheme`].
    pub internal_schemes: Vec<String>,
    /// The app's pinned server origin (`scheme://host[:port]`). When set, a popup opens only from a
    /// page on this origin; any other opener's popup request leaves for the system browser. Set with
    /// [`NavPolicy::pinned_origin`].
    pub pinned_origin: Option<String>,
}

/// Schemes no host may mark internal: web and script schemes would let the webview load the world,
/// and `file:` the disk, in place.
const NEVER_INTERNAL: &[&str] = &[
    "http",
    "https",
    "mailto",
    "file",
    "javascript",
    "vbscript",
    "ftp",
    "ws",
    "wss",
];

/// `Ok(lowercased scheme)` when `scheme` can be treated as internal content.
pub fn validate_internal_scheme(scheme: &str) -> Result<String, String> {
    let lower = scheme.to_ascii_lowercase();
    let mut chars = lower.chars();
    let well_formed = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
    if !well_formed {
        return Err(format!("{scheme:?} is not a URL scheme"));
    }
    if NEVER_INTERNAL.contains(&lower.as_str()) {
        return Err(format!("{lower}: cannot be an internal scheme"));
    }
    Ok(lower)
}

impl Default for NavPolicy {
    fn default() -> Self {
        Self {
            internal_hosts: Vec::new(),
            allow_loopback: false,
            broker_host: None,
            popup_origins: OAUTH_POPUP_ORIGINS.iter().map(|s| s.to_string()).collect(),
            internal_schemes: Vec::new(),
            pinned_origin: None,
        }
    }
}

pub fn external_scheme_allowed(target: &str) -> bool {
    let lower = target.trim_start().to_ascii_lowercase();
    EXTERNAL_SCHEMES
        .iter()
        .any(|s| lower.starts_with(&format!("{s}:")))
        && !target.chars().any(char::is_control)
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

/// Origin serialisation matching JavaScript's `URL#origin` for http(s).
pub fn origin_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let default = match url.scheme() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    let port = url.port().filter(|p| Some(*p) != default);
    Some(match port {
        Some(p) => format!("{}://{host}:{p}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

impl NavPolicy {
    /// This policy with the app's pinned server origin (`scheme://host[:port]`, canonical form, as
    /// [`origin_of`] writes it). Popups open only from that origin; see [`NavPolicy::pinned_origin`].
    pub fn pinned_origin(mut self, origin: impl Into<String>) -> Self {
        self.pinned_origin = Some(origin.into());
        self
    }

    /// This policy with `scheme` also loaded in place (see [`NavPolicy::internal_schemes`]). Errors
    /// on a malformed scheme or a web, script or file scheme. The built-in set is unchanged.
    pub fn with_internal_scheme(mut self, scheme: &str) -> Result<Self, String> {
        let scheme = validate_internal_scheme(scheme)?;
        if !self.internal_schemes.contains(&scheme) {
            self.internal_schemes.push(scheme);
        }
        Ok(self)
    }

    fn serves_in_place(&self, url: &Url) -> bool {
        let scheme = url.scheme();
        if INTERNAL_SCHEMES.contains(&scheme) || self.internal_schemes.iter().any(|s| s == scheme) {
            return true;
        }
        let Some(host) = url.host_str() else {
            return false;
        };
        // Tauri serves the bundle from `tauri.localhost` on Windows/Android.
        if matches!(scheme, "http" | "https") && host == "tauri.localhost" {
            return true;
        }
        if self.internal_hosts.iter().any(|h| h == host) && matches!(scheme, "http" | "https") {
            return true;
        }
        self.allow_loopback && matches!(scheme, "http" | "https") && is_loopback(host)
    }

    /// The broker hop alone: `Some(decision)` when `url` is `https://<broker_host>/...`, `None` for
    /// every other URL (and always when no [`NavPolicy::broker_host`] is set). The in-place,
    /// external and blocked rules of [`NavPolicy::decide`] are not applied.
    pub fn decide_broker(&self, url: &Url) -> Option<NavDecision> {
        let host = self.broker_host.as_deref()?;
        if url.scheme() != "https" || url.host_str() != Some(host) {
            return None;
        }
        let target = url
            .query_pairs()
            .find_map(|(k, v)| (k == "target").then(|| v.into_owned()));
        Some(match target {
            Some(t) if external_scheme_allowed(&t) => NavDecision::External { url: t },
            _ => NavDecision::Block,
        })
    }

    /// Decide a top-level (or `on_navigation`) load.
    pub fn decide(&self, url: &Url) -> NavDecision {
        if let Some(decision) = self.decide_broker(url) {
            return decision;
        }
        if self.serves_in_place(url) {
            return NavDecision::Allow;
        }
        if EXTERNAL_SCHEMES.contains(&url.scheme()) {
            return NavDecision::External {
                url: url.to_string(),
            };
        }
        NavDecision::Block
    }

    /// Decide a page-initiated `window.open` / `target=_blank`.
    /// `popup_shaped` is true for a sized popup request; only those from a trusted opener to an
    /// allow-listed HTTPS origin become windows, everything else leaves for the browser. A non-web
    /// scheme that needs person consent is `ProtocolConsent`; every other non-web scheme is `Deny`.
    /// The app's [`NavPolicy::pinned_origin`] is used by the shell's window-open hook, not here.
    pub fn decide_window_open(
        &self,
        url: &Url,
        popup_shaped: bool,
        opener: Option<&Url>,
    ) -> WindowOpenDecision {
        self.decide_window_open_pinned(url, popup_shaped, opener, None)
    }

    /// [`NavPolicy::decide_window_open`] with the app's pinned server origin (`scheme://host[:port]`).
    /// When `pinned_origin` is `Some`, a popup opens only when the opener's origin equals it (an unknown
    /// opener is external); when `None`, an unknown opener defers to the origin allow-list and a known
    /// one must be served in place.
    pub fn decide_window_open_pinned(
        &self,
        url: &Url,
        popup_shaped: bool,
        opener: Option<&Url>,
        pinned_origin: Option<&str>,
    ) -> WindowOpenDecision {
        if !EXTERNAL_SCHEMES.contains(&url.scheme()) {
            return match self.protocol_consent_scheme(url) {
                Some(scheme) => WindowOpenDecision::ProtocolConsent { scheme },
                None => WindowOpenDecision::Deny,
            };
        }
        if popup_shaped && url.scheme() == "https" {
            let target = origin_of(url);
            // Wry reports only the target.
            let from_trusted = match pinned_origin {
                Some(pin) => opener.and_then(origin_of).as_deref() == Some(pin),
                None => opener.is_none_or(|o| self.serves_in_place(o)),
            };
            if from_trusted && target.is_some_and(|t| self.popup_origins.contains(&t)) {
                return WindowOpenDecision::Popup;
            }
        }
        WindowOpenDecision::External {
            url: url.to_string(),
        }
    }

    /// The scheme of a non-web `window.open` target (for example `example-app:` or `ms-settings:`) that an app
    /// with a consent surface may confirm with the person before handing it to the system. `None` for
    /// web schemes and for schemes the shell serves or refuses outright (internal, `file:`, `javascript:`).
    /// [`NavPolicy::decide_window_open`] answers `ProtocolConsent` for such a scheme and `Deny` for the refused ones.
    pub fn protocol_consent_scheme(&self, url: &Url) -> Option<String> {
        let scheme = url.scheme();
        if EXTERNAL_SCHEMES.contains(&scheme)
            || INTERNAL_SCHEMES.contains(&scheme)
            || NEVER_INTERNAL.contains(&scheme)
            || self.internal_schemes.iter().any(|s| s == scheme)
        {
            return None;
        }
        Some(scheme.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use tauri::Url;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn release_policy() -> NavPolicy {
        NavPolicy {
            allow_loopback: false,
            broker_host: Some("open.viewright.invalid".into()),
            ..NavPolicy::default()
        }
    }

    #[test]
    fn app_content_loads_in_place_web_leaves_and_unknown_schemes_are_blocked() {
        let p = release_policy();
        assert_eq!(
            p.decide(&url("tauri://localhost/index.html")),
            NavDecision::Allow
        );
        assert_eq!(
            p.decide(&url("http://tauri.localhost/settings")),
            NavDecision::Allow
        );
        assert_eq!(
            p.decide(&url("https://example.com/a")),
            NavDecision::External {
                url: "https://example.com/a".into()
            }
        );
        assert_eq!(
            p.decide(&url("mailto:hi@example.com")),
            NavDecision::External {
                url: "mailto:hi@example.com".into()
            }
        );
        assert_eq!(
            p.decide(&url("file:///C:/Windows/win.ini")),
            NavDecision::Block
        );
        assert_eq!(p.decide(&url("javascript:alert(1)")), NavDecision::Block);
        // Loopback (a dev server) is only in place when allowed.
        assert!(matches!(
            p.decide(&url("http://localhost:5173/")),
            NavDecision::External { .. }
        ));
        let dev = NavPolicy {
            allow_loopback: true,
            ..release_policy()
        };
        assert_eq!(
            dev.decide(&url("http://localhost:5173/")),
            NavDecision::Allow
        );
    }

    #[test]
    fn the_open_broker_forwards_only_external_schemes() {
        let p = release_policy();
        let ok = url("https://open.viewright.invalid/?target=https%3A%2F%2Fexample.com%2Fdoc");
        assert_eq!(
            p.decide(&ok),
            NavDecision::External {
                url: "https://example.com/doc".into()
            }
        );
        let bad = url("https://open.viewright.invalid/?target=file%3A%2F%2F%2Fetc%2Fpasswd");
        assert_eq!(p.decide(&bad), NavDecision::Block);
        assert_eq!(
            p.decide(&url("https://open.viewright.invalid/")),
            NavDecision::Block
        );
        assert!(!external_scheme_allowed("https://example.com/\u{7}bell"));
        assert!(!external_scheme_allowed("javascript:alert(1)"));
    }

    #[test]
    fn only_sized_popups_to_pinned_oauth_origins_open_in_app() {
        let p = release_policy();
        let github = url("https://github.com/login/oauth/authorize?client_id=x");
        let app = url("tauri://localhost/");
        assert_eq!(
            p.decide_window_open(&github, true, Some(&app)),
            WindowOpenDecision::Popup
        );
        assert!(matches!(
            p.decide_window_open(&github, false, Some(&app)),
            WindowOpenDecision::External { .. }
        ));
        let foreign_opener = url("https://evil.example/");
        assert!(matches!(
            p.decide_window_open(&github, true, Some(&foreign_opener)),
            WindowOpenDecision::External { .. }
        ));
        assert!(matches!(
            p.decide_window_open(&url("https://evil.example/x"), true, Some(&app)),
            WindowOpenDecision::External { .. }
        ));
        assert_eq!(
            p.decide_window_open(&url("file:///x"), true, Some(&app)),
            WindowOpenDecision::Deny
        );
        assert_eq!(
            origin_of(&url("https://github.com:443/a")).as_deref(),
            Some("https://github.com")
        );
        assert_eq!(
            origin_of(&url("http://127.0.0.1:8080/")).as_deref(),
            Some("http://127.0.0.1:8080")
        );
    }

    #[test]
    fn a_host_can_add_internal_schemes_and_the_default_set_is_unchanged() {
        let default = release_policy();
        assert_eq!(
            default.decide(&url("pulse-app://localhost/x")),
            NavDecision::Block
        );

        let p = release_policy().with_internal_scheme("Pulse-App").unwrap();
        assert_eq!(
            p.decide(&url("pulse-app://localhost/x")),
            NavDecision::Allow
        );
        // The built-ins and the other decisions are untouched.
        assert_eq!(
            p.decide(&url("tauri://localhost/index.html")),
            NavDecision::Allow
        );
        assert_eq!(p.decide(&url("ftp://example.com/")), NavDecision::Block);
        assert!(matches!(
            p.decide(&url("https://example.com/")),
            NavDecision::External { .. }
        ));
    }

    #[test]
    fn schemes_that_would_open_the_webview_to_the_world_are_refused() {
        let refused = [
            "",
            "javascript",
            "file",
            "http",
            "https",
            "mailto",
            "vbscript",
            "9app",
            "a b",
            "a:b",
        ];
        for bad in refused {
            assert!(
                release_policy().with_internal_scheme(bad).is_err(),
                "{bad:?}"
            );
        }
        let p = release_policy().with_internal_scheme("my-app+x.y").unwrap();
        assert_eq!(p.internal_schemes, vec!["my-app+x.y".to_owned()]);
    }

    #[test]
    fn non_web_schemes_are_denied_and_only_unserved_ones_ask_for_consent() {
        let p = NavPolicy::default();
        let app = url("tauri://localhost/");
        assert_eq!(
            p.decide_window_open(&url("zoom:meeting?id=1"), true, Some(&app)),
            WindowOpenDecision::ProtocolConsent {
                scheme: "zoom".into()
            }
        );
        assert_eq!(
            p.protocol_consent_scheme(&url("zoom:meeting?id=1"))
                .as_deref(),
            Some("zoom")
        );
        for denied in [
            "file:///etc/hosts",
            "javascript:alert(1)",
            "data:text/html,x",
            "blob:x",
        ] {
            assert_eq!(
                p.decide_window_open(&url(denied), true, Some(&app)),
                WindowOpenDecision::Deny,
                "{denied}"
            );
            assert_eq!(p.protocol_consent_scheme(&url(denied)), None, "{denied}");
        }
        assert_eq!(p.protocol_consent_scheme(&url("https://x.example/")), None);
    }

    #[test]
    fn a_pinned_origin_admits_only_its_own_opener() {
        let github = url("https://github.com/login/oauth/authorize?client_id=x");
        let policy = NavPolicy::default();
        let pin = Some("https://app.example");
        assert_eq!(
            policy.decide_window_open_pinned(
                &github,
                true,
                Some(&url("https://app.example/")),
                pin
            ),
            WindowOpenDecision::Popup
        );
        assert!(matches!(
            policy.decide_window_open_pinned(&github, true, Some(&url("tauri://localhost/")), pin),
            WindowOpenDecision::External { .. }
        ));
        assert!(matches!(
            policy.decide_window_open_pinned(&github, true, None, pin),
            WindowOpenDecision::External { .. }
        ));
    }

    #[test]
    fn strip_coop_headers_removes_both_opener_policies_case_insensitively() {
        let mut headers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        headers.insert(
            "Cross-Origin-Opener-Policy".into(),
            vec!["same-origin".into()],
        );
        headers.insert(
            "cross-origin-opener-policy-report-only".into(),
            vec!["same-origin".into()],
        );
        headers.insert("content-type".into(), vec!["text/html".into()]);
        let kept = strip_coop_headers(Some(&headers)).expect("some in, some out");
        assert_eq!(kept.len(), 1);
        assert!(kept.contains_key("content-type"));
        assert_eq!(strip_coop_headers(None), None);
    }

    #[test]
    fn popup_origins_from_json_ignores_invalid_entries() {
        let raw = r#"["https://idp.example.com", "http://plain.example", "https://idp.example.com",
            "https://x.example/path", "not a url", 7, "https://idp.example.com:8443"]"#;
        assert_eq!(
            popup_origins_from_json(raw),
            vec![
                "https://idp.example.com".to_string(),
                "https://idp.example.com:8443".to_string()
            ]
        );
        assert!(popup_origins_from_json("{\"a\":1}").is_empty());
        assert!(popup_origins_from_json("not json").is_empty());
    }
}
