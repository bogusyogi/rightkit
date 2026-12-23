#![cfg(target_os = "windows")]

//! Quick fill (feature `desktop-context`): fill a saved login into the page the person is working in.
//!
//! One fill runs at a time in a process. Order, and why: (1) the target is pinned before any window of the
//! caller exists ([`fill`] runs the caller's capture, normally
//! [`capture_foreground`](super::verified_fill::capture_foreground), first); (2) the page origin is trusted
//! only from a browser whose Authenticode signer the caller verifies (`TRUSTED_BROWSERS`); (3) the engine decides
//! which logins fit that origin ([`QuickFillPorts::matches`]); (4) a native menu offers them
//! ([`QuickFillPorts::pick`]); (5) only after a choice is the target re-proven ([`PinnedTarget::reprove`]);
//! (6) only then is the password read ([`QuickFillPorts::reveal`]) and typed in small chunks, each of which
//! re-proves focus. Any doubt ends the fill with nothing more typed.
//!
//! This module owns the order, the trust decision, the engine methods it names and the reading of their replies
//! and refusals. The caller owns the connection to its engine, the menu, the words of every notice, the item cap
//! and what "open" does, through [`QuickFillPorts`].

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use super::verified_fill::{
    ArmedTarget, FillRefusal, ForegroundIdentity, ForegroundSnapshot, PickerEntry,
};
use crate::secret::{FieldOrigin, Secret};

/// Browsers whose reported page origin is trusted: the image name, and the exact Authenticode signer common
/// name that the signature check must report for that image. A mismatch or an unsigned image refuses the fill.
pub const TRUSTED_BROWSERS: &[(&str, &str)] = &[
    ("chrome.exe", "Google LLC"),
    ("msedge.exe", "Microsoft Corporation"),
    ("firefox.exe", "Mozilla Corporation"),
    ("brave.exe", "Brave Software, Inc."),
    ("vivaldi.exe", "Vivaldi Technologies AS"),
    ("opera.exe", "Opera Norway AS"),
];

/// Why a fill stopped before everything was typed. The caller words each one; nothing here is copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The page is in a browser that is not trusted, or whose signature did not verify.
    UntrustedBrowser,
    /// The focused field is not in a web page (a desktop app, which is not filled yet).
    NotWebPage,
    /// The engine is not running yet.
    EngineNotReady,
    /// The engine could not look up logins.
    LookupFailed,
    /// The vault is locked when the password is read.
    Locked,
    /// The chosen login has no username and the focused field is not a password field.
    NoUsername,
    /// The password could not be read.
    RevealFailed,
    /// The password read cannot be typed (empty, or over the length limit).
    PasswordUnusable,
    /// A step refused the fill. Nothing more was typed.
    Refused(FillRefusal),
}

impl From<FillRefusal> for Notice {
    fn from(refusal: FillRefusal) -> Self {
        Notice::Refused(refusal)
    }
}

/// What an engine call failed with, as the caller reads it from the engine's error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The vault is locked.
    Locked,
    /// The engine is not running.
    NotReady,
    /// Any other failure.
    Failed,
}

impl Failure {
    /// An engine call that failed: `None` when no engine runs, else its stable error code.
    fn of(code: Option<&str>) -> Failure {
        match code {
            None => Failure::NotReady,
            Some("locked") => Failure::Locked,
            Some(_) => Failure::Failed,
        }
    }
}

/// The app's engine, one method and its parameters at a time. `Err(None)` when no engine runs, else the
/// engine's stable error code.
pub type EngineCall<'a> = dyn Fn(&str, Value) -> Result<Value, Option<String>> + 'a;

/// [`QuickFillPorts::matches`] over a vault engine: `vault.matches` for the page origin. The engine owns
/// the decision (exact origin, https, saved bindings).
pub fn engine_matches(call: &EngineCall<'_>, origin: &str) -> Result<Value, Failure> {
    call("vault.matches", json!({ "url": origin })).map_err(|code| Failure::of(code.as_deref()))
}

/// [`QuickFillPorts::reveal`] over a vault engine: the password of login `id`.
pub fn engine_reveal(call: &EngineCall<'_>, id: &str) -> Result<Value, Failure> {
    call("vault.reveal", json!({ "id": id, "field": "password" }))
        .map_err(|code| Failure::of(code.as_deref()))
}

