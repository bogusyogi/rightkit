//! The rules of a plugin host that need no platform: when the server process may leave, what the OS may hand over, how
//! the OS's signing key is trusted, the order of a user verification, and what the registration calls report. `win`
//! binds these to Windows; they are checked here without it.

#![forbid(unsafe_code)]

use core::fmt;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use super::ceremony::{
    CancelToken, Choice, Operation, Prompt, Prompter, RequestVerifier, Verdict, NTE_USER_CANCELLED,
};
use super::verify::request_digest;

/// How many plugin objects and server locks are alive, so the process can leave when both are zero.
pub struct Activity {
    state: Mutex<ActivityState>,
    changed: Condvar,
}

struct ActivityState {
    objects: usize,
    locks: usize,
    last_change: Instant,
}

impl Activity {
    pub fn new() -> Self {
        Activity {
            state: Mutex::new(ActivityState {
                objects: 0,
                locks: 0,
                last_change: Instant::now(),
            }),
            changed: Condvar::new(),
        }
    }

    fn update(&self, apply: impl FnOnce(&mut ActivityState)) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        apply(&mut state);
        state.last_change = Instant::now();
        self.changed.notify_all();
    }

    pub fn object_created(&self) {
        self.update(|s| s.objects += 1);
    }

    pub fn object_dropped(&self) {
        self.update(|s| s.objects = s.objects.saturating_sub(1));
    }

    pub fn lock_added(&self) {
        self.update(|s| s.locks += 1);
    }

    pub fn lock_removed(&self) {
        self.update(|s| s.locks = s.locks.saturating_sub(1));
    }

    /// Blocks until no object and no lock has existed for `idle`. The server then exits and the OS starts it again on
    /// the next activation. Waits on a condition variable; there is no polling and no sleep.
    pub fn wait_until_idle(&self, idle: Duration) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let quiet = state.objects == 0 && state.locks == 0;
            let waited = state.last_change.elapsed();
            if quiet && waited >= idle {
                return;
            }
            let wait = if quiet {
                idle.saturating_sub(waited)
            } else {
                idle
            };
            let (guard, _timeout) = self
                .changed
                .wait_timeout(state, wait.max(Duration::from_millis(1)))
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
        }
    }
}

impl Default for Activity {
    fn default() -> Self {
        Self::new()
    }
}

/// The length of a buffer the OS hands over, if it is one to read: not empty and at most `max` bytes.
pub fn bounded_len(len: u32, max: usize) -> Option<usize> {
    usize::try_from(len)
        .ok()
        .filter(|len| (1..=max).contains(len))
}

/// Checks a signature over a SHA-256 digest under a public key blob. `true` only for a valid signature.
pub type CheckSignature = fn(key: &[u8], digest: &[u8; 32], signature: &[u8]) -> bool;

/// The request verifier over the OS's signing key: the key is fetched from the OS on first use and again once if a
/// signature fails (the person may have re-registered the plugin, which changes the key). A fetched key is kept only
/// after it verified something, and never comes from a request.
pub struct CachedKeyVerifier<F> {
    fetch: F,
    check: CheckSignature,
    key: Mutex<Option<Vec<u8>>>,
}

impl<F: Fn() -> Option<Vec<u8>> + Send + Sync> CachedKeyVerifier<F> {
    pub fn new(fetch: F, check: CheckSignature) -> Self {
        CachedKeyVerifier {
            fetch,
            check,
            key: Mutex::new(None),
        }
    }
}

impl<F: Fn() -> Option<Vec<u8>> + Send + Sync> RequestVerifier for CachedKeyVerifier<F> {
    fn verify(&self, encoded_request: &[u8], signature: &[u8]) -> bool {
        let digest = request_digest(encoded_request);
        let cached = self.key.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(key) = &cached {
            if (self.check)(key, &digest, signature) {
                return true;
            }
        }
        // One refetch. If the OS gives the same key, the signature is simply bad.
        let Some(fresh) = (self.fetch)() else {
            return false;
        };
        if cached.as_ref() == Some(&fresh) {
            return false;
        }
        let ok = (self.check)(&fresh, &digest, signature);
        if ok {
            *self.key.lock().unwrap_or_else(|e| e.into_inner()) = Some(fresh);
        }
        ok
    }
}

/// Why a platform plugin API call did not give a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiError {
    /// The library or the export is not on this OS build.
    Missing,
    /// The call returned this failing HRESULT.
    Hresult(i32),
    /// The call succeeded but returned something unusable (null, empty, oversize).
    BadResult,
}

