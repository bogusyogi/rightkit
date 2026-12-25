//! Service registry: what can be opened, where it may navigate, and what
//! happens to it when the user switches away.
//!
//! The host passes the registry text in (the app compiles its own `services.json`
//! into the binary, so web content or another program cannot edit it).

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Video,
    Audio,
    /// Diagnostic pages used during M0. Shown separately in the rail.
    Test,
}

/// What happens when the user switches away from a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Background {
    /// Best-effort pause, hide and freeze. Destroyed when more than `maxWarm` are parked, or after
    /// `warmSeconds` where one is set. Destroying is the guarantee of silence; the pause is a courtesy.
    #[default]
    PauseThenClose,
    /// Hide and leave it running (music). Never destroyed automatically.
    KeepPlaying,
    /// Destroy immediately.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    /// Child web view inside the hub window.
    #[default]
    Embedded,
    /// Opens in the user's default browser. Use for services that fail M0.
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NavigationPolicy {
    /// Allow every navigation and record hosts that are not on the allow-list.
    /// Use during M0 so a too-short allow-list cannot cause a false failure.
    #[default]
    Log,
    /// Block navigations to hosts that are not on the allow-list.
    Enforce,
}

/// What happens to a `keep-playing` service when another service is opened.
/// Going back to the hub's own Home screen never triggers this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExclusiveAudio {
    /// Pause it and treat it like any other warm view (timer and cap apply).
    #[default]
    Pause,
    /// Destroy it. Use if M0 shows the pause snippet does not silence it.
    Close,
    /// Leave it playing under the new service.
    Off,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Defaults {
    /// How long a paused, hidden view is kept before it is destroyed. Absent or `null`: no time limit.
    #[serde(default)]
    pub warm_seconds: Option<u64>,
    /// Cap on paused, hidden views; the longest parked is destroyed first. Absent or `null`: all stay, until the host
    /// sees memory running short ([`crate::hub::Hub::release_oldest`]).
    #[serde(default)]
    pub max_warm: Option<usize>,
    #[serde(default)]
    pub navigation_policy: NavigationPolicy,
    #[serde(default)]
    pub exclusive_audio: ExclusiveAudio,
    /// macOS only: its web views leave out Safari's name and version, and services refuse them for it.
    /// Must describe the real engine (Safari/WebKit); never another browser. The host puts the
    /// installed Safari's version in place of `{safari}`.
    #[serde(default)]
    pub user_agent_mac: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Service {
    pub id: String,
    pub name: String,
    /// One to three characters for the rail button.
    #[serde(default)]
    pub short: Option<String>,
    /// The service's own site icon (https). The letters stand in until it loads.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub kind: Kind,
    pub home: String,
    /// Search URL template; `{q}` is replaced by the URL-encoded query.
    #[serde(default)]
    pub search: Option<String>,
    /// Registrable domains this service may navigate to (subdomains included). `@name` stands for
    /// every domain of that group (`Registry::groups`).
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub background: Background,
    #[serde(default)]
    pub backend: Backend,
    /// Services with the same profile key share cookies and storage.
    /// Defaults to the service id, so every service is isolated.
    #[serde(default)]
    pub profile: Option<String>,
    /// Overrides `defaults.warmSeconds` for this service.
    #[serde(default)]
    pub warm_seconds: Option<u64>,
    /// Query keys worth keeping when the hub remembers where you were
    /// (for example YouTube's `v`). Every other query key, the fragment and
    /// any credentials in the URL are dropped before it is stored.
    #[serde(default)]
    pub keep_query: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Path fragments (`|`-separated) that mark a page as a title page, for "recently opened".
    #[serde(default)]
    pub watch_url_pattern: Option<String>,
    /// TMDB watch-provider ids that map a provider offer to this service.
    #[serde(default)]
    pub tmdb_provider_ids: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub schema: u32,
    pub defaults: Defaults,
    /// Domains several services share, such as one company's country sign-in hosts.
    #[serde(default)]
    pub groups: HashMap<String, Vec<String>>,
    pub services: Vec<Service>,
}

impl Registry {
    pub fn parse(json: &str) -> Result<Self, String> {
        let mut registry: Registry =
            serde_json::from_str(json).map_err(|e| format!("services.json: {e}"))?;
        for svc in &mut registry.services {
            let mut allow = Vec::new();
            for entry in &svc.allow {
                match entry.strip_prefix('@') {
                    None => allow.push(entry.clone()),
                    Some(name) => allow.extend_from_slice(
                        registry
                            .groups
                            .get(name)
                            .ok_or_else(|| format!("{}: no group {name:?}", svc.id))?,
                    ),
                }
            }
            svc.allow = allow;
        }
        registry.validate()?;
        Ok(registry)
    }

    fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for svc in &self.services {
            let id = svc.id.as_str();
            let id_ok = !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !id_ok {
                return Err(format!("service id {id:?}: use a-z, 0-9 and '-' only"));
            }
            if !seen.insert(id) {
                return Err(format!("service id {id:?} is listed twice"));
            }
            let home =
                Url::parse(&svc.home).map_err(|e| format!("{id}: home is not a URL: {e}"))?;
            if home.scheme() != "https" {
                return Err(format!("{id}: home must be https"));
            }
            for domain in &svc.allow {
                let bad = domain.is_empty()
                    || domain.starts_with('.')
                    || domain.contains('/')
                    || domain.contains('*')
                    || !domain.contains('.');
                if bad {
                    return Err(format!(
                        "{id}: allow entry {domain:?} must be a bare domain such as example.com"
                    ));
                }
            }
            if !svc.allows(&home) {
                return Err(format!("{id}: home is not covered by its own allow-list"));
            }
            if let Some(template) = &svc.search {
                if !template.contains("{q}") {
                    return Err(format!("{id}: search template has no {{q}}"));
                }
                let probe = svc
                    .search_url("probe")
                    .ok_or_else(|| format!("{id}: search template is not a valid URL"))?;
                if !svc.allows(&probe) {
                    return Err(format!("{id}: search URL is not covered by the allow-list"));
                }
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Service> {
        self.services.iter().find(|s| s.id == id)
    }

    /// The service whose TMDB provider ids include `provider_id`.
    pub fn by_tmdb_provider(&self, provider_id: u32) -> Option<&Service> {
        self.services
            .iter()
            .find(|s| s.tmdb_provider_ids.contains(&provider_id))
    }
}

impl Service {
    /// The service's home page. `Registry::parse` validates it, but a `Service` built another way is still checked here.
    pub fn home_url(&self) -> Result<Url, String> {
        Url::parse(&self.home).map_err(|e| format!("{}: home is not a URL: {e}", self.id))
    }

    /// True when `url` is https and its host is an allowed domain or a
    /// subdomain of one. `evilnetflix.com` does not match `netflix.com`.
    pub fn allows(&self, url: &Url) -> bool {
        if url.scheme() != "https" {
            return false;
        }
        match url.host_str() {
            Some(host) => self.allow.iter().any(|d| host_matches(host, d)),
            None => false,
        }
    }

    /// The form of `url` that may be remembered: on the allow-list, no
    /// fragment, no user info, and only the query keys in `keepQuery`.
    /// Tracking parameters and one-time tokens never reach memory or disk.
    pub fn safe_url(&self, url: &Url) -> Option<Url> {
        if !self.allows(url) {
            return None;
        }
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| self.keep_query.iter().any(|q| q == k))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut out = url.clone();
        out.set_fragment(None);
        // An https URL with a host always accepts these; if one ever refuses, nothing is remembered.
        if out.set_username("").is_err() || out.set_password(None).is_err() {
            return None;
        }
        if kept.is_empty() {
            out.set_query(None);
        } else {
            out.query_pairs_mut().clear().extend_pairs(kept);
        }
        Some(out)
    }

    /// The form of `url` that may be remembered as the place to go back to: `safe_url`, and either
    /// on the home page's own site or a title page. Another allowed host is a stop on the way, such
    /// as an unfinished sign-in, which does not open again once its query is gone.
    pub(crate) fn place_url(&self, url: &Url) -> Option<Url> {
        let safe = self.safe_url(url)?;
        let home = self.home_url().ok()?;
        let home = home.host_str()?;
        let site = home.strip_prefix("www.").unwrap_or(home);
        (host_matches(safe.host_str()?, site) || self.is_title_page(&safe)).then_some(safe)
    }

    pub fn search_url(&self, query: &str) -> Option<Url> {
        let template = self.search.as_deref()?;
        let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        Url::parse(&template.replace("{q}", &encoded)).ok()
    }

    /// The profile key: services with the same key share sign-in. Defaults to the id.
    pub fn profile_key(&self) -> &str {
        self.profile.as_deref().unwrap_or(&self.id)
    }

    /// True when the URL's path looks like a title page (`watchUrlPattern`).
    pub fn is_title_page(&self, url: &Url) -> bool {
        match self.watch_url_pattern.as_deref() {
            Some(p) => p
                .split('|')
                .any(|frag| !frag.is_empty() && url.path().contains(frag)),
            None => false,
        }
    }

    /// How long this service's parked view is kept. `None`: until the cap on parked views pushes it out.
    pub fn warm(&self, defaults: &Defaults) -> Option<Duration> {
        self.warm_seconds
            .or(defaults.warm_seconds)
            .map(Duration::from_secs)
    }
}

fn host_matches(host: &str, domain: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let domain = domain.to_ascii_lowercase();
    host == domain || host.ends_with(&format!(".{domain}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICES_JSON: &str = include_str!("../tests/fixtures/services.json");

    fn registry() -> Registry {
        Registry::parse(SERVICES_JSON).unwrap()
    }

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    // rk-test: pure
    #[test]
    fn bundled_registry_is_valid() {
        let reg = Registry::parse(SERVICES_JSON).expect("bundled services.json must validate");
        assert!(reg.get("netflix").is_some());
        assert!(reg.get("nope").is_none());
    }

    // rk-test: pure
    #[test]
    fn host_boundary_is_respected() {
        assert!(host_matches("netflix.com", "netflix.com"));
        assert!(host_matches("www.netflix.com", "netflix.com"));
        assert!(host_matches("WWW.Netflix.com.", "netflix.com"));
        assert!(!host_matches("evilnetflix.com", "netflix.com"));
        assert!(!host_matches("netflix.com.evil.example", "netflix.com"));
    }

    // rk-test: pure
    #[test]
    fn allows_only_https_on_listed_domains() {
        let reg = registry();
        let netflix = reg.get("netflix").unwrap();
        assert!(netflix.allows(&url("https://www.netflix.com/watch/1")));
        assert!(!netflix.allows(&url("http://www.netflix.com/")));
        assert!(!netflix.allows(&url("https://netflix.com.evil.example/")));
        assert!(!netflix.allows(&url("file:///etc/passwd")));
        assert!(!netflix.allows(&url("about:blank")));
    }

    // rk-test: pure
    #[test]
    fn a_group_stands_for_its_domains() {
        let json = |allow: &str| {
            format!(
                r#"{{"defaults":{{}},"groups":{{"google":["google.com","google.co.in"]}},"services":[
                {{"id":"a","name":"A","home":"https://a.example/","allow":["a.example","{allow}"]}}]}}"#
            )
        };
        let reg = Registry::parse(&json("@google")).unwrap();
        let svc = reg.get("a").unwrap();
        assert!(svc.allows(&url("https://accounts.google.co.in/accounts/SetSID")));
        assert!(!svc.allows(&url("https://accounts.google.co.in.evil.example/")));
        assert!(
            Registry::parse(&json("@nope"))
                .unwrap_err()
                .contains("nope")
        );
    }

    // rk-test: pure
    #[test]
    fn search_urls_are_encoded_and_stay_on_list() {
        let reg = registry();
        for svc in &reg.services {
            if svc.search.is_some() {
                let u = svc.search_url("a b&c=d/é").unwrap();
                assert!(svc.allows(&u), "{}", svc.id);
                assert!(!u.as_str().contains("a b"), "{}", svc.id);
                assert!(!u.as_str().contains("&c=d"), "{}", svc.id);
            }
        }
    }

    // rk-test: pure
    #[test]
    fn remembered_urls_are_stripped() {
        let reg = registry();
        let yt = reg.get("youtube").unwrap();
        let kept = yt
            .safe_url(&url(
                "https://user:pw@www.youtube.com/watch?v=abc&si=TRACK&t=10#frag",
            ))
            .unwrap();
        assert_eq!(kept.as_str(), "https://www.youtube.com/watch?v=abc");

        let netflix = reg.get("netflix").unwrap();
        let kept = netflix
            .safe_url(&url(
                "https://www.netflix.com/watch/123?trackId=9&token=secret",
            ))
            .unwrap();
        assert_eq!(kept.as_str(), "https://www.netflix.com/watch/123");

        assert!(
            netflix
                .safe_url(&url("https://example.com/watch/123"))
                .is_none()
        );
    }

    // rk-test: pure
    #[test]
    fn defaults_are_conservative() {
        let reg = Registry::parse(r#"{"defaults":{},"services":[]}"#).unwrap();
        assert_eq!(reg.defaults.max_warm, Some(1));
        assert_eq!(reg.defaults.warm_seconds, None);
        let null = r#"{"defaults":{"warmSeconds":null},"services":[]}"#;
        assert_eq!(Registry::parse(null).unwrap().defaults.warm_seconds, None);
        assert_eq!(reg.defaults.exclusive_audio, ExclusiveAudio::Pause);
        assert_eq!(reg.defaults.navigation_policy, NavigationPolicy::Log);
    }

    // rk-test: pure
    #[test]
    fn profile_key_is_the_id_unless_named() {
        // The view layer derives the profile folder and store id from this key: a changed
        // key signs the user out.
        let reg = registry();
        for svc in &reg.services {
            assert_eq!(svc.profile_key(), svc.id);
        }
        let shared = Registry::parse(
            r#"{"defaults":{},"services":[{"id":"a","name":"A","home":"https://a.example/",
            "allow":["a.example"],"profile":"shared"}]}"#,
        )
        .unwrap();
        assert_eq!(shared.get("a").unwrap().profile_key(), "shared");
    }

    // rk-test: pure
    #[test]
    fn rejects_bad_registries() {
        let dup = r#"{"defaults":{},"services":[
            {"id":"a","name":"A","home":"https://a.example/","allow":["a.example"]},
            {"id":"a","name":"A","home":"https://a.example/","allow":["a.example"]}]}"#;
        assert!(Registry::parse(dup).unwrap_err().contains("twice"));

        let http = r#"{"defaults":{},"services":[
            {"id":"a","name":"A","home":"http://a.example/","allow":["a.example"]}]}"#;
        assert!(Registry::parse(http).unwrap_err().contains("https"));

        let off = r#"{"defaults":{},"services":[
            {"id":"a","name":"A","home":"https://a.example/","allow":["b.example"]}]}"#;
        assert!(Registry::parse(off).unwrap_err().contains("allow-list"));

        let wild = r#"{"defaults":{},"services":[
            {"id":"a","name":"A","home":"https://a.example/","allow":["*.example"]}]}"#;
        assert!(Registry::parse(wild).unwrap_err().contains("bare domain"));

        let id = r#"{"defaults":{},"services":[
            {"id":"A b","name":"A","home":"https://a.example/","allow":["a.example"]}]}"#;
        assert!(Registry::parse(id).unwrap_err().contains("a-z"));
    }
}
