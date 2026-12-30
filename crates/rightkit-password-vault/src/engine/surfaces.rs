//! The window and the browser extension each have their own lock over the one set of keys.
//!
//! The keys are held while the window is open or one extension session is, and dropped when neither is. A surface is
//! opened only by verifying the person, never because keys are there. A session is a random token given to one browser;
//! only its digest is kept here, and it ends when the browser stops asking. A locked extension is opened by a device
//! unlock in its pop-up, or by the master password typed into the app's window, never into the browser.

use std::cell::RefCell;
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::*;

/// How long an extension session lives without a request, unless the extension keeps unlocked. The extension asks about
/// once a minute while its browser runs.
pub const SESSION_LEASE: Duration = Duration::from_secs(3 * 60);

const MAX_SESSIONS: usize = 8;

/// How long the window may answer a locked extension that asked to be opened there.
pub const ASK_LIFE: Duration = Duration::from_secs(2 * 60);
const MAX_ASKS: usize = 4;

/// What the pop-up may ask of the engine, all of it under its own session.
pub(super) const POPUP_METHODS: &[&str] = &[
    "vault.status",
    "vault.unlock_device",
    "vault.lock",
    "vault.search",
    "vault.get",
    "vault.reveal",
    "vault.totp",
    "vault.edit",
    "vault.generate",
    "vault.save",
    "vault.collections",
    "vault.defaults.get",
    "vault.keep_unlocked",
    "vault.keep_unlocked.set",
    "vault.extension.ask",
];

/// What needs no key, so a closed surface may still ask it.
const NO_KEY_METHODS: &[&str] = &[
    "vault.generate",
    "vault.generate.passphrase",
    "vault.generate.username",
    "vault.generate.pin",
    "vault.templates",
    "vault.forms",
    "vault.form",
];

/// Answered in every state; each checks its own caller.
const ALWAYS_METHODS: &[&str] = &[
    "vault.status",
    "vault.create",
    "vault.unlock",
    "vault.lock",
    "vault.extension.ask",
    "vault.extension.unlock",
    "vault.extension.refuse",
    "vault.extension.decide",
];

type SessionDigest = [u8; 32];

/// The extension request this thread is serving. None: the window, the command line or an agent.
#[derive(Clone)]
pub(super) struct Serving {
    /// The paired key the request was signed with. The native host's calls carry none.
    pub(super) browser: Option<String>,
    /// What the native host says started it: the browser family and the extension id.
    pub(super) host: Option<String>,
    /// The browser's pairing code, which the person compares with what the window shows.
    pub(super) code: Option<String>,
    pub(super) session: Option<SessionDigest>,
}

thread_local! {
    static SERVING: RefCell<Option<Serving>> = const { RefCell::new(None) };
}

struct Restore(Option<Serving>);

impl Drop for Restore {
    fn drop(&mut self) {
        let before = self.0.take();
        SERVING.with(|serving| *serving.borrow_mut() = before);
    }
}

pub(super) fn serving<R>(who: Serving, f: impl FnOnce() -> R) -> R {
    let _restore = Restore(SERVING.with(|serving| serving.borrow_mut().replace(who)));
    f()
}

pub(super) fn serving_now() -> Option<Serving> {
    SERVING.with(|serving| serving.borrow().clone())
}

/// The engine's own work that reaches the vault for as long as the keys are held, whichever surface holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineUse {
    Sync,
    AutofillCopy,
    Backup,
}

thread_local! {
    static OWN: std::cell::Cell<Option<EngineUse>> = const { std::cell::Cell::new(None) };
}

struct Disown(Option<EngineUse>);

impl Drop for Disown {
    fn drop(&mut self) {
        OWN.with(|own| own.set(self.0));
    }
}

pub(super) fn own<R>(what: EngineUse, f: impl FnOnce() -> R) -> R {
    let _before = Disown(OWN.with(|own| own.replace(Some(what))));
    f()
}

