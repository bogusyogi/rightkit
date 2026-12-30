//! The launcher screen's state: which screen is up, what it says, the list and its search. Kotlin draws the view this
//! answers and reports what happened on the device (a prompt's outcome, a tap, the screen being left); every decision is
//! here. Events and views are JSON; no password or key is in either.
//!
//! The rows are held only while the screen is unlocked. A recovery code is shown only right after the device verified
//! the person or took the master password; a lock forgets it, and the next unlock hands it back from the sealed copy.
//!
//! Every lock moves the epoch on. Work that began before it (a list read, a creation, a key on its way to be sealed)
//! carries the old epoch and changes nothing that the person would see as unlocked.

use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_vault_provider::Failure;
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

/// The screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Create,
    RecoveryCode,
    Enrol,
    Reenrol,
    Locked,
    Unlocked,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Create => "create",
            Mode::RecoveryCode => "recovery_code",
            Mode::Enrol => "enrol",
            Mode::Reenrol => "reenrol",
            Mode::Locked => "locked",
            Mode::Unlocked => "unlocked",
        }
    }
}

/// What the device says about itself with an event.
#[derive(Debug, Clone, Copy)]
pub struct Device {
    pub vault_exists: bool,
    pub enrolled: bool,
}

/// How a device prompt ended without success.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromptEnd {
    NotEnrolled,
    Invalidated,
    Cancelled,
    Unavailable,
    Failed,
}

/// What Kotlin reports.
#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Draw me.
    Show,
    Start,
    /// The person locked it.
    Lock,
    /// The activity stopped. `covers`: the device's own prompt may be a screen that stops it.
    ScreenLeft {
        covers: bool,
    },
    PromptStarted,
    UnlockFailed {
        failure: PromptEnd,
    },
    /// A root key is here to be sealed: may it be?
    SealRequested {
        epoch: u64,
    },
    Sealed {
        failure: Option<PromptEnd>,
    },
    RecoveryCodeKept,
    Search {
        query: String,
    },
}

/// The launcher's state.
#[derive(Default)]
pub struct Launcher {
    mode: Option<Mode>,
    notice: Option<&'static str>,
    items: Vec<Value>,
    query: String,
    epoch: u64,
    prompting: bool,
    recovery_code: Option<Zeroizing<String>>,
    email: String,
    existing_account: bool,
    totp_needed: bool,
    /// The code is in front of a list an unlock already read.
    behind_code: bool,
}

/// The rows of a list answer, each with its kind.
fn rows_of(answer: &Value) -> Vec<Value> {
    let mut rows = Vec::new();
    for (member, kind) in [
        ("logins", "login"),
        ("cards", "card"),
        ("addresses", "address"),
    ] {
        for row in answer
            .get(member)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Value::Object(fields) = row {
                let mut fields = fields.clone();
                fields.insert("kind".to_string(), json!(kind));
                rows.push(Value::Object(fields));
            }
        }
    }
    rows
}

/// The text of a row a search looks at: what the screen shows of it, never an id.
fn searched(row: &Value) -> String {
    let mut text = String::new();
    for member in ["title", "username", "cardholder", "last_four"] {
        if let Some(part) = row.get(member).and_then(Value::as_str) {
            text.push_str(part);
            text.push(' ');
        }
    }
    for line in row
        .get("lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(part) = line.as_str() {
            text.push_str(part);
            text.push(' ');
        }
    }
    text.to_lowercase()
}

fn create_notice(code: &str) -> &'static str {
    match code {
        "missing" => "create_missing",
        "mismatch" => "create_mismatch",
        "weak_password" => "create_weak",
        "same_password" => "create_same_password",
        "vault_exists" => "create_exists",
        "vault_elsewhere" => "vault_elsewhere",
        "account_exists" => "account_exists",
        "login_refused" => "account_refused",
        "totp_required" => "totp_required",
        "rate_limited" => "rate_limited",
        "offline" => "offline",
        "invalid_input" => "account_invalid",
        "service_error" => "service_error",
        _ => "create_failed",
    }
}

