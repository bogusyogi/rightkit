//! The service lifecycle as a pure transition model over a host.
//!
//! The host owns the surfaces (web views, the native player); this model owns every decision:
//! which service is visible, which are warm, which may keep playing audio, when each is released,
//! and who may make sound. Time is passed in, so the model has no timers of its own: the host
//! asks [`Hub::next_deadline`] and sleeps until then (nothing runs while nothing has a time limit).
//!
//! Hard limits, enforced on every transition:
//!   - 1 visible service
//!   - `maxWarm` paused, hidden services (default 1); the registry may name any number, a settings override at
//!     most [`MAX_WARM_SETTING`]
//!   - 1 hidden service left playing audio
//!   - 1 native player, never at the same time as an audible service
//!   - 0 of anything else: every other service has no web view at all
//!
//! Rules:
//! 1. The new view is shown before the old one is retired. If opening fails, nothing else changes.
//! 2. State says "released" only after the host's close returned Ok. A failed close is recorded,
//!    shown, and retried after [`CLOSE_RETRY`].
//! 3. A pause that cannot be issued, or a hide that fails, becomes a close.
//! 4. The pause is a request, never a confirmation. Native playback is granted only after every
//!    service view is closed, so "revoked" always means "gone".
//! 5. Popups belong to their service and are closed with it (the host does that inside `close`).

use crate::registry::{
    Backend, Background, ExclusiveAudio, Kind, NavigationPolicy, Registry, Service,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};
use url::Url;

/// How soon a failed close is tried again.
pub const CLOSE_RETRY: Duration = Duration::from_secs(10);
/// The most parked views a settings override may ask for. The registry's own `maxWarm` is not held to it: it is
/// bounded by the number of services, each of which has at most one view.
pub const MAX_WARM_SETTING: usize = 3;
/// At most one hidden service may keep playing audio.
pub const MAX_BACKGROUND_AUDIO: usize = 1;

/// Surface operations the host performs. Every call is for a service the registry knows.
pub trait ServiceHost {
    /// Create the service's view at `url` and show it in the content area.
    fn create(&mut self, svc: &Service, url: &Url) -> Result<(), String>;
    /// True when the host still has a view for this service.
    fn exists(&self, svc: &Service) -> bool;
    /// Show an existing view, navigating first when `url` is given.
    fn show(&mut self, svc: &Service, url: Option<&Url>) -> Result<(), String>;
    fn hide(&mut self, svc: &Service) -> Result<(), String>;
    /// Ask the page to pause its media. Unconfirmed by design.
    fn request_pause(&mut self, svc: &Service) -> Result<(), String>;
    /// Freeze a view that has just been paused and hidden, keeping its document, so that it costs no processor
    /// time and makes no sound. [`ServiceHost::show`] undoes it. Asked of every parked view, whatever its service: a
    /// service left playing is not parked. A failure leaves the view paused and hidden, which is all the default does.
    fn suspend(&mut self, _svc: &Service) -> Result<(), String> {
        Ok(())
    }
    /// True while closing the view would lose something under way, such as a sign-in popup or a download. Such a view
    /// is released only when no other parked view can be. A page off the service's own site already counts.
    fn busy(&self, _svc: &Service) -> bool {
        false
    }
    /// Destroy the view and its popups. Ok means it is gone.
    fn close(&mut self, svc: &Service) -> Result<(), String>;
    /// The page's current URL, read from the view (sees single-page-app route changes).
    fn current_url(&self, svc: &Service) -> Option<Url>;
    /// Stop the native player, if one runs. Ok means it is gone.
    fn stop_native(&mut self) -> Result<(), String>;
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// No view exists. Costs nothing.
    Absent,
    /// Visible in the content area.
    Active,
    /// Hidden, pause requested; released by the cap, or when `closesInSeconds` runs out where there is one.
    Warm,
    /// Hidden and left playing (keep-playing services).
    Background,
}

/// Static facts about a service, for the UI.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub id: String,
    pub name: String,
    pub short: String,
    pub icon: Option<String>,
    pub kind: Kind,
    pub backend: Backend,
    pub background: Background,
    pub has_search: bool,
    pub notes: Option<String>,
    /// TMDB watch-provider ids that mean "this service", for unified search.
    pub tmdb_provider_ids: Vec<u32>,
}

/// Live state of one service, for the UI.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceState {
    pub id: String,
    pub status: Status,
    pub closes_in_seconds: Option<u64>,
    pub off_list_hosts: Vec<String>,
    pub error: Option<String>,
}

/// Whole-hub snapshot for the UI.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HubState {
    pub active: Option<String>,
    pub native_playing: bool,
    pub services: Vec<ServiceState>,
}

/// What opening a service did.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Opened {
    Embedded,
    /// The host must hand the service to the system browser; no view was created.
    External,
}

#[derive(Clone, Copy, Debug)]
struct Warm {
    parked_at: Instant,
    /// `None`: no time limit.
    deadline: Option<Instant>,
    /// Its close failed. It is retried at `deadline`, and meanwhile neither counts against the cap nor is picked for
    /// release, so that it cannot shield the views behind it.
    close_failed: bool,
}