/// `f` with no claim to the engine's own access, on a thread that has one.
pub(super) fn disown<R>(f: impl FnOnce() -> R) -> R {
    let _before = Disown(OWN.with(|own| own.replace(None)));
    f()
}

pub(super) fn owns() -> bool {
    OWN.with(|own| own.get().is_some())
}

pub(super) fn digest_of(token: &str) -> SessionDigest {
    Sha256::digest(token.as_bytes()).into()
}

/// 256 random bits as text.
fn random_token() -> JobResult<String> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| vault_error(Error::Random))?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

/// One setting for this computer for each surface.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Keep {
    pub(super) window: bool,
    pub(super) extension: bool,
}

impl Keep {
    fn from_bits(bits: u8) -> Keep {
        Keep {
            window: bits & 1 != 0,
            extension: bits & 2 != 0,
        }
    }

    fn bits(self) -> u8 {
        u8::from(self.window) | (u8::from(self.extension) << 1)
    }
}

struct Session {
    digest: SessionDigest,
    browser: String,
    host: String,
    code: String,
    seen: Instant,
}

/// A locked extension waiting for the master password in the window. `digest` is of the token it was given.
struct Ask {
    request: String,
    digest: SessionDigest,
    browser: String,
    host: String,
    code: String,
    refused: bool,
    at: Instant,
}

#[derive(Default)]
pub(super) struct Surfaces {
    /// When the window was opened. None: it is locked.
    window: Option<Instant>,
    sessions: Vec<Session>,
    /// Kept apart from the sessions: an extension asks while everything is locked.
    asks: Vec<Ask>,
    pub(super) keep: Keep,
}

impl Surfaces {
    pub(super) fn kept(bits: Option<u8>) -> Surfaces {
        Surfaces {
            keep: bits.map(Keep::from_bits).unwrap_or_default(),
            ..Surfaces::default()
        }
    }

    pub(super) fn open_window(&mut self) {
        self.window = Some(Instant::now());
    }

    pub(super) fn close_all_surfaces(&mut self) {
        self.window = None;
        self.sessions.clear();
    }

    pub(super) fn any(&self) -> bool {
        self.window.is_some() || !self.sessions.is_empty()
    }

    fn prune(&mut self, now: Instant) {
        if !self.keep.extension {
            self.sessions
                .retain(|s| now.saturating_duration_since(s.seen) < SESSION_LEASE);
        }
    }

    /// Whether the asking surface is open. A session that is asked about counts as seen.
    pub(super) fn admits(&mut self, who: Option<&Serving>, now: Instant) -> bool {
        let Some(who) = who else {
            return self.window.is_some();
        };
        self.prune(now);
        let Some(digest) = who.session else {
            return false;
        };
        let found = self
            .sessions
            .iter_mut()
            .find(|s| s.digest == digest && who.browser.as_ref().is_none_or(|b| *b == s.browser));
        found.map(|s| s.seen = now).is_some()
    }

    fn insert(
        &mut self,
        digest: SessionDigest,
        browser: &str,
        host: &str,
        code: &str,
        now: Instant,
    ) {
        self.drop_browser(browser);
        if self.sessions.len() >= MAX_SESSIONS {
            self.sessions.remove(0);
        }
        self.sessions.push(Session {
            digest,
            browser: browser.to_string(),
            host: host.to_string(),
            code: code.to_string(),
            seen: now,
        });
    }

    /// A new session for `browser`, in place of any it had.
    pub(super) fn add(
        &mut self,
        browser: &str,
        host: &str,
        code: &str,
        now: Instant,
    ) -> JobResult<String> {
        let token = random_token()?;
        self.insert(digest_of(&token), browser, host, code, now);
        Ok(token)
    }

    /// Whether `browser`, started the same way, had a session.
    fn has_browser(&self, browser: &str, host: &str) -> bool {
        self.sessions
            .iter()
            .any(|s| s.browser == browser && s.host == host)
    }

    /// Ends the browser's sessions and what it is waiting for.
    pub(super) fn drop_browser(&mut self, browser: &str) {
        self.sessions.retain(|s| s.browser != browser);
        self.asks.retain(|a| a.browser != browser);
    }