/// One login that can be filled: the engine's id, its title and its username, as the engine holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub title: Option<String>,
    pub username: Option<String>,
}

/// What the person is offered. `Logins` holds at most the caller's item cap; `more` counts the rest.
#[derive(Debug)]
pub enum Offer<'a> {
    Locked,
    NoLogin { origin: &'a str },
    Logins { logins: &'a [Login], more: usize },
}

/// The person's choice from an [`Offer`]: an index into its `logins`, opening the app, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Login(usize),
    Open,
    Dismissed,
}

/// The words of the menu. The app writes every one of them.
#[derive(Debug, Clone, Copy)]
pub struct MenuWords<'a> {
    /// The one line shown while the vault is locked.
    pub locked: &'a str,
    /// The entry that opens the app.
    pub open: &'a str,
    /// The line for a page with no saved login, from the page's host.
    pub no_login: fn(&str) -> String,
    /// The line that counts the logins past the cap.
    pub more: fn(usize) -> String,
    /// A login's line, from its title and username as the engine holds them.
    pub login: fn(Option<&str>, Option<&str>) -> String,
}

/// An [`Offer`] as menu entries, with what each entry means.
#[derive(Debug)]
pub struct Menu {
    pub entries: Vec<PickerEntry>,
    logins: usize,
    open: usize,
}

impl Menu {
    /// The entries for `offer`: its logins (or the one line saying why there are none), the count past the cap,
    /// and last the entry that opens the app. Only logins and that entry can be chosen.
    pub fn of(offer: &Offer<'_>, words: &MenuWords<'_>) -> Menu {
        let info = |label: String| PickerEntry {
            label,
            enabled: false,
        };
        let mut entries: Vec<PickerEntry> = Vec::new();
        let logins = match offer {
            Offer::Locked => {
                entries.push(info(words.locked.to_string()));
                0
            }
            Offer::NoLogin { origin } => {
                let host = origin.split_once("://").map_or(*origin, |(_, rest)| rest);
                entries.push(info((words.no_login)(host)));
                0
            }
            Offer::Logins { logins, more } => {
                entries.extend(logins.iter().map(|login| PickerEntry {
                    label: (words.login)(login.title.as_deref(), login.username.as_deref()),
                    enabled: true,
                }));
                if *more > 0 {
                    entries.push(info((words.more)(*more)));
                }
                logins.len()
            }
        };
        let open = entries.len();
        entries.push(PickerEntry {
            label: words.open.to_string(),
            enabled: true,
        });
        Menu {
            entries,
            logins,
            open,
        }
    }

    /// What the chosen entry means. Anything that is not a login or the open entry is a dismissal.
    pub fn choice(&self, chosen: Option<usize>) -> Pick {
        match chosen {
            Some(index) if index == self.open => Pick::Open,
            Some(index) if index < self.logins => Pick::Login(index),
            _ => Pick::Dismissed,
        }
    }
}

/// How a fill ended. A notice has already been given through [`QuickFillPorts::notify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The username (when asked for) and the password were typed.
    Typed,
    /// The person dismissed the menu.
    Dismissed,
    /// The person chose to open the app. The caller shows it.
    OpenRequested,
    /// The fill stopped and a notice was given.
    Stopped,
    /// Another fill is still open. Nothing was captured, shown or typed.
    Busy,
}