/// The lifecycle model. One per window. Callers serialise operations (one at a time).
pub struct Hub {
    registry: Registry,
    active: Option<String>,
    alive: BTreeSet<String>,
    warm: HashMap<String, Warm>,
    background: HashMap<String, Instant>,
    last_url: HashMap<String, Url>,
    off_list: HashMap<String, BTreeSet<String>>,
    errors: HashMap<String, String>,
    native: bool,
    /// Overrides from settings: warm seconds and the warm cap.
    warm_override: Option<Duration>,
    max_warm_override: Option<usize>,
    /// Per-run navigation policy override (`None` uses `registry.defaults.navigation_policy`; never persisted).
    nav_policy_override: Option<NavigationPolicy>,
}

impl Hub {
    pub fn new(registry: Registry) -> Self {
        Self {
            registry,
            active: None,
            alive: BTreeSet::new(),
            warm: HashMap::new(),
            background: HashMap::new(),
            last_url: HashMap::new(),
            off_list: HashMap::new(),
            errors: HashMap::new(),
            native: false,
            warm_override: None,
            max_warm_override: None,
            nav_policy_override: None,
        }
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Effective navigation policy for newly created views: the per-run override when set, else the registry default.
    pub fn navigation_policy(&self) -> NavigationPolicy {
        self.nav_policy_override
            .unwrap_or(self.registry.defaults.navigation_policy)
    }

    /// Set or clear a per-run navigation policy override (for example `NavigationPolicy::Log` during qualification).
    /// Returns the effective policy; never persisted across restarts.
    pub fn set_navigation_policy_override(
        &mut self,
        policy: Option<NavigationPolicy>,
    ) -> NavigationPolicy {
        self.nav_policy_override = policy;
        self.navigation_policy()
    }

    /// Apply user settings. `None` keeps the registry default.
    pub fn set_limits(&mut self, warm_seconds: Option<u64>, max_warm: Option<usize>) {
        self.warm_override = warm_seconds.map(Duration::from_secs);
        self.max_warm_override = max_warm.map(|n| n.min(MAX_WARM_SETTING));
    }

    /// Restore remembered places (already stripped) at startup. A saved address that would not be
    /// remembered today is dropped.
    pub fn restore_last_urls(&mut self, urls: impl IntoIterator<Item = (String, Url)>) {
        for (id, url) in urls {
            if let Some(svc) = self.registry.get(&id)
                && let Some(safe) = svc.place_url(&url)
            {
                self.last_url.insert(id, safe);
            }
        }
    }

    pub fn last_urls(&self) -> Vec<(String, Url)> {
        let mut out: Vec<_> = self
            .last_url
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub fn infos(&self) -> Vec<ServiceInfo> {
        self.registry
            .services
            .iter()
            .map(|s| ServiceInfo {
                id: s.id.clone(),
                name: s.name.clone(),
                short: s
                    .short
                    .clone()
                    .unwrap_or_else(|| s.name.chars().take(1).collect()),
                icon: s.icon.clone(),
                kind: s.kind,
                backend: s.backend,
                background: s.background,
                has_search: s.search.is_some(),
                notes: s.notes.clone(),
                tmdb_provider_ids: s.tmdb_provider_ids.clone(),
            })
            .collect()
    }

    fn service(&self, id: &str) -> Result<Service, String> {
        self.registry
            .get(id)
            .cloned()
            .ok_or_else(|| format!("unknown service: {id}"))
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn native_playing(&self) -> bool {
        self.native
    }

    /// Open a service, optionally at `target` (a search page). Stops native playback first.
    pub fn open(
        &mut self,
        host: &mut dyn ServiceHost,
        id: &str,
        target: Option<Url>,
        now: Instant,
    ) -> Result<Opened, String> {
        let svc = self.service(id)?;
        if let Some(t) = &target
            && !svc.allows(t)
        {
            return Err(format!("{id}: target is not on the service's allow-list"));
        }
        if svc.backend == Backend::External {
            return Ok(Opened::External);
        }
        if self.native {
            host.stop_native()
                .map_err(|e| format!("native player did not stop: {e}"))?;
            self.native = false;
        }
        let shown = if host.exists(&svc) {
            host.show(&svc, target.as_ref())
        } else {
            let start = match target.clone().or_else(|| self.last_url.get(id).cloned()) {
                Some(url) => url,
                None => svc.home_url()?,
            };
            host.create(&svc, &start)
        };
        if let Err(e) = shown {
            self.errors
                .insert(id.to_owned(), format!("could not open: {e}"));
            return Err(e);
        }
        self.active = Some(id.to_owned());
        self.alive.insert(id.to_owned());
        self.warm.remove(id);
        self.background.remove(id);
        self.errors.remove(id);
        self.retire_others(host, Some(&svc), now);
        self.enforce_caps(host, now);
        Ok(Opened::Embedded)
    }

    /// Back to the hub's own screens. Background audio keeps playing.
    pub fn show_home(&mut self, host: &mut dyn ServiceHost, now: Instant) {
        self.retire_others(host, None, now);
        self.active = None;
        self.enforce_caps(host, now);
    }

    /// Release one service now. Its profile (sign-in) stays on disk.
    pub fn close(
        &mut self,
        host: &mut dyn ServiceHost,
        id: &str,
        now: Instant,
    ) -> Result<(), String> {
        let svc = self.service(id)?;
        self.destroy(host, &svc, now)
    }

    /// Release every service view (quit, profile reset, or native playback).
    pub fn close_all(&mut self, host: &mut dyn ServiceHost, now: Instant) -> Result<(), String> {
        let ids: Vec<String> = self.alive.iter().cloned().collect();
        let mut first_err = None;
        for id in ids {
            if let Ok(svc) = self.service(&id)
                && let Err(e) = self.destroy(host, &svc, now)
            {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    /// Grant the foreground to the native player. Every service view is closed first; if any
    /// close fails the grant is refused and nothing plays.
    pub fn grant_native(&mut self, host: &mut dyn ServiceHost, now: Instant) -> Result<(), String> {
        self.close_all(host, now)
            .map_err(|e| format!("a service is still open, native playback refused: {e}"))?;
        self.active = None;
        self.native = true;
        Ok(())
    }

    /// The native player ended (stopped, crashed or finished).
    pub fn native_ended(&mut self) {
        self.native = false;
    }

    /// Release warm views whose time is up. Returns true when anything changed.
    pub fn evict_due(&mut self, host: &mut dyn ServiceHost, now: Instant) -> bool {
        let due: Vec<String> = self
            .warm
            .iter()
            .filter(|(_, w)| w.deadline.is_some_and(|deadline| deadline <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &due {
            match self.service(id) {
                Ok(svc) => {
                    self.destroy_recorded(host, &svc, now);
                }
                Err(_) => {
                    self.warm.remove(id);
                }
            }
        }
        !due.is_empty()
    }

    /// When the host should next call [`Hub::evict_due`]. `None`: nothing has a time limit, sleep.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.warm.values().filter_map(|w| w.deadline).min()
    }

    /// Release one parked view, for a host that sees memory running short: the one parked longest ago, but one in the
    /// middle of a sign-in or download ([`ServiceHost::busy`], or a page off the service's own site) only when no
    /// other can be. The place it was at is remembered. A close that fails is recorded and retried on its own, and
    /// the next view is tried. False when none could be released.
    pub fn release_oldest(&mut self, host: &mut dyn ServiceHost, now: Instant) -> bool {
        for svc in self.release_order(host) {
            if self.destroy(host, &svc, now).is_ok() {
                return true;
            }
        }
        false
    }

    /// A view navigated, or tried to, to a host off its allow-list. Returns true when new.
    pub fn note_off_list(&mut self, id: &str, url: &Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        self.off_list
            .entry(id.to_owned())
            .or_default()
            .insert(host.to_owned())
    }

    /// The hosts seen off each service's allow-list, for the host to keep across restarts.
    pub fn off_list(&self) -> &HashMap<String, BTreeSet<String>> {
        &self.off_list
    }

    /// Hosts noted in an earlier run. A service no longer in the registry is dropped.
    pub fn restore_off_list(&mut self, seen: HashMap<String, BTreeSet<String>>) {
        for (id, hosts) in seen {
            if self.registry.get(&id).is_some() {
                self.off_list.entry(id).or_default().extend(hosts);
            }
        }
    }

    /// The service a view label belongs to, when the host learns a view went away by itself
    /// (the user closed a popup window, the web process died).
    pub fn view_gone(&mut self, id: &str) {
        self.alive.remove(id);
        self.warm.remove(id);
        self.background.remove(id);
        if self.active.as_deref() == Some(id) {
            self.active = None;
        }
    }

    pub fn snapshot(&self, now: Instant) -> HubState {
        let services = self
            .registry
            .services
            .iter()
            .map(|svc| {
                let warm = self.warm.get(&svc.id);
                let status = if !self.alive.contains(&svc.id) {
                    Status::Absent
                } else if self.active.as_deref() == Some(svc.id.as_str()) {
                    Status::Active
                } else if warm.is_some() {
                    Status::Warm
                } else {
                    Status::Background
                };
                ServiceState {
                    id: svc.id.clone(),
                    status,
                    closes_in_seconds: warm
                        .filter(|_| status == Status::Warm)
                        .and_then(|w| w.deadline)
                        .map(|deadline| deadline.saturating_duration_since(now).as_secs()),
                    off_list_hosts: self
                        .off_list
                        .get(&svc.id)
                        .map(|h| h.iter().cloned().collect())
                        .unwrap_or_default(),
                    error: self.errors.get(&svc.id).cloned(),
                }
            })
            .collect();
        HubState {
            active: self.active.clone(),
            native_playing: self.native,
            services,
        }
    }

    /// Remembered (stripped) place of each service, for "recently opened".
    pub fn remembered(&self, id: &str) -> Option<&Url> {
        self.last_url.get(id)
    }

    // ---------------------------------------------------------------------------------------

    fn warm_for(&self, svc: &Service) -> Option<Duration> {
        svc.warm_seconds
            .map(Duration::from_secs)
            .or(self.warm_override)
            .or_else(|| svc.warm(&self.registry.defaults))
    }

    /// No cap unless the registry or a setting names one.
    fn max_warm(&self) -> usize {
        self.max_warm_override
            .or(self.registry.defaults.max_warm)
            .unwrap_or(usize::MAX)
    }

    /// The parked services that can be released, the first to go first.
    fn release_order(&self, host: &dyn ServiceHost) -> Vec<Service> {
        let mut order: Vec<(bool, Instant, Service)> = self
            .warm
            .iter()
            .filter(|(_, w)| !w.close_failed)
            .filter_map(|(id, w)| {
                let svc = self.service(id).ok()?;
                let half_way = host.busy(&svc)
                    || host
                        .current_url(&svc)
                        .is_some_and(|url| svc.place_url(&url).is_none());
                Some((half_way, w.parked_at, svc))
            })
            .collect();
        order.sort_by(|a, b| (a.0, a.1, &a.2.id).cmp(&(b.0, b.1, &b.2.id)));
        order.into_iter().map(|(_, _, svc)| svc).collect()
    }

    fn retire_others(
        &mut self,
        host: &mut dyn ServiceHost,
        opening: Option<&Service>,
        now: Instant,
    ) {
        let others: Vec<String> = self
            .alive
            .iter()
            .filter(|id| opening.is_none_or(|o| &o.id != *id))
            .cloned()
            .collect();
        for id in others {
            let Ok(svc) = self.service(&id) else {
                self.alive.remove(&id);
                continue;
            };
            if self.warm.contains_key(&id) {
                continue; // already parked: keep its deadline
            }
            match svc.background {
                Background::Close => {
                    self.destroy_recorded(host, &svc, now);
                }
                Background::PauseThenClose => self.park(host, &svc, now),
                Background::KeepPlaying => {
                    let exclusive = if opening.is_some() {
                        self.registry.defaults.exclusive_audio
                    } else {
                        ExclusiveAudio::Off // going Home never interrupts music
                    };
                    match exclusive {
                        ExclusiveAudio::Pause => self.park(host, &svc, now),
                        ExclusiveAudio::Close => {
                            self.destroy_recorded(host, &svc, now);
                        }
                        ExclusiveAudio::Off => self.keep_in_background(host, &svc, now),
                    }
                }
            }
        }
    }

    fn park(&mut self, host: &mut dyn ServiceHost, svc: &Service, now: Instant) {
        self.remember(host, svc);
        if host.request_pause(svc).is_err() || host.hide(svc).is_err() {
            self.destroy_recorded(host, svc, now);
            return;
        }
        self.background.remove(&svc.id);
        if self.active.as_deref() == Some(svc.id.as_str()) {
            self.active = None;
        }
        // Refused or failed, the view stays paused and hidden, which is safe to keep.
        host.suspend(svc).ok();
        // A limit too far off to be an instant is no limit.
        let deadline = self.warm_for(svc).and_then(|limit| now.checked_add(limit));
        self.warm.insert(
            svc.id.clone(),
            Warm {
                parked_at: now,
                deadline,
                close_failed: false,
            },
        );
    }

    fn keep_in_background(&mut self, host: &mut dyn ServiceHost, svc: &Service, now: Instant) {
        if host.hide(svc).is_err() {
            self.destroy_recorded(host, svc, now);
            return;
        }
        if self.active.as_deref() == Some(svc.id.as_str()) {
            self.active = None;
        }
        self.background.entry(svc.id.clone()).or_insert(now);
    }

    fn enforce_caps(&mut self, host: &mut dyn ServiceHost, now: Instant) {
        let max_warm = self.max_warm();
        let mut warm = Vec::new();
        if self.warm.len() > max_warm {
            warm = self.release_order(host);
            warm.truncate(warm.len().saturating_sub(max_warm));
        }
        let mut background: Vec<(Instant, String)> = self
            .background
            .iter()
            .map(|(id, since)| (*since, id.clone()))
            .collect();
        background.sort();
        let cut_bg = background.len().saturating_sub(MAX_BACKGROUND_AUDIO);
        let victims: Vec<String> = warm
            .into_iter()
            .map(|svc| svc.id)
            .chain(background.into_iter().take(cut_bg).map(|(_, id)| id))
            .collect();
        for id in victims {
            if let Ok(svc) = self.service(&id) {
                self.destroy_recorded(host, &svc, now);
            }
        }
    }

    fn destroy(
        &mut self,
        host: &mut dyn ServiceHost,
        svc: &Service,
        now: Instant,
    ) -> Result<(), String> {
        if host.exists(svc) {
            self.remember(host, svc);
            if let Err(e) = host.close(svc) {
                // The view is kept for a retry, parked like any other; a failure to do that is folded into the message.
                let mut message = format!("close failed, will retry: {e}");
                for failure in [host.request_pause(svc), host.hide(svc), host.suspend(svc)]
                    .into_iter()
                    .filter_map(Result::err)
                {
                    message = format!("{message}; then {failure}");
                }
                if self.active.as_deref() == Some(svc.id.as_str()) {
                    self.active = None;
                }
                self.background.remove(&svc.id);
                let parked_at = self.warm.get(&svc.id).map_or(now, |w| w.parked_at);
                self.warm.insert(
                    svc.id.clone(),
                    Warm {
                        parked_at,
                        deadline: Some(now + CLOSE_RETRY),
                        close_failed: true,
                    },
                );
                self.errors.insert(svc.id.clone(), message.clone());
                return Err(message);
            }
        }
        self.alive.remove(&svc.id);
        self.warm.remove(&svc.id);
        self.background.remove(&svc.id);
        self.errors.remove(&svc.id);
        if self.active.as_deref() == Some(svc.id.as_str()) {
            self.active = None;
        }
        Ok(())
    }

    /// Destroy as part of the model's own bookkeeping. A failed close is already recorded in `errors` and scheduled
    /// for retry by [`Hub::destroy`], which is where the error is reported; the caller has nothing more to do with it.
    fn destroy_recorded(&mut self, host: &mut dyn ServiceHost, svc: &Service, now: Instant) {
        match self.destroy(host, svc, now) {
            Ok(()) => {}
            Err(_recorded_in_errors) => {}
        }
    }

    fn remember(&mut self, host: &dyn ServiceHost, svc: &Service) {
        if let Some(url) = host.current_url(svc)
            && let Some(safe) = svc.place_url(&url)
        {
            self.last_url.insert(svc.id.clone(), safe);
        }
    }
}

/// Recently-opened bookkeeping helper: a title page URL worth recording, already stripped.
pub fn recordable(svc: &Service, url: &Url) -> Option<Url> {
    let safe = svc.safe_url(url)?;
    svc.is_title_page(&safe).then_some(safe)
}

/// Debug view of which views exist, for tests and diagnostics.
pub fn describe(state: &HubState) -> BTreeMap<String, Status> {
    state
        .services
        .iter()
        .map(|s| (s.id.clone(), s.status))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const FIXTURE: &str = include_str!("../tests/fixtures/services.json");

    #[derive(Default)]
    struct FakeHost {
        views: HashSet<String>,
        visible: Option<String>,
        log: Vec<String>,
        fail_close: HashSet<String>,
        fail_suspend: bool,
        busy: HashSet<String>,
        fail_create: HashSet<String>,
        native: bool,
    }

    impl ServiceHost for FakeHost {
        fn create(&mut self, svc: &Service, url: &Url) -> Result<(), String> {
            if self.fail_create.contains(&svc.id) {
                return Err("boom".into());
            }
            self.log.push(format!("create {} {}", svc.id, url));
            self.views.insert(svc.id.clone());
            self.visible = Some(svc.id.clone());
            Ok(())
        }
        fn exists(&self, svc: &Service) -> bool {
            self.views.contains(&svc.id)
        }
        fn show(&mut self, svc: &Service, _url: Option<&Url>) -> Result<(), String> {
            self.log.push(format!("show {}", svc.id));
            self.visible = Some(svc.id.clone());
            Ok(())
        }
        fn hide(&mut self, svc: &Service) -> Result<(), String> {
            self.log.push(format!("hide {}", svc.id));
            if self.visible.as_deref() == Some(svc.id.as_str()) {
                self.visible = None;
            }
            Ok(())
        }
        fn request_pause(&mut self, svc: &Service) -> Result<(), String> {
            self.log.push(format!("pause {}", svc.id));
            Ok(())
        }
        fn suspend(&mut self, svc: &Service) -> Result<(), String> {
            if self.fail_suspend {
                return Err("refused".into());
            }
            self.log.push(format!("suspend {}", svc.id));
            Ok(())
        }
        fn busy(&self, svc: &Service) -> bool {
            self.busy.contains(&svc.id)
        }
        fn close(&mut self, svc: &Service) -> Result<(), String> {
            if self.fail_close.contains(&svc.id) {
                return Err("stuck".into());
            }
            self.log.push(format!("close {}", svc.id));
            self.views.remove(&svc.id);
            Ok(())
        }
        fn current_url(&self, svc: &Service) -> Option<Url> {
            self.views.contains(&svc.id).then(|| {
                Url::parse(&format!("https://www.{}.com/watch/1?token=x", svc.id)).unwrap()
            })
        }
        fn stop_native(&mut self) -> Result<(), String> {
            self.native = false;
            self.log.push("stop-native".into());
            Ok(())
        }
    }

    fn hub() -> Hub {
        Hub::new(Registry::parse(FIXTURE).unwrap())
    }

    // rk-test: pure
    #[test]
    fn an_external_service_is_refused_a_target_off_its_allow_list() {
        let json = FIXTURE.replacen(r#""backend": "embedded""#, r#""backend": "external""#, 1);
        let mut h = Hub::new(Registry::parse(&json).unwrap());
        let mut host = FakeHost::default();
        let off = Url::parse("https://elsewhere.example/").unwrap();
        assert!(
            h.open(&mut host, "netflix", Some(off), Instant::now())
                .is_err()
        );
        assert!(matches!(
            h.open(&mut host, "netflix", None, Instant::now()),
            Ok(Opened::External)
        ));
    }

    // rk-test: pure
    #[test]
    fn nothing_exists_until_opened() {
        let h = hub();
        let s = h.snapshot(Instant::now());
        assert!(s.services.iter().all(|x| x.status == Status::Absent));
        assert!(h.next_deadline().is_none());
    }

    // rk-test: pure
    #[test]
    fn switching_parks_then_evicts() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t0 = Instant::now();
        h.open(&mut host, "netflix", None, t0).unwrap();
        h.open(&mut host, "prime", None, t0).unwrap();
        let s = describe(&h.snapshot(t0));
        assert_eq!(s["netflix"], Status::Warm);
        assert_eq!(s["prime"], Status::Active);
        assert!(host.log.contains(&"pause netflix".to_string()));
        // Deadline passes: netflix is released.
        let later = t0 + Duration::from_secs(121);
        assert!(h.evict_due(&mut host, later));
        assert_eq!(describe(&h.snapshot(later))["netflix"], Status::Absent);
        assert!(!host.views.contains("netflix"));
    }

    // rk-test: pure
    #[test]
    fn warm_cap_is_one_by_default() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "netflix", None, t).unwrap();
        h.open(&mut host, "prime", None, t + Duration::from_secs(1))
            .unwrap();
        h.open(&mut host, "hotstar", None, t + Duration::from_secs(2))
            .unwrap();
        let s = describe(&h.snapshot(t));
        assert_eq!(s["netflix"], Status::Absent);
        assert_eq!(s["prime"], Status::Warm);
        assert_eq!(s["hotstar"], Status::Active);
        assert_eq!(host.views.len(), 2);
    }

    fn untimed(defaults: &str) -> Hub {
        let json = format!(
            r#"{{"defaults":{{{defaults}}},"services":[
            {{"id":"a","name":"A","home":"https://a.com/","allow":["a.com"]}},
            {{"id":"b","name":"B","home":"https://b.com/","allow":["b.com"]}},
            {{"id":"c","name":"C","home":"https://c.com/","allow":["c.com"]}},
            {{"id":"d","name":"D","home":"https://d.com/","allow":["d.com"]}},
            {{"id":"m","name":"M","home":"https://m.com/","allow":["m.com"],"background":"keep-playing"}}]}}"#
        );
        Hub::new(Registry::parse(&json).unwrap())
    }

    // rk-test: pure
    #[test]
    fn a_parked_view_is_frozen_and_without_a_limit_it_stays() {
        let mut h = untimed("");
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "a", None, t).unwrap();
        h.open(&mut host, "b", None, t).unwrap();
        let at = |log: &[String], line: &str| log.iter().position(|l| l == line).unwrap();
        assert!(at(&host.log, "pause a") < at(&host.log, "hide a"));
        assert!(at(&host.log, "hide a") < at(&host.log, "suspend a"));
        assert_eq!(h.next_deadline(), None);
        assert!(!h.evict_due(&mut host, t + Duration::from_secs(86_400)));
        assert_eq!(h.snapshot(t).services[0].closes_in_seconds, None);
        h.open(&mut host, "a", None, t).unwrap();
        assert!(host.log.contains(&"show a".to_string()));
        // No cap is named, so all stay.
        h.open(&mut host, "c", None, t).unwrap();
        h.open(&mut host, "d", None, t).unwrap();
        assert_eq!(host.views.len(), 4);
    }

    // rk-test: pure
    #[test]
    fn a_paused_music_service_is_frozen_and_a_refusal_keeps_the_view() {
        let mut h = untimed("");
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "m", None, t).unwrap();
        h.open(&mut host, "a", None, t).unwrap();
        assert_eq!(describe(&h.snapshot(t))["m"], Status::Warm);
        assert!(host.log.contains(&"suspend m".to_string()));
        host.fail_suspend = true;
        h.open(&mut host, "m", None, t).unwrap();
        assert_eq!(describe(&h.snapshot(t))["a"], Status::Warm);
        assert!(host.views.contains("a"));
    }