    fn prune_asks(&mut self, now: Instant) {
        self.asks
            .retain(|a| now.saturating_duration_since(a.at) < ASK_LIFE);
    }

    /// The request this very session made, if it still stands.
    fn asked_by(&mut self, who: &Serving, now: Instant) -> Option<&Ask> {
        self.prune_asks(now);
        let digest = who.session?;
        self.asks
            .iter()
            .find(|a| a.digest == digest && who.browser.as_ref() == Some(&a.browser))
    }

    /// Where the asking extension stands: `open`, `waiting` or `refused`. A first ask also answers the token that
    /// will be its session if the person agrees.
    fn ask(&mut self, who: &Serving, now: Instant) -> JobResult<(&'static str, Option<String>)> {
        if self.admits(Some(who), now) {
            return Ok(("open", None));
        }
        if let Some(ask) = self.asked_by(who, now) {
            let at = if ask.refused { "refused" } else { "waiting" };
            return Ok((at, None));
        }
        let (Some(browser), Some(host), Some(code)) = (&who.browser, &who.host, &who.code) else {
            return Err(forbidden("only the pop-up may ask to be unlocked"));
        };
        let token = random_token()?;
        let request = random_token()?;
        self.asks.retain(|a| a.browser != *browser);
        if self.asks.len() >= MAX_ASKS {
            self.asks.remove(0);
        }
        self.asks.push(Ask {
            request,
            digest: digest_of(&token),
            browser: browser.clone(),
            host: host.clone(),
            code: code.clone(),
            refused: false,
            at: now,
        });
        Ok(("waiting", Some(token)))
    }

    /// The requests the window has still to answer. Nothing here opens anything.
    fn waiting(&mut self, now: Instant) -> Vec<Value> {
        self.prune_asks(now);
        self.asks
            .iter()
            .filter(|a| !a.refused)
            .map(|a| {
                let left = ASK_LIFE.saturating_sub(now.saturating_duration_since(a.at));
                json!({
                    "request": a.request,
                    "browser": a.host.split(' ').next().unwrap_or_default(),
                    "code": a.code,
                    "expires_in": left.as_secs(),
                })
            })
            .collect()
    }

    fn pending(&mut self, request: &str, now: Instant) -> JobResult<&mut Ask> {
        self.prune_asks(now);
        self.asks
            .iter_mut()
            .find(|a| a.request == request && !a.refused)
            .ok_or_else(|| refuse("not_found", "that request is no longer waiting"))
    }

    pub(super) fn is_anothers(&self, browser: &str, token: &str) -> bool {
        let digest = digest_of(token);
        let sessions = self.sessions.iter().map(|s| (&s.digest, &s.browser));
        let asks = self.asks.iter().map(|a| (&a.digest, &a.browser));
        sessions
            .chain(asks)
            .any(|(known, owner)| *known == digest && owner != browser)
    }
}

pub(super) fn state(surfaces: &Mutex<Surfaces>) -> MutexGuard<'_, Surfaces> {
    surfaces.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keys that are gone leave nothing open.
pub(super) fn reconcile(surfaces: &Mutex<Surfaces>, vault: Option<&Vault>) {
    if !vault.is_some_and(Vault::is_unlocked) {
        state(surfaces).close_all_surfaces();
    }
}

impl VaultCommands {
    /// Refuses a closed surface what needs the keys, as a locked vault would.
    pub(super) fn admit(
        &self,
        caller: &Caller<'_>,
        slot: &Option<Vault>,
        method: &str,
    ) -> JobResult<()> {
        if ALWAYS_METHODS.contains(&method)
            || (caller.channel != Channel::Extension && NO_KEY_METHODS.contains(&method))
        {
            return Ok(());
        }
        let who = serving_now();
        let held = slot.as_ref().is_some_and(Vault::is_unlocked);
        if !state(&self.surfaces).admits(who.as_ref(), Instant::now()) && (held || who.is_some()) {
            return Err(vault_error(Error::Locked));
        }
        Ok(())
    }