/// The caller's side of the flow: engine calls, the menu, and the notices.
pub trait QuickFillPorts {
    /// Whether `image` carries an Authenticode signature whose common name is exactly `signer`.
    fn signed_by(&self, image: &Path, signer: &str) -> bool;
    /// The engine's `vault.matches` reply for `origin`: `{"items": [...]}`.
    fn matches(&mut self, origin: &str) -> Result<Value, Failure>;
    /// Show `offer` and return the person's choice.
    fn pick(&mut self, offer: &Offer<'_>) -> Pick;
    /// The engine's reply to a reveal of the password of login `id`: `{"value": "..."}`.
    fn reveal(&mut self, id: &str) -> Result<Value, Failure>;
    /// Tell the person why the fill stopped.
    fn notify(&mut self, notice: Notice);
}

/// A target pinned before the menu. It is re-proven after the menu closes, and nothing is typed before that.
pub trait PinnedTarget {
    type Armed: TypingTarget;
    fn identity(&self) -> &ForegroundIdentity;
    fn origin(&self) -> &FieldOrigin;
    fn is_password_field(&self) -> bool;
    fn reprove(self) -> Result<Self::Armed, FillRefusal>;
}

/// A re-proven target. Each call re-proves focus before it types.
pub trait TypingTarget {
    fn type_plain(&mut self, text: &str) -> Result<(), FillRefusal>;
    fn tab_to_password(&mut self) -> Result<(), FillRefusal>;
    fn type_secret(&mut self, secret: &Secret) -> Result<(), FillRefusal>;
}

impl PinnedTarget for ForegroundSnapshot {
    type Armed = ArmedTarget;

    fn identity(&self) -> &ForegroundIdentity {
        ForegroundSnapshot::identity(self)
    }

    fn origin(&self) -> &FieldOrigin {
        ForegroundSnapshot::origin(self)
    }

    fn is_password_field(&self) -> bool {
        ForegroundSnapshot::field_is_password(self)
    }

    fn reprove(self) -> Result<ArmedTarget, FillRefusal> {
        ForegroundSnapshot::arm(self)
    }
}

impl TypingTarget for ArmedTarget {
    fn type_plain(&mut self, text: &str) -> Result<(), FillRefusal> {
        ArmedTarget::type_text(self, text)
    }

    fn tab_to_password(&mut self) -> Result<(), FillRefusal> {
        ArmedTarget::tab_to_password_field(self)
    }

    fn type_secret(&mut self, secret: &Secret) -> Result<(), FillRefusal> {
        ArmedTarget::type_secret(self, secret)
    }
}

/// Whether `identity` is a trusted browser whose signature `signed_by` verifies. An image name that is not in
/// [`TRUSTED_BROWSERS`] is never trusted, whatever its signature says.
pub fn is_trusted_browser(
    identity: &ForegroundIdentity,
    signed_by: impl Fn(&Path, &str) -> bool,
) -> bool {
    TRUSTED_BROWSERS
        .iter()
        .find(|(exe, _)| *exe == identity.exe_name)
        .is_some_and(|(_, signer)| signed_by(Path::new(&identity.exe_path), signer))
}

/// The page origin a login may be matched against: only a web field in a trusted browser.
pub fn page_origin<'a>(
    origin: &'a FieldOrigin,
    identity: &ForegroundIdentity,
    signed_by: impl Fn(&Path, &str) -> bool,
) -> Result<&'a str, Notice> {
    match origin {
        FieldOrigin::Web(page) => {
            if is_trusted_browser(identity, signed_by) {
                Ok(page.as_str())
            } else {
                Err(Notice::UntrustedBrowser)
            }
        }
        FieldOrigin::Native | FieldOrigin::Unknown => Err(Notice::NotWebPage),
    }
}

