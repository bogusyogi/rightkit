//! The rules of a plugin host that need no platform: when the server process may leave, what the OS may hand over, how
//! the OS's signing key is trusted, the order of a user verification, and what the registration calls report. `win`
//! binds these to Windows; they are checked here without it.

#![forbid(unsafe_code)]

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use super::ceremony::{
    CancelToken, Operation, Prompt, Prompter, RequestVerifier, Verdict, NTE_USER_CANCELLED,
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
}

/// The person is verified only if the OS prompt for this transaction returned a result that verifies over this very
/// request. Anything else proved nothing.
pub struct VerifiedPrompter<A>(pub A);

impl<A: VerificationApi> Prompter for VerifiedPrompter<A> {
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
}