    // rk-test: pure
    #[test]
    fn the_cap_and_a_host_short_of_memory_release_the_oldest() {
        let mut h = untimed(r#""maxWarm":3"#);
        let mut host = FakeHost::default();
        let t = Instant::now();
        for (second, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            h.open(&mut host, id, None, t + Duration::from_secs(second as u64))
                .unwrap();
        }
        assert_eq!(host.views.len(), 4, "three parked and one shown");
        assert!(h.release_oldest(&mut host, t));
        assert!(!host.views.contains("a") && host.views.contains("b"));
        assert_eq!(describe(&h.snapshot(t))["a"], Status::Absent);
        assert!(h.release_oldest(&mut host, t) && h.release_oldest(&mut host, t));
        assert!(!h.release_oldest(&mut host, t));
        assert!(host.views.contains("d"));
    }

    // rk-test: pure
    #[test]
    fn a_sign_in_is_released_last_and_a_stuck_close_stands_in_nobodys_way() {
        let mut h = untimed("");
        let mut host = FakeHost::default();
        let t = Instant::now();
        for (second, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            h.open(&mut host, id, None, t + Duration::from_secs(second as u64))
                .unwrap();
        }
        host.busy.insert("a".into());
        host.fail_close.insert("b".into());
        // b will not close and a is signing in: c goes, then a, and b is left to its retries.
        assert!(h.release_oldest(&mut host, t));
        assert!(!host.views.contains("c") && host.views.contains("a"));
        assert!(h.release_oldest(&mut host, t));
        assert!(!host.views.contains("a"));
        assert!(!h.release_oldest(&mut host, t));
        assert!(host.views.contains("b"));
    }

    // rk-test: pure
    #[test]
    fn a_limit_too_far_off_is_no_limit() {
        let mut h = untimed(&format!(r#""warmSeconds":{}"#, u64::MAX));
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "a", None, t).unwrap();
        h.open(&mut host, "b", None, t).unwrap();
        assert_eq!(h.next_deadline(), None);
    }

    // rk-test: pure
    #[test]
    fn music_keeps_playing_on_home_and_pauses_for_another_service() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "soundcloud", None, t).unwrap();
        h.show_home(&mut host, t);
        assert_eq!(describe(&h.snapshot(t))["soundcloud"], Status::Background);
        assert!(!host.log.contains(&"pause soundcloud".to_string()));
        // exclusiveAudio "pause" (the default): music is paused and parked for a video service.
        h.open(&mut host, "netflix", None, t).unwrap();
        assert_eq!(describe(&h.snapshot(t))["soundcloud"], Status::Warm);
        assert!(host.log.contains(&"pause soundcloud".to_string()));
    }