/// The logins in a `vault.matches` reply that carry a password, in the engine's order.
pub fn logins_of(reply: &Value) -> Vec<Login> {
    let items = reply
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_str)?;
            let has_password = item
                .get("secret_fields")
                .and_then(Value::as_array)
                .is_some_and(|fields| fields.iter().any(|f| f.as_str() == Some("password")));
            if !has_password {
                return None;
            }
            Some(Login {
                id: id.to_string(),
                title: item.get("title").and_then(Value::as_str).map(str::to_owned),
                username: item
                    .get("username")
                    .and_then(Value::as_str)
                    .filter(|u| !u.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect()
}

/// The password out of a `vault.reveal` reply. The value is moved out of the JSON, so no second copy stays in it.
pub fn secret_of(reply: &mut Value) -> Result<Secret, Notice> {
    match reply.get_mut("value").map(Value::take) {
        Some(Value::String(password)) => {
            Secret::new(password).map_err(|_| Notice::PasswordUnusable)
        }
        _ => Err(Notice::RevealFailed),
    }
}

/// Set while a fill is open, from before the capture until its menu or notice has closed.
static FILLING: AtomicBool = AtomicBool::new(false);

/// Holds a gate for one fill and opens it again on drop.
struct Held<'a>(&'a AtomicBool);

impl<'a> Held<'a> {
    fn take(gate: &'a AtomicBool) -> Option<Self> {
        // `then`, not `then_some`: a refused call must not build a `Held`, whose drop would open the gate.
        gate.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then(|| Held(gate))
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Run the fill. `capture` pins the target; it runs before any window of the caller exists. `max_items` caps how
/// many logins the menu lists. Every notice is given through `ports.notify`. While a fill is open, another call
/// returns [`End::Busy`] without capturing.
pub fn fill<P, T>(
    ports: &mut P,
    capture: impl FnOnce() -> Result<T, FillRefusal>,
    max_items: usize,
) -> End
where
    P: QuickFillPorts,
    T: PinnedTarget,
{
    fill_behind(&FILLING, ports, capture, max_items)
}

fn fill_behind<P, T>(
    gate: &AtomicBool,
    ports: &mut P,
    capture: impl FnOnce() -> Result<T, FillRefusal>,
    max_items: usize,
) -> End
where
    P: QuickFillPorts,
    T: PinnedTarget,
{
    let Some(_held) = Held::take(gate) else {
        return End::Busy;
    };
    match run(ports, capture(), max_items) {
        Ok(end) => end,
        Err(notice) => {
            ports.notify(notice);
            End::Stopped
        }
    }
}

fn run<P, T>(ports: &mut P, pinned: Result<T, FillRefusal>, max_items: usize) -> Result<End, Notice>
where
    P: QuickFillPorts,
    T: PinnedTarget,
{
    // 1. The target, pinned before any window of ours existed.
    let target = pinned?;

    // 2. The page origin, trusted only from a browser whose signer is verified.
    let origin = page_origin(target.origin(), target.identity(), |image, signer| {
        ports.signed_by(image, signer)
    })?
    .to_owned();
    let password_only = target.is_password_field();

    // 3. What fits that page, decided by the engine.
    let (mut logins, locked) = match ports.matches(&origin) {
        Ok(reply) => (logins_of(&reply), false),
        Err(Failure::Locked) => (Vec::new(), true),
        Err(Failure::NotReady) => return Err(Notice::EngineNotReady),
        Err(Failure::Failed) => return Err(Notice::LookupFailed),
    };
    let more = logins.len().saturating_sub(max_items);
    logins.truncate(max_items);

    // 4. The menu.
    let offer = if locked {
        Offer::Locked
    } else if logins.is_empty() {
        Offer::NoLogin { origin: &origin }
    } else {
        Offer::Logins {
            logins: &logins,
            more,
        }
    };
    let login = match ports.pick(&offer) {
        Pick::Open => return Ok(End::OpenRequested),
        Pick::Dismissed => return Ok(End::Dismissed),
        Pick::Login(index) => match logins.get(index) {
            Some(login) => login,
            None => return Ok(End::Dismissed),
        },
    };

    // What will be typed is settled before the target is touched or a secret is read.
    let username = if password_only {
        None
    } else {
        Some(login.username.as_deref().ok_or(Notice::NoUsername)?)
    };

    // 5. Re-prove the same target after the menu closed.
    let mut armed = target.reprove()?;

    // 6. Only now the password, then typing that stops on any focus change.
    let mut reply = ports.reveal(&login.id).map_err(|failure| match failure {
        Failure::Locked => Notice::Locked,
        Failure::NotReady | Failure::Failed => Notice::RevealFailed,
    })?;
    let secret = secret_of(&mut reply)?;
    if let Some(user) = username {
        armed.type_plain(user)?;
        armed.tab_to_password()?;
    }
    armed.type_secret(&secret)?;
    Ok(End::Typed)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use serde_json::json;

    use super::*;

    type Log = Rc<RefCell<Vec<&'static str>>>;

    fn menu_words() -> MenuWords<'static> {
        MenuWords {
            locked: "locked",
            open: "open",
            no_login: |host| format!("none for {host}"),
            more: |count| format!("{count} more"),
            login: |title, user| {
                format!("{}/{}", title.unwrap_or("-"), user.unwrap_or("-"))
            },
        }
    }

    #[test]
    fn only_a_login_or_the_open_entry_can_be_chosen() {
        let logins = [Login {
            id: "1".into(),
            title: Some("site".into()),
            username: None,
        }];
        let offer = Offer::Logins {
            logins: &logins,
            more: 2,
        };
        let menu = Menu::of(&offer, &menu_words());
        let shown: Vec<_> = menu
            .entries
            .iter()
            .map(|e| (e.label.as_str(), e.enabled))
            .collect();
        assert_eq!(
            shown,
            [("site/-", true), ("2 more", false), ("open", true)]
        );
        assert_eq!(menu.choice(Some(0)), Pick::Login(0));
        assert_eq!(menu.choice(Some(1)), Pick::Dismissed);
        assert_eq!(menu.choice(Some(2)), Pick::Open);
        assert_eq!(menu.choice(None), Pick::Dismissed);

        let none = Menu::of(
            &Offer::NoLogin {
                origin: "https://example.org",
            },
            &menu_words(),
        );
        assert_eq!(none.entries[0].label, "none for example.org");
        assert_eq!(none.choice(Some(0)), Pick::Dismissed);
        assert_eq!(none.choice(Some(1)), Pick::Open);
        let locked = Menu::of(&Offer::Locked, &menu_words());
        assert_eq!(locked.entries[0].label, "locked");
        assert_eq!(locked.choice(Some(0)), Pick::Dismissed);
    }

    struct Ports {
        log: Log,
        signer_ok: bool,
        reply: Result<Value, Failure>,
        choice: Pick,
        revealed: Result<Value, Failure>,
        notices: Vec<Notice>,
        /// Logins listed and `more`, from the last menu of logins.
        offered: Option<(usize, usize)>,
    }

    impl QuickFillPorts for Ports {
        fn signed_by(&self, _image: &Path, _signer: &str) -> bool {
            self.signer_ok
        }

        fn matches(&mut self, _origin: &str) -> Result<Value, Failure> {
            self.log.borrow_mut().push("match");
            self.reply.clone()
        }

        fn pick(&mut self, offer: &Offer<'_>) -> Pick {
            self.log.borrow_mut().push("pick");
            if let Offer::Logins { logins, more } = offer {
                self.offered = Some((logins.len(), *more));
            }
            self.choice
        }

        fn reveal(&mut self, _id: &str) -> Result<Value, Failure> {
            self.log.borrow_mut().push("reveal");
            self.revealed.clone()
        }

        fn notify(&mut self, notice: Notice) {
            self.log.borrow_mut().push("notify");
            self.notices.push(notice);
        }
    }

    struct Pinned {
        log: Log,
        identity: ForegroundIdentity,
        origin: FieldOrigin,
        password: bool,
        reprove_refusal: Option<FillRefusal>,
        tab_refusal: Option<FillRefusal>,
    }

    struct Typing {
        log: Log,
        tab_refusal: Option<FillRefusal>,
    }

    impl PinnedTarget for Pinned {
        type Armed = Typing;

        fn identity(&self) -> &ForegroundIdentity {
            &self.identity
        }

        fn origin(&self) -> &FieldOrigin {
            &self.origin
        }

        fn is_password_field(&self) -> bool {
            self.password
        }

        fn reprove(self) -> Result<Typing, FillRefusal> {
            self.log.borrow_mut().push("reprove");
            match self.reprove_refusal {
                Some(refusal) => Err(refusal),
                None => Ok(Typing {
                    log: self.log,
                    tab_refusal: self.tab_refusal,
                }),
            }
        }
    }

    impl TypingTarget for Typing {
        fn type_plain(&mut self, _text: &str) -> Result<(), FillRefusal> {
            self.log.borrow_mut().push("type_text");
            Ok(())
        }

        fn tab_to_password(&mut self) -> Result<(), FillRefusal> {
            self.log.borrow_mut().push("tab");
            self.tab_refusal.take().map_or(Ok(()), Err)
        }

        fn type_secret(&mut self, _secret: &Secret) -> Result<(), FillRefusal> {
            self.log.borrow_mut().push("type_secret");
            Ok(())
        }
    }

    fn identity(exe: &str) -> ForegroundIdentity {
        ForegroundIdentity {
            pid: 7,
            window: 9,
            process_instance: 11,
            exe_path: format!("C:\\Browsers\\{exe}"),
            exe_name: exe.to_string(),
            package_family: None,
        }
    }

    fn pinned(log: &Log, password: bool) -> Result<Pinned, FillRefusal> {
        Ok(Pinned {
            log: Rc::clone(log),
            identity: identity("chrome.exe"),
            origin: FieldOrigin::Web("https://mail.example.com".into()),
            password,
            reprove_refusal: None,
            tab_refusal: None,
        })
    }

    /// One fill behind its own gate, so tests running side by side never see each other as busy.
    fn run_one(ports: &mut Ports, pinned: Result<Pinned, FillRefusal>, max_items: usize) -> End {
        fill_behind(&AtomicBool::new(false), ports, || pinned, max_items)
    }

    fn ports(log: &Log) -> Ports {
        Ports {
            log: Rc::clone(log),
            signer_ok: true,
            reply: Ok(json!({"items": [
                {"id": "a", "title": "Mail", "username": "me", "secret_fields": ["password"]}
            ]})),
            choice: Pick::Login(0),
            revealed: Ok(json!({"value": "example-value"})),
            notices: Vec::new(),
            offered: None,
        }
    }

    #[test]
    fn full_fill_runs_in_the_security_order() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        assert_eq!(run_one(&mut p, pinned(&log, false), 9), End::Typed);
        assert_eq!(
            *log.borrow(),
            vec![
                "match",
                "pick",
                "reprove",
                "reveal",
                "type_text",
                "tab",
                "type_secret"
            ]
        );
        assert!(p.notices.is_empty());
    }

    #[test]
    fn password_field_types_no_username() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        assert_eq!(run_one(&mut p, pinned(&log, true), 9), End::Typed);
        assert_eq!(
            *log.borrow(),
            vec!["match", "pick", "reprove", "reveal", "type_secret"]
        );
    }

    #[test]
    fn untrusted_browser_never_reaches_the_engine() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        p.signer_ok = false;
        assert_eq!(run_one(&mut p, pinned(&log, false), 9), End::Stopped);
        assert_eq!(*log.borrow(), vec!["notify"]);
        assert_eq!(p.notices, vec![Notice::UntrustedBrowser]);
    }

    #[test]
    fn locked_vault_offers_the_menu_and_types_nothing() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        p.reply = Err(Failure::Locked);
        p.choice = Pick::Dismissed;
        assert_eq!(run_one(&mut p, pinned(&log, false), 9), End::Dismissed);
        assert_eq!(*log.borrow(), vec!["match", "pick"]);
        assert!(p.notices.is_empty());
    }

    #[test]
    fn refused_target_stops_before_the_engine() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        let refused = Err::<Pinned, FillRefusal>(FillRefusal::NoForeground);
        assert_eq!(run_one(&mut p, refused, 9), End::Stopped);
        assert_eq!(*log.borrow(), vec!["notify"]);
        assert_eq!(p.notices, vec![Notice::Refused(FillRefusal::NoForeground)]);
    }

    #[test]
    fn unlisted_image_is_never_trusted() {
        assert!(!is_trusted_browser(&identity("notepad.exe"), |_, _| true));
    }

    #[test]
    fn a_browser_is_trusted_only_for_its_own_path_and_signer() {
        let chrome = identity("chrome.exe");
        assert!(is_trusted_browser(&chrome, |image, signer| {
            image == Path::new("C:\\Browsers\\chrome.exe") && signer == "Google LLC"
        }));
        assert!(!is_trusted_browser(&chrome, |_, signer| {
            signer == "Microsoft Corporation"
        }));
    }

    #[test]
    fn a_refused_reprove_never_reaches_the_password() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        let refusal = FillRefusal::TargetChanged("moved");
        let target = pinned(&log, false).map(|mut target| {
            target.reprove_refusal = Some(refusal.clone());
            target
        });
        assert_eq!(run_one(&mut p, target, 9), End::Stopped);
        assert_eq!(*log.borrow(), vec!["match", "pick", "reprove", "notify"]);
        assert_eq!(p.notices, vec![Notice::Refused(refusal)]);
    }

    #[test]
    fn a_refused_tab_never_types_the_password() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        let refusal = FillRefusal::NotPasswordField;
        let target = pinned(&log, false).map(|mut target| {
            target.tab_refusal = Some(refusal.clone());
            target
        });
        assert_eq!(run_one(&mut p, target, 9), End::Stopped);
        assert_eq!(
            *log.borrow(),
            vec![
                "match",
                "pick",
                "reprove",
                "reveal",
                "type_text",
                "tab",
                "notify"
            ]
        );
        assert_eq!(p.notices, vec![Notice::Refused(refusal)]);
    }

    #[test]
    fn a_missing_username_stops_before_the_reprove() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        p.reply = Ok(json!({"items": [{"id": "a", "secret_fields": ["password"]}]}));
        assert_eq!(run_one(&mut p, pinned(&log, false), 9), End::Stopped);
        assert_eq!(*log.borrow(), vec!["match", "pick", "notify"]);
        assert_eq!(p.notices, vec![Notice::NoUsername]);
    }

    #[test]
    fn a_vault_locked_at_reveal_types_nothing() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        p.revealed = Err(Failure::Locked);
        assert_eq!(run_one(&mut p, pinned(&log, false), 9), End::Stopped);
        assert_eq!(
            *log.borrow(),
            vec!["match", "pick", "reprove", "reveal", "notify"]
        );
        assert_eq!(p.notices, vec![Notice::Locked]);
    }

    #[test]
    fn the_menu_is_capped_and_a_pick_past_the_cap_does_nothing() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        p.reply = Ok(json!({"items": [
            {"id": "a", "username": "one", "secret_fields": ["password"]},
            {"id": "b", "username": "two", "secret_fields": ["password"]}
        ]}));
        p.choice = Pick::Login(1);
        assert_eq!(run_one(&mut p, pinned(&log, false), 1), End::Dismissed);
        assert_eq!(p.offered, Some((1, 1)));
        assert_eq!(*log.borrow(), vec!["match", "pick"]);
    }

    #[test]
    fn a_second_fill_captures_nothing_while_one_is_open() {
        let log: Log = Rc::default();
        let mut p = ports(&log);
        let gate = AtomicBool::new(false);
        let open = Held::take(&gate);
        let captured = std::cell::Cell::new(false);
        let capture = || {
            captured.set(true);
            pinned(&log, false)
        };
        assert_eq!(fill_behind(&gate, &mut p, capture, 9), End::Busy);
        assert!(!captured.get());
        assert!(log.borrow().is_empty());
        drop(open);
        assert_eq!(
            fill_behind(&gate, &mut p, || pinned(&log, false), 9),
            End::Typed
        );
    }

    #[test]
    fn desktop_app_origin_is_not_a_web_page() {
        let id = identity("chrome.exe");
        assert_eq!(
            page_origin(&FieldOrigin::Native, &id, |_, _| true),
            Err(Notice::NotWebPage)
        );
    }

    #[test]
    fn only_logins_with_a_password_are_offered() {
        let reply = json!({"items": [
            {"id": "a", "title": "Notes", "secret_fields": ["note"]},
            {"id": "b", "username": "", "secret_fields": ["password"]}
        ]});
        assert_eq!(
            logins_of(&reply),
            vec![Login {
                id: "b".into(),
                title: None,
                username: None
            }]
        );
    }

    #[test]
    fn engine_calls_name_the_vault_method_and_read_the_refusal() {
        let echo = |method: &str, params: Value| -> Result<Value, Option<String>> {
            Ok(json!([method, params]))
        };
        assert_eq!(
            engine_matches(&echo, "https://example.test"),
            Ok(json!(["vault.matches", {"url": "https://example.test"}]))
        );
        assert_eq!(
            engine_reveal(&echo, "a"),
            Ok(json!(["vault.reveal", {"id": "a", "field": "password"}]))
        );
        for (code, failure) in [
            (None, Failure::NotReady),
            (Some("locked"), Failure::Locked),
            (Some("method_not_allowed"), Failure::Failed),
        ] {
            let refuse = |_: &str, _: Value| -> Result<Value, Option<String>> {
                Err(code.map(str::to_string))
            };
            assert_eq!(
                engine_matches(&refuse, "https://example.test"),
                Err(failure)
            );
            assert_eq!(engine_reveal(&refuse, "a"), Err(failure));
        }
    }
}