impl Launcher {
    pub const fn new() -> Self {
        Self {
            mode: None,
            notice: None,
            items: Vec::new(),
            query: String::new(),
            epoch: 0,
            prompting: false,
            recovery_code: None,
            email: String::new(),
            existing_account: false,
            totp_needed: false,
            behind_code: false,
        }
    }

    /// Where the screen rests when nothing is unlocked.
    fn resting(&self, device: Device) -> Mode {
        if !device.vault_exists {
            Mode::Create
        } else if device.enrolled {
            Mode::Locked
        } else {
            Mode::Enrol
        }
    }

    fn mode(&self, device: Device) -> Mode {
        self.mode.unwrap_or_else(|| self.resting(device))
    }

    fn lock(&mut self, device: Device) {
        self.epoch += 1;
        self.items.clear();
        self.query.clear();
        self.query.clear();
        self.recovery_code = None;
        self.behind_code = false;
        self.mode = Some(self.resting(device));
    }

    /// Applies one event and answers the view. `{effect: "seal"}` is added when the key may be sealed.
    pub fn apply(&mut self, event: Event, device: Device) -> Value {
        let mut effect = None;
        match event {
            Event::Show => {}
            Event::Start => {
                self.prompting = false;
                self.lock(device);
            }
            Event::Lock => self.lock(device),
            Event::ScreenLeft { covers } => {
                // Locking under the device's own prompt screen would throw away the answer being given.
                let keep = covers && self.prompting && self.mode(device) != Mode::Unlocked;
                if !keep {
                    self.lock(device);
                }
            }
            Event::PromptStarted => self.prompting = true,
            Event::UnlockFailed { failure } => {
                self.prompting = false;
                let (mode, notice) = match failure {
                    PromptEnd::Invalidated => (Mode::Reenrol, Some("reenrol_invalidated")),
                    PromptEnd::NotEnrolled => (Mode::Enrol, None),
                    PromptEnd::Cancelled => (Mode::Locked, None),
                    PromptEnd::Unavailable => (Mode::Locked, Some("unlock_unavailable")),
                    PromptEnd::Failed => (Mode::Locked, Some("unlock_failed")),
                };
                self.mode = Some(mode);
                self.notice = notice;
            }
            Event::SealRequested { epoch } => {
                if epoch == self.epoch {
                    effect = Some("seal");
                }
            }
            Event::Sealed { failure } => {
                self.prompting = false;
                self.notice = Some(match failure {
                    None => "enrol_done",
                    Some(PromptEnd::Cancelled) => "enrol_cancelled",
                    Some(PromptEnd::Unavailable) => "enrol_unavailable",
                    Some(_) => "enrol_failed",
                });
                self.mode = Some(if self.recovery_code.is_some() {
                    Mode::RecoveryCode
                } else {
                    self.resting(device)
                });
            }
            Event::RecoveryCodeKept => {
                self.recovery_code = None;
                self.mode = Some(if self.behind_code {
                    Mode::Unlocked
                } else {
                    self.resting(device)
                });
            }
            Event::Search { query } => self.query = query,
        }
        let mut view = self.view(device);
        if let (Some(effect), Value::Object(map)) = (effect, &mut view) {
            map.insert("effect".to_string(), json!(effect));
        }
        view
    }

    /// The sealed copy of a code not yet written down, read back with the root key.
    pub fn pending_code(&mut self, epoch: u64, code: Option<Zeroizing<String>>) {
        if epoch == self.epoch && code.is_some() {
            self.recovery_code = code;
        }
    }

    /// Whether nothing has locked since work was started at `epoch`.
    pub fn is_current(&self, epoch: u64) -> bool {
        epoch == self.epoch
    }

    /// A list read that started at `epoch` came back.
    pub fn listed(&mut self, epoch: u64, answer: Result<Value, Failure>, device: Device) -> Value {
        self.prompting = false;
        if epoch == self.epoch {
            match answer {
                Ok(answer) => {
                    self.items = rows_of(&answer);
                    self.behind_code = self.recovery_code.is_some();
                    self.mode = Some(if self.behind_code {
                        Mode::RecoveryCode
                    } else {
                        Mode::Unlocked
                    });
                    self.notice = None;
                }
                Err(_) => {
                    self.mode = Some(Mode::Locked);
                    self.notice = Some("list_failed");
                }
            }
        }
        self.view(device)
    }