    // rk-test: pure
    #[test]
    fn failed_open_changes_nothing_else() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "netflix", None, t).unwrap();
        host.fail_create.insert("prime".into());
        assert!(h.open(&mut host, "prime", None, t).is_err());
        let s = h.snapshot(t);
        assert_eq!(s.active.as_deref(), Some("netflix"));
        assert_eq!(describe(&s)["netflix"], Status::Active);
    }

    // rk-test: pure
    #[test]
    fn failed_close_is_retried_and_reported() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "netflix", None, t).unwrap();
        host.fail_close.insert("netflix".into());
        assert!(h.close(&mut host, "netflix", t).is_err());
        let s = h.snapshot(t);
        assert!(
            s.services
                .iter()
                .any(|x| x.id == "netflix" && x.error.is_some())
        );
        assert_eq!(h.next_deadline(), Some(t + CLOSE_RETRY));
        host.fail_close.clear();
        h.evict_due(&mut host, t + CLOSE_RETRY);
        assert_eq!(describe(&h.snapshot(t))["netflix"], Status::Absent);
    }

    // rk-test: pure
    #[test]
    fn native_grant_closes_every_view_and_service_open_stops_native() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "soundcloud", None, t).unwrap();
        h.show_home(&mut host, t);
        h.grant_native(&mut host, t).unwrap();
        assert!(host.views.is_empty());
        assert!(h.native_playing());
        host.native = true;
        h.open(&mut host, "netflix", None, t).unwrap();
        assert!(!h.native_playing());
        assert!(host.log.contains(&"stop-native".to_string()));
    }

    // rk-test: pure
    #[test]
    fn native_grant_refused_when_a_view_will_not_close() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "netflix", None, t).unwrap();
        host.fail_close.insert("netflix".into());
        assert!(h.grant_native(&mut host, t).is_err());
        assert!(!h.native_playing());
    }

    // rk-test: pure
    #[test]
    fn remembered_url_is_stripped() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let t = Instant::now();
        h.open(&mut host, "netflix", None, t).unwrap();
        h.close(&mut host, "netflix", t).unwrap();
        assert_eq!(
            h.remembered("netflix").map(Url::as_str),
            Some("https://www.netflix.com/watch/1")
        );
    }

    const GOOGLE_SIGN_IN: &str = "https://accounts.google.com/v3/signin/challenge/pwd";

    fn signing_in() -> Hub {
        let json = r#"{"defaults":{},"groups":{"google":["google.com"]},"services":[
            {"id":"youtube","name":"YouTube","home":"https://www.youtube.com/",
             "allow":["youtube.com","@google"],"keepQuery":["v"],"watchUrlPattern":"/watch"},
            {"id":"youtube-music","name":"YouTube Music","home":"https://music.youtube.com/",
             "allow":["youtube.com","@google"]}]}"#;
        Hub::new(Registry::parse(json).unwrap())
    }

    /// One view and the page it is on.
    struct MemoryView {
        url: Url,
    }

    /// A host that lives in memory: the views that exist and the page each is on.
    #[derive(Default)]
    struct MemoryHost {
        views: std::collections::HashMap<String, MemoryView>,
    }

    impl ServiceHost for MemoryHost {
        fn create(&mut self, svc: &Service, url: &Url) -> Result<(), String> {
            let view = MemoryView { url: url.clone() };
            self.views.insert(svc.id.clone(), view);
            Ok(())
        }
        fn exists(&self, svc: &Service) -> bool {
            self.views.contains_key(&svc.id)
        }
        fn show(&mut self, svc: &Service, url: Option<&Url>) -> Result<(), String> {
            let view = self.views.get_mut(&svc.id).ok_or("no view")?;
            if let Some(url) = url {
                view.url = url.clone();
            }
            Ok(())
        }
        fn hide(&mut self, _svc: &Service) -> Result<(), String> {
            Ok(())
        }
        fn request_pause(&mut self, _svc: &Service) -> Result<(), String> {
            Ok(())
        }
        fn close(&mut self, svc: &Service) -> Result<(), String> {
            self.views.remove(&svc.id);
            Ok(())
        }
        fn current_url(&self, svc: &Service) -> Option<Url> {
            self.views.get(&svc.id).map(|view| view.url.clone())
        }
        fn stop_native(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    /// Opens `id`, lets its page move to `address`, and closes it.
    fn leave_at(h: &mut Hub, host: &mut MemoryHost, id: &str, address: &str) {
        h.open(host, id, None, Instant::now()).unwrap();
        host.views.get_mut(id).unwrap().url = Url::parse(address).unwrap();
        h.close(host, id, Instant::now()).unwrap();
    }

    /// Where `id` opens now.
    fn returns_to(h: &mut Hub, host: &mut MemoryHost, id: &str) -> String {
        h.open(host, id, None, Instant::now()).unwrap();
        host.views[id].url.to_string()
    }

    // rk-test: pure
    #[test]
    fn a_sign_in_left_half_way_opens_the_service_at_home() {
        let (mut h, mut host) = (signing_in(), MemoryHost::default());
        let half_way = format!("{GOOGLE_SIGN_IN}?TL=x");
        leave_at(&mut h, &mut host, "youtube", &half_way);
        assert_eq!(
            returns_to(&mut h, &mut host, "youtube"),
            "https://www.youtube.com/"
        );
    }

    // rk-test: pure
    #[test]
    fn a_sign_in_page_does_not_replace_the_place_before_it() {
        let (mut h, mut host) = (signing_in(), MemoryHost::default());
        let watching = "https://www.youtube.com/watch?v=a";
        leave_at(&mut h, &mut host, "youtube", watching);
        leave_at(&mut h, &mut host, "youtube", GOOGLE_SIGN_IN);
        assert_eq!(returns_to(&mut h, &mut host, "youtube"), watching);
    }

    // rk-test: pure
    #[test]
    fn a_saved_sign_in_page_is_dropped_at_startup() {
        let mut h = signing_in();
        let saved = Url::parse(GOOGLE_SIGN_IN).unwrap();
        h.restore_last_urls([("youtube".to_owned(), saved)]);
        assert_eq!(h.remembered("youtube"), None);
    }

    // rk-test: pure
    #[test]
    fn each_service_remembers_pages_of_its_own_site() {
        let (mut h, mut host) = (signing_in(), MemoryHost::default());
        let video = "https://www.youtube.com/feed/subscriptions";
        let music = "https://music.youtube.com/library";
        leave_at(&mut h, &mut host, "youtube", video);
        leave_at(&mut h, &mut host, "youtube-music", music);
        assert_eq!(h.remembered("youtube").map(Url::as_str), Some(video));
        assert_eq!(h.remembered("youtube-music").map(Url::as_str), Some(music));
    }

    // rk-test: pure
    #[test]
    fn search_target_must_be_on_list() {
        let mut h = hub();
        let mut host = FakeHost::default();
        let bad = Url::parse("https://evil.example/").unwrap();
        assert!(
            h.open(&mut host, "netflix", Some(bad), Instant::now())
                .is_err()
        );
    }

    // rk-test: pure
    #[test]
    fn off_list_hosts_outlive_a_restart_without_their_paths() {
        let mut first = hub();
        let sign_in = Url::parse("https://login.example.org/callback?token=secret").unwrap();
        assert!(first.note_off_list("netflix", &sign_in));
        let mut saved = first.off_list().clone();
        assert!(!format!("{saved:?}").contains("secret"));
        saved.insert("gone".into(), BTreeSet::from(["x.example".into()]));

        let mut next = hub();
        next.restore_off_list(saved);
        assert!(!next.note_off_list("netflix", &sign_in));
        assert!(!next.off_list().contains_key("gone"));
    }

    // rk-test: pure
    #[test]
    fn navigation_policy_override_defaults_to_registry_and_resets_cleanly() {
        let mut h = hub();
        let default_policy = h.registry().defaults.navigation_policy;
        assert_eq!(h.navigation_policy(), default_policy);
        let toggled = match default_policy {
            NavigationPolicy::Enforce => NavigationPolicy::Log,
            NavigationPolicy::Log => NavigationPolicy::Enforce,
        };
        assert_eq!(h.set_navigation_policy_override(Some(toggled)), toggled);
        assert_eq!(h.navigation_policy(), toggled);
        assert_eq!(h.set_navigation_policy_override(None), default_policy);
        assert_eq!(h.navigation_policy(), default_policy);
    }
}