    /// `status`, told from the asking surface.
    pub(super) fn surface_status(
        &self,
        slot: &Option<Vault>,
        out: &mut Map<String, Value>,
    ) -> JobResult<()> {
        let held = slot.as_ref().is_some_and(Vault::is_unlocked);
        let who = serving_now();
        let now = Instant::now();
        let mut surfaces = state(&self.surfaces);
        let mut open = surfaces.admits(who.as_ref(), now);
        let keep = surfaces.keep;
        let waiting = who
            .as_ref()
            .is_some_and(|who| surfaces.asked_by(who, now).is_some_and(|a| !a.refused));
        let own_code = who.as_ref().and_then(|who| who.code.clone());
        match who {
            None => {
                out.insert(
                    "keep_unlocked".into(),
                    json!({ "window": keep.window, "extension": keep.extension }),
                );
            }
            Some(who) => {
                // A browser that restarted lost its token: the same paired key, started the same way, gets a new one.
                if let (Some(browser), Some(host), Some(code)) = (who.browser, who.host, who.code) {
                    if !open
                        && !waiting
                        && held
                        && keep.extension
                        && surfaces.has_browser(&browser, &host)
                    {
                        let token = surfaces.add(&browser, &host, &code, now)?;
                        out.insert("session".into(), Value::String(token));
                        open = true;
                    }
                }
                out.insert("waiting".into(), Value::Bool(waiting));
                if let Some(code) = own_code {
                    out.insert("code".into(), Value::String(code));
                }
                out.insert(
                    "keep_unlocked".into(),
                    json!({ "extension": keep.extension }),
                );
            }
        }
        out.insert("unlocked".into(), Value::Bool(held && open));
        Ok(())
    }

    /// Adds what the window has to answer to its status. A locked window also has the one-time codes, cards and
    /// addresses an open extension waits for, told by browser, site and kind only.
    pub(super) fn add_extension_requests(&self, status: &mut Value) {
        let now_at = Instant::now();
        let asked = self
            .owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extension_waits(now());
        let mut surfaces = state(&self.surfaces);
        let waiting = surfaces.waiting(now_at);
        let locked = !surfaces.admits(None, now_at);
        surfaces.prune(now_at);
        let approvals: Vec<Value> = asked
            .into_iter()
            .filter(|_| locked)
            .filter_map(|r| {
                let session = surfaces.sessions.iter().find(|s| s.digest == r.session)?;
                Some(json!({
                    "request": r.id,
                    "browser": session.host.split(' ').next().unwrap_or_default(),
                    "code": session.code,
                    "site": r.site,
                    "kind": r.kind,
                    "expires_in": r.expires_in,
                }))
            })
            .collect();
        if let Some(map) = status.as_object_mut() {
            map.insert("extension_requests".into(), Value::Array(waiting));
            map.insert("extension_approvals".into(), Value::Array(approvals));
            // Why recovery and joining wait: that one is open, not which or how many.
            let open = !surfaces.sessions.is_empty();
            map.insert("extension_open".into(), Value::Bool(open));
        }
    }

    /// `vault.extension.decide {request, approve}`: the window's answer to what an open extension session waits for.
    pub(super) fn decide_extension(
        &self,
        caller: &Caller<'_>,
        slot: &Option<Vault>,
        params: &Value,
    ) -> JobResult<Value> {
        if caller.channel != Channel::Window || serving_now().is_some() {
            return Err(forbidden("only the window may answer the browser"));
        }
        if !slot.as_ref().is_some_and(Vault::is_unlocked) {
            return Err(vault_error(Error::Locked));
        }
        let request = text(params, "request")?;
        let approve = params
            .get("approve")
            .and_then(Value::as_bool)
            .ok_or_else(|| refuse("invalid", "`approve` must be true or false"))?;
        let open: Vec<SessionDigest> = {
            let mut surfaces = state(&self.surfaces);
            surfaces.prune(Instant::now());
            surfaces.sessions.iter().map(|s| s.digest).collect()
        };
        self.owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .decide_from_extension(request, approve, &open, now())?;
        Ok(json!({ "approved": approve }))
    }