    /// What the create screen was sent with, so it can be filled in again. Nothing secret.
    pub fn submitted(&mut self, email: &str, existing_account: bool) {
        self.email = email.to_string();
        self.existing_account = existing_account;
    }

    /// A creation that started at `epoch` ended. `{effect: "enrol"}` when the vault is to be sealed for device unlock
    /// now. `device` is read after the creation.
    pub fn created(
        &mut self,
        epoch: u64,
        made: Result<Zeroizing<String>, Failure>,
        device: Device,
    ) -> Value {
        let current = epoch == self.epoch;
        let mut effect = None;
        match made {
            Ok(code) => {
                if current {
                    self.recovery_code = Some(code);
                    self.notice = None;
                    self.mode = Some(Mode::Enrol);
                    effect = Some("enrol");
                } else {
                    self.mode = Some(self.resting(device));
                }
            }
            Err(failure) => {
                if current {
                    self.notice = Some(create_notice(failure.code));
                }
                if failure.code == "totp_required" {
                    self.existing_account = true;
                    self.totp_needed = true;
                }
                self.mode = Some(self.resting(device));
            }
        }
        let mut view = self.view(device);
        if let (Some(effect), Value::Object(map)) = (effect, &mut view) {
            map.insert("effect".to_string(), json!(effect));
        }
        view
    }

    /// The master password did not give a key: `enrol_missing` or `enrol_refused`.
    pub fn refused_enrolment(&mut self, epoch: u64, failure: &Failure) {
        if epoch == self.epoch {
            self.notice = Some(if failure.code == "missing" {
                "enrol_missing"
            } else {
                "enrol_refused"
            });
        }
    }

    /// `{mode, notice, epoch, rows, total, query, recovery_code, email, existing_account, totp_needed}`.
    pub fn view(&self, device: Device) -> Value {
        let mode = self.mode(device);
        let terms: Vec<String> = self
            .query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let rows: Vec<&Value> = self
            .items
            .iter()
            .filter(|row| {
                let text = searched(row);
                terms.iter().all(|term| text.contains(term.as_str()))
            })
            .collect();
        let code = (mode == Mode::RecoveryCode)
            .then(|| self.recovery_code.as_ref().map(|c| c.as_str()))
            .flatten();
        json!({
            "mode": mode.name(),
            "notice": self.notice,
            "epoch": self.epoch,
            "rows": rows,
            "total": self.items.len(),
            "query": self.query,
            "recovery_code": code,
            "email": self.email,
            "existing_account": self.existing_account,
            "totp_needed": self.totp_needed,
        })
    }
}

/// The one launcher of the process.
static LAUNCHER: Mutex<Launcher> = Mutex::new(Launcher::new());