/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`.
pub const ERROR_CANCELLED_HRESULT: i32 = 0x8007_04C7_u32 as i32;

/// The platform's user verification, as [`VerifiedPrompter`] drives it.
pub trait VerificationApi: Send + Sync {
    /// The public key the OS signs verification results with, or `None` when it cannot be had.
    fn key(&self) -> Option<Vec<u8>>;
    /// Shows the OS prompt for this transaction and returns the signed result.
    fn perform(
        &self,
        window: isize,
        transaction: [u8; 16],
        username: &str,
        hint: &str,
    ) -> Result<Vec<u8>, ApiError>;
    /// `true` only if `signature` is a valid signature of `digest` under `key`.
    fn check(&self, key: &[u8], digest: &[u8; 32], signature: &[u8]) -> bool;
    /// The platform's account chooser; see [`Prompter::choose`].
    /// The box must close when `cancel` is set: the OS has stopped waiting for the answer.
    fn choose(
        &self,
        _window: isize,
        _rp_id: &str,
        _accounts: &[String],
        _cancel: &CancelToken,
    ) -> Choice {
        Choice::Unavailable
    }
}

/// The person is verified only if the OS prompt for this transaction returned a result that verifies over this very
/// request. Anything else proved nothing.
pub struct VerifiedPrompter<A>(pub A);

impl<A: VerificationApi> Prompter for VerifiedPrompter<A> {
    fn choose(
        &self,
        op: &Operation,
        rp_id: &str,
        accounts: &[String],
        cancel: &CancelToken,
    ) -> Choice {
        if cancel.is_cancelled() {
            return Choice::Cancelled;
        }
        let choice = self.0.choose(op.window, rp_id, accounts, cancel);
        if cancel.is_cancelled() {
            return Choice::Cancelled;
        }
        choice
    }

    fn verify_user(&self, op: &Operation, prompt: &Prompt, cancel: &CancelToken) -> Verdict {
        if cancel.is_cancelled() {
            return Verdict::Cancelled;
        }
        // Fetched before the prompt: with no key to check the result against, there is no prompt.
        let Some(key) = self.0.key() else {
            return Verdict::NotVerified;
        };
        let result = match self
            .0
            .perform(op.window, op.transaction, &prompt.username, &prompt.hint)
        {
            Ok(result) => result,
            Err(ApiError::Hresult(hr))
                if hr == NTE_USER_CANCELLED || hr == ERROR_CANCELLED_HRESULT =>
            {
                return Verdict::Cancelled;
            }
            Err(_) => return Verdict::NotVerified,
        };
        if cancel.is_cancelled() {
            return Verdict::Cancelled;
        }
        if self
            .0
            .check(&key, &request_digest(&op.encoded_request), &result)
        {
            Verdict::Verified
        } else {
            Verdict::NotVerified
        }
    }
}

/// Why registering, removing or reading the plugin failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterError {
    /// The OS does not expose the plugin API (an older Windows 11 build, or the feature is off).
    Unsupported,
    /// The OS refused. The value is the HRESULT; a missing package identity and a second registration are the likely
    /// causes.
    Refused(i32),
    BadResult,
}

impl From<ApiError> for RegisterError {
    fn from(e: ApiError) -> Self {
        match e {
            ApiError::Missing => RegisterError::Unsupported,
            ApiError::Hresult(hr) => RegisterError::Refused(hr),
            ApiError::BadResult => RegisterError::BadResult,
        }
    }
}

/// The plugin state: [`PluginState::Enabled`] once the person switched it on in the OS settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginState {
    Disabled,
    Enabled,
}

impl PluginState {
    /// `AUTHENTICATOR_STATE`: `AuthenticatorState_Disabled = 0`, `AuthenticatorState_Enabled = 1` (webauthnplugin.h).
    pub fn from_authenticator_state(value: i32) -> Result<Self, RegisterError> {
        match value {
            1 => Ok(PluginState::Enabled),
            0 => Ok(PluginState::Disabled),
            _ => Err(RegisterError::BadResult),
        }
    }
}

/// The number a class id's text names, for a `const`: the 8-4-4-4-12 hexadecimal form without braces. Anything else
/// panics, which in a `const` stops the build, so a program that derives its number from the text cannot disagree with it.
pub const fn clsid_from_text(text: &str) -> u128 {
    let mut rest = text.as_bytes();
    assert!(rest.len() == 36, "a class id is 36 characters");
    let mut at = 0_u32;
    let mut number: u128 = 0;
    while let [byte, tail @ ..] = rest {
        if matches!(at, 8 | 13 | 18 | 23) {
            assert!(*byte == b'-', "a class id has dashes at 8, 13, 18 and 23");
        } else {
            let digit = match *byte {
                b'0'..=b'9' => *byte - b'0',
                b'a'..=b'f' => *byte - b'a' + 10,
                b'A'..=b'F' => *byte - b'A' + 10,
                _ => 16,
            };
            assert!(digit < 16, "a class id is hexadecimal digits");
            number = (number << 4) | digit as u128;
        }
        at += 1;
        rest = tail;
    }
    number
}

/// What a provider program was started to do, read from its first argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderCommand {
    /// `-PluginActivated`: the OS starts the COM server.
    Activate,
    /// `--register`, or no argument: a start from the Start menu or an alias has nothing else useful to do.
    Register,
    /// `--unregister`.
    Unregister,
    /// `--status`.
    Status,
    /// Anything else.
    Unknown,
}

impl ProviderCommand {
    pub fn from_argument(first: Option<&str>) -> Self {
        match first {
            Some("-PluginActivated") => ProviderCommand::Activate,
            None | Some("--register") => ProviderCommand::Register,
            Some("--unregister") => ProviderCommand::Unregister,
            Some("--status") => ProviderCommand::Status,
            Some(_) => ProviderCommand::Unknown,
        }
    }
}

impl RegisterError {
    /// The provider program's exit code: 3 when this OS does not offer the API, 1 otherwise.
    pub fn exit_code(self) -> u8 {
        match self {
            RegisterError::Unsupported => 3,
            RegisterError::Refused(_) | RegisterError::BadResult => 1,
        }
    }
}

/// How a provider registration or status command reports its outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderOutput {
    /// Interactive message box (`MessageBoxW`), the default for a GUI-subsystem binary.
    Dialog,
    /// Non-interactive plain text on stdout (success) or stderr (failure/usage).
    Quiet,
    /// Non-interactive single-line JSON on stdout.
    Json,
}

/// Parsed command-line invocation for a provider program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderInvocation {
    pub command: ProviderCommand,
    pub output: ProviderOutput,
}

impl ProviderInvocation {
    /// Parses all arguments after the program name.
    ///
    /// When the first argument is `-PluginActivated`, the invocation is always [`ProviderCommand::Activate`]
    /// regardless of trailing words (Windows COM activation may append `-Embedding`), and any following output flags
    /// are ignored. Otherwise, accepts at most one registration/status command (`--register`, `--unregister`,
    /// `--status`) and at most one non-interactive output flag (`--quiet`, `--json`). `-PluginActivated` in any
    /// position other than first, any unknown or trailing extra argument, duplicate command, or duplicate/conflicting
    /// output flag produces [`ProviderCommand::Unknown`] while preserving any requested non-interactive
    /// [`ProviderOutput`] so headless callers still receive non-blocking output.
    pub fn parse<'a>(args: impl IntoIterator<Item = &'a str>) -> Self {
        let mut iter = args.into_iter();
        let Some(first) = iter.next() else {
            return ProviderInvocation {
                command: ProviderCommand::from_argument(None),
                output: ProviderOutput::Dialog,
            };
        };
        if ProviderCommand::from_argument(Some(first)) == ProviderCommand::Activate {
            return ProviderInvocation {
                command: ProviderCommand::Activate,
                output: ProviderOutput::Dialog,
            };
        }

        let mut command: Option<ProviderCommand> = None;
        let mut output: Option<ProviderOutput> = None;
        let mut invalid = false;

        for arg in core::iter::once(first).chain(iter) {
            match arg {
                "--quiet" => {
                    if output.is_none() {
                        output = Some(ProviderOutput::Quiet);
                    } else {
                        invalid = true;
                    }
                }
                "--json" => {
                    if output.is_none() {
                        output = Some(ProviderOutput::Json);
                    } else {
                        invalid = true;
                    }
                }
                word => match ProviderCommand::from_argument(Some(word)) {
                    parsed @ (ProviderCommand::Register
                    | ProviderCommand::Unregister
                    | ProviderCommand::Status) => {
                        if command.is_none() {
                            command = Some(parsed);
                        } else {
                            invalid = true;
                        }
                    }
                    // `-PluginActivated` in any position other than first, or any unknown word.
                    ProviderCommand::Activate | ProviderCommand::Unknown => {
                        invalid = true;
                    }
                },
            }
        }

        ProviderInvocation {
            command: if invalid {
                ProviderCommand::Unknown
            } else {
                command.unwrap_or_else(|| ProviderCommand::from_argument(None))
            },
            output: output.unwrap_or(ProviderOutput::Dialog),
        }
    }
}

/// Minimum Windows 11 build exposing the WebAuthn plugin authenticator API (`10.0.26100.6725`).
pub const MIN_WINDOWS_BUILD: WindowsBuild = WindowsBuild::new(10, 0, 26100, 6725);

/// Textual form of [`MIN_WINDOWS_BUILD`].
pub const MIN_WINDOWS_BUILD_TEXT: &str = "10.0.26100.6725";

/// A four-part Windows version (`major.minor.build.revision`, where `revision` is the UBR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WindowsBuild {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub revision: u32,
}

fn parse_u32_decimal(part: &str) -> Option<u32> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u32>().ok()
}

impl WindowsBuild {
    pub const fn new(major: u32, minor: u32, build: u32, revision: u32) -> Self {
        WindowsBuild {
            major,
            minor,
            build,
            revision,
        }
    }

    /// Parses a four-part decimal Windows version string (`major.minor.build.revision`).
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = parse_u32_decimal(parts.next()?)?;
        let minor = parse_u32_decimal(parts.next()?)?;
        let build = parse_u32_decimal(parts.next()?)?;
        let revision = parse_u32_decimal(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(WindowsBuild::new(major, minor, build, revision))
    }

    /// Returns `true` when this version meets or exceeds [`MIN_WINDOWS_BUILD`] (`10.0.26100.6725`).
    pub const fn meets_plugin_floor(self) -> bool {
        if self.major != MIN_WINDOWS_BUILD.major {
            return self.major > MIN_WINDOWS_BUILD.major;
        }
        if self.minor != MIN_WINDOWS_BUILD.minor {
            return self.minor > MIN_WINDOWS_BUILD.minor;
        }
        if self.build != MIN_WINDOWS_BUILD.build {
            return self.build > MIN_WINDOWS_BUILD.build;
        }
        self.revision >= MIN_WINDOWS_BUILD.revision
    }
}

impl fmt::Display for WindowsBuild {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{}.{}.{}",
            self.major, self.minor, self.build, self.revision
        )
    }
}

/// Diagnostic summary when `webauthn.dll` lacks the required plugin authenticator exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildFloorDiagnostic {
    /// The minimum Windows build required for the WebAuthn plugin authenticator API.
    pub required: WindowsBuild,
    /// The detected Windows build, if readable from the host OS.
    pub detected: Option<WindowsBuild>,
    /// Whether `detected` meets [`Self::required`]; `false` when below the floor or unreadable.
    pub meets_floor: bool,
    /// Human-readable one-line explanation naming the required build floor and detected build.
    pub detail: String,
}

/// Builds a build-floor diagnostic for a host where `webauthn.dll` lacks the plugin authenticator exports.
pub fn diagnose_missing_exports(detected: Option<WindowsBuild>) -> BuildFloorDiagnostic {
    let required = MIN_WINDOWS_BUILD;
    match detected {
        Some(current) if current.meets_plugin_floor() => BuildFloorDiagnostic {
            required,
            detected: Some(current),
            meets_floor: true,
            detail: format!(
                "webauthn.dll is missing plugin authenticator exports on Windows {current} (meets >= {required}; verify the WebAuthn plugin feature is enabled)"
            ),
        },
        Some(current) => BuildFloorDiagnostic {
            required,
            detected: Some(current),
            meets_floor: false,
            detail: format!(
                "webauthn.dll lacks plugin authenticator exports: Windows {current} is below the required build floor >= {required}"
            ),
        },
        None => BuildFloorDiagnostic {
            required,
            detected: None,
            meets_floor: false,
            detail: format!(
                "webauthn.dll lacks plugin authenticator exports (requires Windows build >= {required}; current build could not be read)"
            ),
        },
    }
}

/// Structured outcome of a provider registration or status command, formatted for interactive dialogs,
/// non-interactive quiet output, or single-line JSON output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderReport {
    State {
        state: PluginState,
        message: String,
    },
    Unregistered {
        message: String,
    },
    Failed {
        error: RegisterError,
        message: String,
        diagnostic: Option<BuildFloorDiagnostic>,
    },
    Usage {
        message: String,
    },
}

impl ProviderReport {
    pub fn exit_code(&self) -> u8 {
        match self {
            ProviderReport::State { .. } | ProviderReport::Unregistered { .. } => 0,
            ProviderReport::Failed { error, .. } => error.exit_code(),
            ProviderReport::Usage { .. } => 2,
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(
            self,
            ProviderReport::Failed { .. } | ProviderReport::Usage { .. }
        )
    }

    /// Plain text representation for dialogs and `--quiet` mode.
    pub fn text(&self) -> String {
        match self {
            ProviderReport::State { message, .. }
            | ProviderReport::Unregistered { message }
            | ProviderReport::Usage { message } => message.clone(),
            ProviderReport::Failed {
                message,
                diagnostic: Some(diag),
                ..
            } if !message.contains(&diag.detail) => format!("{message}\n{}", diag.detail),
            ProviderReport::Failed { message, .. } => message.clone(),
        }
    }

    /// Single-line JSON representation for `--json` mode.
    pub fn to_json_line(&self) -> String {
        let value = match self {
            ProviderReport::State { state, message } => json!({
                "ok": true,
                "exit_code": 0,
                "state": match state {
                    PluginState::Enabled => "enabled",
                    PluginState::Disabled => "disabled",
                },
                "message": message,
            }),
            ProviderReport::Unregistered { message } => json!({
                "ok": true,
                "exit_code": 0,
                "state": "unregistered",
                "message": message,
            }),
            ProviderReport::Failed {
                error,
                message,
                diagnostic,
            } => match error {
                RegisterError::Unsupported => json!({
                    "ok": false,
                    "exit_code": error.exit_code(),
                    "error": "unsupported",
                    "min_windows_build": MIN_WINDOWS_BUILD_TEXT,
                    "detected_windows_build": diagnostic.as_ref().and_then(|d| d.detected.map(|b| b.to_string())),
                    "meets_floor": diagnostic.as_ref().map(|d| d.meets_floor),
                    "diagnostic": diagnostic.as_ref().map(|d| d.detail.as_str()),
                    "message": message,
                }),
                RegisterError::Refused(hr) => json!({
                    "ok": false,
                    "exit_code": error.exit_code(),
                    "error": "refused",
                    "hresult": format!("0x{:08X}", *hr as u32),
                    "message": message,
                }),
                RegisterError::BadResult => json!({
                    "ok": false,
                    "exit_code": error.exit_code(),
                    "error": "bad_result",
                    "message": message,
                }),
            },
            ProviderReport::Usage { message } => json!({
                "ok": false,
                "exit_code": 2,
                "error": "usage",
                "message": message,
            }),
        };
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};

    /// The synthetic signature scheme of these tests: a signature is valid when it equals the key.
    fn same(key: &[u8], _: &[u8; 32], signature: &[u8]) -> bool {
        key == signature
    }

    #[test]
    fn the_signing_key_is_cached_and_refetched_once_on_failure() {
        let current = Arc::new(Mutex::new(Some(vec![1u8])));
        let fetches = Arc::new(AtomicUsize::new(0));
        let (key, count) = (Arc::clone(&current), Arc::clone(&fetches));
        let verifier = CachedKeyVerifier::new(
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                key.lock().unwrap_or_else(|e| e.into_inner()).clone()
            },
            same,
        );
        assert!(verifier.verify(b"request", &[1]));
        assert!(verifier.verify(b"request", &[1]));
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        // A bad signature asks the OS once more and is still refused.
        assert!(!verifier.verify(b"request", &[9]));
        assert_eq!(fetches.load(Ordering::SeqCst), 2);
        // A new registration: the new key is taken up.
        *current.lock().unwrap_or_else(|e| e.into_inner()) = Some(vec![2]);
        assert!(verifier.verify(b"request", &[2]));
        assert!(!verifier.verify(b"request", &[1]));
        // No key from the OS: the kept one still verifies, anything else is refused.
        *current.lock().unwrap_or_else(|e| e.into_inner()) = None;
        assert!(verifier.verify(b"request", &[2]));
        assert!(!verifier.verify(b"request", &[3]));
    }

    #[test]
    fn no_signing_key_refuses() {
        assert!(!CachedKeyVerifier::new(|| None, same).verify(b"request", &[1]));
    }

    struct Api {
        key: Option<Vec<u8>>,
        answer: Result<Vec<u8>, ApiError>,
        prompts: AtomicUsize,
    }

    impl VerificationApi for Api {
        fn key(&self) -> Option<Vec<u8>> {
            self.key.clone()
        }

        fn perform(&self, _: isize, _: [u8; 16], _: &str, _: &str) -> Result<Vec<u8>, ApiError> {
            self.prompts.fetch_add(1, Ordering::SeqCst);
            self.answer.clone()
        }

        fn check(&self, key: &[u8], digest: &[u8; 32], signature: &[u8]) -> bool {
            *digest == request_digest(b"request") && same(key, digest, signature)
        }
    }

    fn verdict(
        key: Option<Vec<u8>>,
        answer: Result<Vec<u8>, ApiError>,
        cancelled: bool,
    ) -> Verdict {
        let prompter = VerifiedPrompter(Api {
            key,
            answer,
            prompts: AtomicUsize::new(0),
        });
        let op = Operation {
            window: 0,
            transaction: [7; 16],
            encoded_request: b"request".to_vec(),
            request_signature: vec![1],
        };
        let prompt = Prompt {
            username: "user".to_string(),
            hint: "hint".to_string(),
        };
        let cancel = CancelToken::default();
        if cancelled {
            cancel.cancel();
        }
        let verdict = prompter.verify_user(&op, &prompt, &cancel);
        let asked = prompter.0.prompts.load(Ordering::SeqCst);
        assert_eq!(
            asked,
            usize::from(prompter.0.key.is_some() && !cancelled),
            "prompted only with a key and no cancel"
        );
        verdict
    }

    #[test]
    fn verified_only_with_a_result_that_checks() {
        assert_eq!(
            verdict(Some(vec![1]), Ok(vec![1]), false),
            Verdict::Verified
        );
        assert_eq!(
            verdict(Some(vec![1]), Ok(vec![2]), false),
            Verdict::NotVerified
        );
        assert_eq!(verdict(None, Ok(vec![1]), false), Verdict::NotVerified);
        assert_eq!(
            verdict(Some(vec![1]), Err(ApiError::Missing), false),
            Verdict::NotVerified
        );
        assert_eq!(
            verdict(Some(vec![1]), Ok(vec![1]), true),
            Verdict::Cancelled
        );
        for hr in [NTE_USER_CANCELLED, ERROR_CANCELLED_HRESULT] {
            assert_eq!(
                verdict(Some(vec![1]), Err(ApiError::Hresult(hr)), false),
                Verdict::Cancelled
            );
        }
    }

    #[test]
    fn os_buffers_are_bounded_and_not_empty() {
        assert_eq!(bounded_len(1, 4), Some(1));
        assert_eq!(bounded_len(4, 4), Some(4));
        assert_eq!(bounded_len(0, 4), None);
        assert_eq!(bounded_len(5, 4), None);
    }

    #[test]
    fn the_server_stays_while_anything_is_held() {
        let activity = Arc::new(Activity::new());
        activity.object_created();
        activity.lock_added();
        let (done, idle) = mpsc::channel();
        let waiter = Arc::clone(&activity);
        std::thread::spawn(move || {
            waiter.wait_until_idle(Duration::from_millis(20));
            done.send(())
        });
        assert!(idle.recv_timeout(Duration::from_millis(200)).is_err());
        activity.object_dropped();
        assert!(idle.recv_timeout(Duration::from_millis(200)).is_err());
        activity.lock_removed();
        assert!(idle.recv_timeout(Duration::from_secs(10)).is_ok());
    }

    #[test]
    fn a_class_id_text_names_its_number() {
        const NUMBER: u128 = clsid_from_text("00112233-4455-6677-8899-aAbBcCdDeEfF");
        assert_eq!(NUMBER, 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
    }

    #[test]
    #[should_panic(expected = "dashes")]
    fn a_class_id_without_its_dashes_is_refused() {
        clsid_from_text("001122334455-6677-8899-aabbccddeeff0");
    }

    #[test]
    fn the_argument_picks_the_command_and_an_error_its_exit_code() {
        for (argument, command) in [
            (Some("-PluginActivated"), ProviderCommand::Activate),
            (None, ProviderCommand::Register),
            (Some("--register"), ProviderCommand::Register),
            (Some("--unregister"), ProviderCommand::Unregister),
            (Some("--status"), ProviderCommand::Status),
            (Some("--other"), ProviderCommand::Unknown),
        ] {
            assert_eq!(ProviderCommand::from_argument(argument), command);
        }
        assert_eq!(RegisterError::Unsupported.exit_code(), 3);
        assert_eq!(RegisterError::Refused(-1).exit_code(), 1);
        assert_eq!(RegisterError::BadResult.exit_code(), 1);
    }

    #[test]
    fn registration_results_map_and_an_unknown_state_is_refused() {
        assert_eq!(
            RegisterError::from(ApiError::Missing),
            RegisterError::Unsupported
        );
        assert_eq!(
            RegisterError::from(ApiError::Hresult(-1)),
            RegisterError::Refused(-1)
        );
        assert_eq!(
            PluginState::from_authenticator_state(1),
            Ok(PluginState::Enabled)
        );
        assert_eq!(
            PluginState::from_authenticator_state(0),
            Ok(PluginState::Disabled)
        );
        assert_eq!(
            PluginState::from_authenticator_state(2),
            Err(RegisterError::BadResult)
        );
    }

    #[test]
    fn invocation_parser_supports_non_interactive_flags_and_rejects_trailing_args() {
        let valid: &[(&[&str], ProviderCommand, ProviderOutput)] = &[
            (&[], ProviderCommand::Register, ProviderOutput::Dialog),
            (
                &["-PluginActivated"],
                ProviderCommand::Activate,
                ProviderOutput::Dialog,
            ),
            (
                &["-PluginActivated", "-Embedding"],
                ProviderCommand::Activate,
                ProviderOutput::Dialog,
            ),
            (
                &["-PluginActivated", "extra"],
                ProviderCommand::Activate,
                ProviderOutput::Dialog,
            ),
            (
                &["-PluginActivated", "--quiet"],
                ProviderCommand::Activate,
                ProviderOutput::Dialog,
            ),
            (
                &["-PluginActivated", "--json"],
                ProviderCommand::Activate,
                ProviderOutput::Dialog,
            ),
            (
                &["--register"],
                ProviderCommand::Register,
                ProviderOutput::Dialog,
            ),
            (
                &["--unregister"],
                ProviderCommand::Unregister,
                ProviderOutput::Dialog,
            ),
            (
                &["--status"],
                ProviderCommand::Status,
                ProviderOutput::Dialog,
            ),
            (
                &["--register", "--quiet"],
                ProviderCommand::Register,
                ProviderOutput::Quiet,
            ),
            (
                &["--quiet", "--register"],
                ProviderCommand::Register,
                ProviderOutput::Quiet,
            ),
            (
                &["--unregister", "--quiet"],
                ProviderCommand::Unregister,
                ProviderOutput::Quiet,
            ),
            (
                &["--status", "--quiet"],
                ProviderCommand::Status,
                ProviderOutput::Quiet,
            ),
            (
                &["--register", "--json"],
                ProviderCommand::Register,
                ProviderOutput::Json,
            ),
            (
                &["--unregister", "--json"],
                ProviderCommand::Unregister,
                ProviderOutput::Json,
            ),
            (
                &["--status", "--json"],
                ProviderCommand::Status,
                ProviderOutput::Json,
            ),
            (
                &["--quiet"],
                ProviderCommand::Register,
                ProviderOutput::Quiet,
            ),
            (&["--json"], ProviderCommand::Register, ProviderOutput::Json),
        ];
        for (args, command, output) in valid {
            assert_eq!(
                ProviderInvocation::parse(args.iter().copied()),
                ProviderInvocation {
                    command: *command,
                    output: *output,
                }
            );
        }

        let invalid: &[(&[&str], ProviderOutput)] = &[
            (&["--status", "extra"], ProviderOutput::Dialog),
            (&["--register", "--unknown"], ProviderOutput::Dialog),
            (&["--unregister", "extra"], ProviderOutput::Dialog),
            (&["--status", "-PluginActivated"], ProviderOutput::Dialog),
            (&["extra", "-PluginActivated"], ProviderOutput::Dialog),
            (&["--status", "--register"], ProviderOutput::Dialog),
            (&["--status", "--status"], ProviderOutput::Dialog),
            (&["--status", "--quiet", "extra"], ProviderOutput::Quiet),
            (&["--register", "--json", "extra"], ProviderOutput::Json),
            (&["--status", "--quiet", "--json"], ProviderOutput::Quiet),
            (&["--status", "--json", "--quiet"], ProviderOutput::Json),
            (&["--status", "--quiet", "--quiet"], ProviderOutput::Quiet),
            (&["--quiet", "-PluginActivated"], ProviderOutput::Quiet),
            (&["--json", "-PluginActivated"], ProviderOutput::Json),
            (&["--other", "--quiet"], ProviderOutput::Quiet),
        ];
        for (args, output) in invalid {
            assert_eq!(
                ProviderInvocation::parse(args.iter().copied()),
                ProviderInvocation {
                    command: ProviderCommand::Unknown,
                    output: *output,
                }
            );
        }
    }

    #[test]
    fn windows_build_floor_parses_compares_and_diagnoses() {
        assert_eq!(MIN_WINDOWS_BUILD.to_string(), MIN_WINDOWS_BUILD_TEXT);
        assert_eq!(
            WindowsBuild::parse(MIN_WINDOWS_BUILD_TEXT),
            Some(MIN_WINDOWS_BUILD)
        );
        assert_eq!(WindowsBuild::parse("10.0.26100"), None);
        assert_eq!(WindowsBuild::parse("10.0.26100.6725.1"), None);
        assert_eq!(WindowsBuild::parse("+10.0.26100.6725"), None);
        assert_eq!(WindowsBuild::parse("10.0.26100.abc"), None);
        assert_eq!(WindowsBuild::parse(""), None);

        assert!(!WindowsBuild::new(10, 0, 26100, 6724).meets_plugin_floor());
        assert!(!WindowsBuild::new(10, 0, 22631, 4602).meets_plugin_floor());
        assert!(!WindowsBuild::new(9, 9, 99999, 9999).meets_plugin_floor());
        assert!(WindowsBuild::new(10, 0, 26100, 6725).meets_plugin_floor());
        assert!(WindowsBuild::new(10, 0, 26100, 8524).meets_plugin_floor());
        assert!(WindowsBuild::new(10, 0, 26200, 0).meets_plugin_floor());
        assert!(WindowsBuild::new(11, 0, 0, 0).meets_plugin_floor());

        let below = diagnose_missing_exports(Some(WindowsBuild::new(10, 0, 26100, 6724)));
        assert_eq!(below.required, MIN_WINDOWS_BUILD);
        assert_eq!(below.detected, Some(WindowsBuild::new(10, 0, 26100, 6724)));
        assert!(!below.meets_floor);
        assert!(below.detail.contains("10.0.26100.6724"));
        assert!(below.detail.contains("10.0.26100.6725"));

        let at_floor = diagnose_missing_exports(Some(MIN_WINDOWS_BUILD));
        assert!(at_floor.meets_floor);
        assert!(at_floor.detail.contains("10.0.26100.6725"));

        let unknown = diagnose_missing_exports(None);
        assert_eq!(unknown.detected, None);
        assert!(!unknown.meets_floor);
        assert!(unknown.detail.contains("10.0.26100.6725"));
    }

    #[test]
    fn provider_report_formats_text_and_json_with_exit_codes() {
        let enabled = ProviderReport::State {
            state: PluginState::Enabled,
            message: "enabled msg".to_string(),
        };
        assert_eq!(enabled.exit_code(), 0);
        assert!(!enabled.is_error());
        assert_eq!(enabled.text(), "enabled msg");
        let parsed: serde_json::Value =
            serde_json::from_str(&enabled.to_json_line()).unwrap_or_default();
        assert_eq!(parsed.get("ok"), Some(&json!(true)));
        assert_eq!(parsed.get("exit_code"), Some(&json!(0)));
        assert_eq!(parsed.get("state"), Some(&json!("enabled")));
        assert_eq!(parsed.get("message"), Some(&json!("enabled msg")));

        let diag = diagnose_missing_exports(Some(WindowsBuild::new(10, 0, 22631, 4602)));
        let unsupported = ProviderReport::Failed {
            error: RegisterError::Unsupported,
            message: "unsupported".to_string(),
            diagnostic: Some(diag.clone()),
        };
        assert_eq!(unsupported.exit_code(), 3);
        assert!(unsupported.is_error());
        assert!(unsupported.text().contains("unsupported"));
        assert!(unsupported.text().contains(&diag.detail));
        let parsed: serde_json::Value =
            serde_json::from_str(&unsupported.to_json_line()).unwrap_or_default();
        assert_eq!(parsed.get("ok"), Some(&json!(false)));
        assert_eq!(parsed.get("exit_code"), Some(&json!(3)));
        assert_eq!(parsed.get("error"), Some(&json!("unsupported")));
        assert_eq!(
            parsed.get("min_windows_build"),
            Some(&json!(MIN_WINDOWS_BUILD_TEXT))
        );
        assert_eq!(
            parsed.get("detected_windows_build"),
            Some(&json!("10.0.22631.4602"))
        );
        assert_eq!(parsed.get("meets_floor"), Some(&json!(false)));

        let usage = ProviderReport::Usage {
            message: "usage".to_string(),
        };
        assert_eq!(usage.exit_code(), 2);
        assert!(usage.is_error());
        let parsed: serde_json::Value =
            serde_json::from_str(&usage.to_json_line()).unwrap_or_default();
        assert_eq!(parsed.get("ok"), Some(&json!(false)));
        assert_eq!(parsed.get("exit_code"), Some(&json!(2)));
        assert_eq!(parsed.get("error"), Some(&json!("usage")));
    }
}