    /// `vault.extension.ask`: a locked pop-up asks for the master password to be typed in the app's window.
    pub(super) fn ask_extension(&self, slot: &Option<Vault>) -> JobResult<Value> {
        let who =
            serving_now().ok_or_else(|| forbidden("only the pop-up may ask to be unlocked"))?;
        if slot.is_none() {
            return Err(vault_error(Error::NotFound));
        }
        let (at, token) = state(&self.surfaces).ask(&who, Instant::now())?;
        Ok(match token {
            Some(token) => json!({ "state": at, "code": who.code, "session": token }),
            None => json!({ "state": at, "code": who.code }),
        })
    }

    /// `vault.extension.unlock` and `vault.extension.refuse`, from the window, open or locked. The password is checked
    /// as `vault.unlock` checks it, and opens the session that asked and nothing else.
    pub(super) fn answer_extension(
        &self,
        caller: &Caller<'_>,
        slot: &mut Option<Vault>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        if caller.channel != Channel::Window || serving_now().is_some() {
            return Err(forbidden("only the window may answer the browser"));
        }
        let request = text(params, "request")?;
        let now = Instant::now();
        if method == "vault.extension.refuse" {
            state(&self.surfaces).pending(request, now)?.refused = true;
            return Ok(json!({}));
        }
        let (digest, browser, host, code) = {
            let mut surfaces = state(&self.surfaces);
            let ask = surfaces.pending(request, now)?;
            let (browser, host) = (ask.browser.clone(), ask.host.clone());
            (ask.digest, browser, host, ask.code.clone())
        };
        let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
        vault
            .unlock(text(params, "password")?)
            .map_err(vault_error)?;
        self.attach_index(vault);
        state(&self.surfaces).insert(digest, &browser, &host, &code, Instant::now());
        Ok(json!({}))
    }

    /// `vault.keep_unlocked` and `vault.keep_unlocked.set`, for an open surface. An extension has only its own.
    pub(super) fn keep_unlocked(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        if caller.channel != Channel::Window {
            return Err(forbidden("only the window or the pop-up may call that"));
        }
        let who = serving_now();
        let now = Instant::now();
        let mut surfaces = state(&self.surfaces);
        if !surfaces.admits(who.as_ref(), now) {
            return Err(vault_error(Error::Locked));
        }
        if method == "vault.keep_unlocked.set" {
            let surface = match &who {
                Some(_) => "extension",
                None => text(params, "surface")?,
            };
            let on = params
                .get("on")
                .and_then(Value::as_bool)
                .ok_or_else(|| refuse("invalid", "`on` must be true or false"))?;
            let mut keep = surfaces.keep;
            match surface {
                "window" => keep.window = on,
                "extension" => keep.extension = on,
                _ => return Err(refuse("invalid", "`surface` must be window or extension")),
            }
            self.keys
                .save_keep_unlocked(keep.bits())
                .map_err(|e| refuse("key_store", e))?;
            surfaces.keep = keep;
            surfaces.prune(now);
        }
        let keep = surfaces.keep;
        Ok(match who {
            None => json!({ "window": keep.window, "extension": keep.extension }),
            Some(_) => json!({ "extension": keep.extension }),
        })
    }

    /// Drops the keys when no surface is open any more.
    pub(super) fn drop_unheld(&self, slot: &mut Option<Vault>) {
        if !slot.as_ref().is_some_and(Vault::is_unlocked) || state(&self.surfaces).any() {
            return;
        }
        if let Some(vault) = slot.as_mut() {
            vault.lock();
        }
        self.notify_locked();
    }

    /// What a lock of the window does beside closing it: nothing bound to it outlives it.
    fn window_closed(&self) {
        #[cfg(feature = "protected-unlock")]
        self.lock_epoch.fetch_add(1, Ordering::SeqCst);
        self.owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        if let Some(hook) = &self.agent {
            hook.on_lock();
        }
    }