/// The process's launcher. The state has no invariant a panic could break, so a poisoned lock is read through.
pub fn launcher() -> MutexGuard<'static, Launcher> {
    LAUNCHER.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENROLLED: Device = Device {
        vault_exists: true,
        enrolled: true,
    };
    const NO_VAULT: Device = Device {
        vault_exists: false,
        enrolled: true,
    };
    const NOT_ENROLLED: Device = Device {
        vault_exists: true,
        enrolled: false,
    };

    fn started(device: Device) -> Launcher {
        let mut launcher = Launcher::new();
        launcher.apply(Event::Start, device);
        launcher
    }

    fn epoch(launcher: &Launcher) -> u64 {
        launcher.view(ENROLLED)["epoch"]
            .as_u64()
            .unwrap_or(u64::MAX)
    }

    fn answer() -> Value {
        json!({
            "logins": [{"record_id": "r1", "title": "Example", "username": "pat@example.com"}],
            "cards": [{"record_id": "r2", "title": "Travel card", "cardholder": "Pat", "last_four": "0000"}],
            "addresses": [{"record_id": "r3", "title": "Home", "address_id": "a", "lines": ["1 Made Up Road"]}],
        })
    }

    fn code() -> Zeroizing<String> {
        Zeroizing::new("RPR1-MADE-UP".to_string())
    }

    #[test]
    fn the_first_screen_follows_the_vault_and_the_enrolment() {
        for (device, mode) in [
            (NO_VAULT, "create"),
            (NOT_ENROLLED, "enrol"),
            (ENROLLED, "locked"),
        ] {
            assert_eq!(started(device).view(device)["mode"], mode);
        }
    }

    #[test]
    fn a_list_read_unlocks_and_a_lock_drops_the_rows() {
        let mut launcher = started(ENROLLED);
        let view = launcher.listed(epoch(&launcher), Ok(answer()), ENROLLED);
        assert_eq!(view["mode"], "unlocked");
        assert_eq!(view["total"], 3);
        let locked = launcher.apply(Event::Lock, ENROLLED);
        assert_eq!(locked["mode"], "locked");
        assert_eq!(locked["total"], 0);
    }

    #[test]
    fn a_list_read_that_lands_after_a_lock_shows_nothing() {
        let mut launcher = started(ENROLLED);
        let before = epoch(&launcher);
        launcher.apply(Event::Lock, ENROLLED);
        let view = launcher.listed(before, Ok(answer()), ENROLLED);
        assert_eq!(view["mode"], "locked");
        assert_eq!(view["total"], 0);
    }

    #[test]
    fn search_matches_what_a_row_shows_and_never_its_id() {
        let mut launcher = started(ENROLLED);
        launcher.listed(epoch(&launcher), Ok(answer()), ENROLLED);
        for (query, shown) in [
            ("", 3),
            ("PAT@", 1),
            ("pat", 2),
            ("made road", 1),
            ("r1", 0),
        ] {
            let search = Event::Search {
                query: query.to_string(),
            };
            let view = launcher.apply(search, ENROLLED);
            assert_eq!(
                view["rows"].as_array().map(Vec::len),
                Some(shown),
                "{query}"
            );
            assert_eq!(view["total"], 3);
        }
    }

    #[test]
    fn a_refused_list_read_says_so() {
        let mut launcher = started(ENROLLED);
        let failure = Failure::new("unlock_failed", "made up");
        let view = launcher.listed(epoch(&launcher), Err(failure), ENROLLED);
        assert_eq!(
            (view["mode"].as_str(), view["notice"].as_str()),
            (Some("locked"), Some("list_failed"))
        );
    }

    #[test]
    fn each_way_a_prompt_ends_has_its_screen() {
        for (failure, mode, notice) in [
            (
                PromptEnd::Invalidated,
                "reenrol",
                Some("reenrol_invalidated"),
            ),
            (PromptEnd::NotEnrolled, "enrol", None),
            (PromptEnd::Cancelled, "locked", None),
            (PromptEnd::Unavailable, "locked", Some("unlock_unavailable")),
            (PromptEnd::Failed, "locked", Some("unlock_failed")),
        ] {
            let mut launcher = started(ENROLLED);
            let view = launcher.apply(Event::UnlockFailed { failure }, ENROLLED);
            assert_eq!(view["mode"], mode);
            assert_eq!(view["notice"].as_str(), notice);
        }
    }

    #[test]
    fn a_covering_prompt_does_not_lock_under_itself_but_an_unlocked_screen_always_locks() {
        let mut launcher = started(ENROLLED);
        launcher.apply(Event::PromptStarted, ENROLLED);
        let before = epoch(&launcher);
        launcher.apply(Event::ScreenLeft { covers: true }, ENROLLED);
        assert_eq!(epoch(&launcher), before);
        launcher.listed(before, Ok(answer()), ENROLLED);
        let view = launcher.apply(Event::ScreenLeft { covers: true }, ENROLLED);
        assert_eq!(view["mode"], "locked");
        // A prompt that does not cover the screen gives no such pass.
        launcher.apply(Event::PromptStarted, ENROLLED);
        let before = epoch(&launcher);
        launcher.apply(Event::ScreenLeft { covers: false }, ENROLLED);
        assert_ne!(epoch(&launcher), before);
    }

    #[test]
    fn a_key_is_sealed_only_if_nothing_locked_since_it_was_asked_for() {
        let mut launcher = started(NOT_ENROLLED);
        let asked = epoch(&launcher);
        let yes = launcher.apply(Event::SealRequested { epoch: asked }, NOT_ENROLLED);
        assert_eq!(yes["effect"], "seal");
        launcher.apply(Event::Lock, NOT_ENROLLED);
        let no = launcher.apply(Event::SealRequested { epoch: asked }, NOT_ENROLLED);
        assert!(no.get("effect").is_none());
    }

    #[test]
    fn a_new_vault_is_sealed_then_shows_its_recovery_code_until_kept() {
        let mut launcher = started(NO_VAULT);
        let view = launcher.created(epoch(&launcher), Ok(code()), NOT_ENROLLED);
        assert_eq!(view["effect"], "enrol");
        assert!(view["recovery_code"].is_null());
        let sealed = launcher.apply(Event::Sealed { failure: None }, ENROLLED);
        assert_eq!(sealed["mode"], "recovery_code");
        assert_eq!(sealed["recovery_code"], "RPR1-MADE-UP");
        let kept = launcher.apply(Event::RecoveryCodeKept, ENROLLED);
        assert_eq!(kept["mode"], "locked");
        assert!(!kept.to_string().contains("MADE-UP"));
    }

    #[test]
    fn a_locked_screen_shows_no_code_and_the_next_unlock_brings_it_back() {
        let mut launcher = started(NO_VAULT);
        let asked = epoch(&launcher);
        launcher.apply(Event::Lock, NO_VAULT);
        let view = launcher.created(asked, Ok(code()), NOT_ENROLLED);
        assert!(view.get("effect").is_none());
        assert_eq!(view["mode"], "enrol");
        assert!(view["recovery_code"].is_null());

        launcher.apply(Event::Lock, ENROLLED);
        let now = epoch(&launcher);
        launcher.pending_code(now, Some(code()));
        let unlocked = launcher.listed(now, Ok(answer()), ENROLLED);
        assert_eq!(unlocked["recovery_code"], "RPR1-MADE-UP");
        let left = launcher.apply(Event::ScreenLeft { covers: false }, ENROLLED);
        assert_eq!(left["mode"], "locked");
        assert!(!left.to_string().contains("MADE-UP"));

        let now = epoch(&launcher);
        launcher.pending_code(now, Some(code()));
        launcher.listed(now, Ok(answer()), ENROLLED);
        let kept = launcher.apply(Event::RecoveryCodeKept, ENROLLED);
        assert_eq!(
            (kept["mode"].as_str(), kept["total"].as_u64()),
            (Some("unlocked"), Some(3))
        );
    }

    #[test]
    fn keeping_the_code_after_an_unlock_of_an_empty_vault_stays_unlocked() {
        let mut launcher = started(ENROLLED);
        let now = epoch(&launcher);
        launcher.pending_code(now, Some(code()));
        launcher.listed(now, Ok(json!({})), ENROLLED);
        let kept = launcher.apply(Event::RecoveryCodeKept, ENROLLED);
        assert_eq!(kept["mode"], "unlocked");
    }

    #[test]
    fn an_account_that_wants_its_code_asks_for_it_and_keeps_the_address() {
        let mut launcher = started(NO_VAULT);
        launcher.submitted("pat@example.com", false);
        let failure = Failure::new("totp_required", "made up");
        let view = launcher.created(epoch(&launcher), Err(failure), NO_VAULT);
        assert_eq!(view["notice"], "totp_required");
        assert_eq!(view["totp_needed"], true);
        assert_eq!(view["existing_account"], true);
        assert_eq!(view["email"], "pat@example.com");
    }

    #[test]
    fn a_refused_creation_says_why() {
        for (refusal, notice) in [
            ("missing", "create_missing"),
            ("mismatch", "create_mismatch"),
            ("weak_password", "create_weak"),
            ("same_password", "create_same_password"),
            ("login_refused", "account_refused"),
            ("offline", "offline"),
            ("vault_elsewhere", "vault_elsewhere"),
            ("something_else", "create_failed"),
        ] {
            let mut launcher = started(NO_VAULT);
            let failure = Failure::new(refusal, "made up");
            let view = launcher.created(epoch(&launcher), Err(failure), NO_VAULT);
            assert_eq!(
                (view["mode"].as_str(), view["notice"].as_str()),
                (Some("create"), Some(notice))
            );
        }
    }
}