    pub(super) fn lock_window_in(&self, slot: &mut Option<Vault>) {
        {
            let mut surfaces = state(&self.surfaces);
            surfaces.window = None;
            // What waited for the password in this window waits no longer.
            surfaces.asks.clear();
        }
        self.window_closed();
        self.drop_unheld(slot);
    }

    /// The extension's Lock button: every session of the asking browser, and what it is waiting for.
    pub(super) fn lock_session_in(&self, slot: &mut Option<Vault>, who: &Serving) {
        {
            let mut surfaces = state(&self.surfaces);
            if let Some(browser) = &who.browser {
                surfaces.drop_browser(browser);
            }
            surfaces.sessions.retain(|s| Some(s.digest) != who.session);
        }
        #[cfg(feature = "protected-unlock")]
        self.lock_epoch.fetch_add(1, Ordering::SeqCst);
        self.drop_unheld(slot);
    }

    pub(super) fn lock_all_in(&self, slot: &mut Option<Vault>) {
        state(&self.surfaces).asks.clear();
        if let Some(vault) = slot.as_mut() {
            vault.lock();
        }
        self.notify_locked();
    }

    fn with_held<R>(&self, f: impl FnOnce(&mut Option<Vault>) -> R) -> JobResult<R> {
        let mut slot = self
            .vault
            .lock()
            .map_err(|_| refuse("engine", "vault state is poisoned"))?;
        self.drop_if_invalidated(&mut slot);
        reconcile(&self.surfaces, slot.as_ref());
        Ok(f(&mut slot))
    }

    /// Whether this thread is serving the extension's pop-up.
    #[cfg(feature = "broker")]
    pub(crate) fn serving_extension(&self) -> bool {
        serving_now().is_some()
    }

    /// Both surfaces, whatever is kept: sign-out, shutdown and the engine's end.
    #[cfg(any(feature = "broker", test))]
    pub(crate) fn lock_all(&self) -> JobResult<()> {
        self.with_held(|slot| self.lock_all_in(slot))
    }

    /// The computer locked or went to sleep: each surface locks unless it is kept unlocked.
    #[cfg(any(feature = "broker", test))]
    pub(crate) fn lock_for_sleep(&self) -> JobResult<()> {
        self.with_held(|slot| {
            // A verification that is waiting must not open anything afterwards.
            #[cfg(feature = "protected-unlock")]
            self.lock_epoch.fetch_add(1, Ordering::SeqCst);
            let keep = {
                let mut surfaces = state(&self.surfaces);
                surfaces.asks.clear();
                if !surfaces.keep.extension {
                    surfaces.sessions.clear();
                }
                surfaces.keep
            };
            if !keep.window {
                self.lock_window_in(slot);
            }
            self.drop_unheld(slot);
        })
    }

    /// The clock: the window locks `idle` after it was last used, and a session that stopped asking ends.
    #[cfg(any(feature = "broker", test))]
    pub(crate) fn tick(&self, now: Instant, idle: Duration, last_use: Instant) -> JobResult<()> {
        self.with_held(|slot| {
            let due = {
                let mut surfaces = state(&self.surfaces);
                surfaces.prune(now);
                !surfaces.keep.window
                    && surfaces.window.is_some_and(|opened| {
                        now.saturating_duration_since(opened.max(last_use)) >= idle
                    })
            };
            if due {
                self.lock_window_in(slot);
            }
            self.drop_unheld(slot);
        })
    }
}

/// What a device unlock in the pop-up leaves behind, for tests: the OS prompt cannot run there.
#[cfg(test)]
pub(super) fn open_extension_for_test(
    commands: &VaultCommands,
    browser: &str,
) -> JobResult<String> {
    state(&commands.surfaces).add(browser, "chromium made-up", "000000", Instant::now())
}

#[cfg(test)]
#[path = "../../tests/private/engine_surfaces.rs"]
mod tests;
