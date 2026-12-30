//! The two ceremonies of a platform passkey plugin authenticator, as pure orchestration over three seams: the OS request
//! verifier, the user prompt and the signing service ([`engine::Engine`]). Everything that decides whether a request is
//! honoured is here, in order, and testable without the platform.
//!
//! Order of every ceremony (a step that fails stops the ceremony; nothing later runs):
//!
//! 1. the transaction is new (replay) and not cancelled;
//! 2. the OS signature over the encoded request verifies against the key the OS gave at registration;
//! 3. the request decodes within bounds and asks for nothing the plugin does not do;
//! 4. the engine is unlocked, or unlocks now (creation), or lists the candidates for this RP ID and allow list (assertion): none, or
//!    more than one without a chooser, is a refusal that returns the person to the other providers;
//! 5. the platform verifies the person (the plugin API's user-verification path), with the relying party and account on
//!    the prompt, and the verification is bound to this very request;
//! 6. only then the engine is asked to create or sign, with `user_proof = verification`;
//! 7. the engine's answer is cross-checked (`engine::parse_*`) and encoded.
//!
//! Nothing here reads a key, a clock or a file. The app supplies the engine's method names and the response framing in
//! [`Deps`]. The platform glue behind the three seams (COM, the signature call, the prompt, the daemon connection) is
//! in [`super::host`], `super::daemon` and `super::win`.

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::engine::{self, Engine, EngineFailure, Methods};
use super::request::{self, RequestError};
use super::response::{self, ResponseFraming};

/// What the plugin API handed over for one operation, copied out of the OS's buffers.
#[derive(Debug, Clone)]
pub struct Operation {
    /// The owner window for prompts (`HWND` as an integer), 0 when none.
    pub window: isize,
    /// The transaction GUID's 16 bytes in canonical (textual) order, as a big-endian `u128`.
    pub transaction: [u8; 16],
    pub encoded_request: Vec<u8>,
    pub request_signature: Vec<u8>,
}

/// Why a ceremony ended without a result. Every variant becomes a failing result code, which the OS treats as "this
/// provider did not answer" and moves on to its other providers: that is the fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The OS signature did not verify, or the key to verify it with is not available. Fail closed.
    Unverified,
    /// A transaction id seen before.
    Replay,
    Malformed,
    Unsupported,
    Cancelled,
    /// The platform said no, was cancelled, or is not available. Nothing was proved.
    NotVerified,
    NoCredential,
    /// More than one credential and no way to choose.
    Ambiguous,
    Excluded,
    /// The vault is locked or the engine is not running: the person must open and unlock it.
    VaultUnavailable,
    /// The engine refused or answered inconsistently.
    EngineRefused,
}

impl From<RequestError> for Refusal {
    fn from(e: RequestError) -> Self {
        match e {
            RequestError::Malformed => Refusal::Malformed,
            RequestError::Unsupported => Refusal::Unsupported,
        }
    }
}

impl From<EngineFailure> for Refusal {
    fn from(e: EngineFailure) -> Self {
        match e {
            EngineFailure::Locked | EngineFailure::Unavailable => Refusal::VaultUnavailable,
            EngineFailure::Excluded => Refusal::Excluded,
            EngineFailure::NoCredential => Refusal::NoCredential,
            EngineFailure::UnsupportedAlgorithm => Refusal::Unsupported,
            EngineFailure::Invalid => Refusal::Malformed,
            EngineFailure::Refused
            | EngineFailure::HostIdentity
            | EngineFailure::Transport
            | EngineFailure::BadAnswer => Refusal::EngineRefused,
        }
    }
}

// --- result codes ---------------------------------------------------------------------------------------------

pub const E_FAIL: i32 = 0x8000_4005_u32 as i32;
pub const E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;
pub const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
pub const NTE_NOT_FOUND: i32 = 0x8009_0011_u32 as i32;
pub const NTE_EXISTS: i32 = 0x8009_000F_u32 as i32;
pub const NTE_INVALID_PARAMETER: i32 = 0x8009_0027_u32 as i32;
pub const NTE_NOT_SUPPORTED: i32 = 0x8009_0029_u32 as i32;
pub const NTE_DEVICE_NOT_FOUND: i32 = 0x8009_0035_u32 as i32;
pub const NTE_USER_CANCELLED: i32 = 0x8009_0036_u32 as i32;

impl Refusal {
    /// The HRESULT returned to the OS. The values come from `WebAuthNGetErrorName` in webauthn.h, which says how the OS
    /// names each failure for the page: `NotAllowedError` for `NTE_DEVICE_NOT_FOUND`, `NTE_NOT_FOUND` and
    /// `NTE_USER_CANCELLED`; `InvalidStateError` for `NTE_EXISTS`; `ConstraintError` for `NTE_NOT_SUPPORTED`;
    /// `NotSupportedError` for `NTE_INVALID_PARAMETER`; `UnknownError` for any other value. A locked vault, an engine
    /// that is not running and an engine that refuses all end as `NotAllowedError`, the clean fallback. A code such as
    /// `NTE_DEVICE_NOT_READY` is deliberately not used for them: the OS reads it as `UnknownError`.
    pub fn hresult(self) -> i32 {
        match self {
            Refusal::Unverified | Refusal::Replay => E_ACCESSDENIED,
            Refusal::Malformed => NTE_INVALID_PARAMETER,
            Refusal::Unsupported => NTE_NOT_SUPPORTED,
            Refusal::Cancelled | Refusal::NotVerified => NTE_USER_CANCELLED,
            Refusal::NoCredential | Refusal::Ambiguous => NTE_NOT_FOUND,
            Refusal::Excluded => NTE_EXISTS,
            Refusal::VaultUnavailable | Refusal::EngineRefused => NTE_DEVICE_NOT_FOUND,
        }
    }
}

// --- cancellation ---------------------------------------------------------------------------------------------

/// One operation's cancel switch. `CancelOperation` trips it; the ceremony looks at it between its steps. The OS ends
/// its own verification prompt for a cancelled transaction, so nothing here waits on it.
#[derive(Default)]
pub struct CancelToken {
    cancelled: AtomicBool,
}

impl CancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

const SEEN_CAPACITY: usize = 1024;

/// The operations in flight and the transaction ids already used.
#[derive(Default)]
pub struct Registry {
    inner: Mutex<RegistryInner>,
}

#[derive(Default)]
struct RegistryInner {
    inflight: HashMap<[u8; 16], Arc<CancelToken>>,
    seen: VecDeque<[u8; 16]>,
}

/// Held for the life of an operation; leaving the scope removes it from the in-flight table.
pub struct InFlight {
    registry: Arc<Registry>,
    id: [u8; 16],
    pub token: Arc<CancelToken>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut guard = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.inflight.remove(&self.id);
    }
}

impl Registry {
    /// Starts an operation. A transaction id that was ever begun (within the last `SEEN_CAPACITY`) is a replay.
    pub fn begin(self: &Arc<Self>, id: [u8; 16]) -> Result<InFlight, Refusal> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.seen.contains(&id) {
            return Err(Refusal::Replay);
        }
        if guard.seen.len() >= SEEN_CAPACITY {
            guard.seen.pop_front();
        }
        guard.seen.push_back(id);
        let token = Arc::new(CancelToken::default());
        guard.inflight.insert(id, Arc::clone(&token));
        Ok(InFlight {
            registry: Arc::clone(self),
            id,
            token,
        })
    }

    /// `CancelOperation`: trips the matching operation. `false` when the id is not in flight (the operation may already
    /// be over, or never was ours).
    ///
    /// ASSUMPTION A4: the cancel request's own signature is not verified, as in the Microsoft sample, which matches the
    /// transaction id only. A forged cancel can only abort an operation; it cannot release anything.
    pub fn cancel(&self, id: &[u8; 16]) -> bool {
        let token = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.inflight.get(id).cloned()
        };
        match token {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }
}

// --- seams ----------------------------------------------------------------------------------------------------

/// Checks the OS's signature over an encoded request. Anything but a clean `true` refuses the operation.
pub trait RequestVerifier: Send + Sync {
    fn verify(&self, encoded_request: &[u8], signature: &[u8]) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The platform verified the person for this operation.
    Verified,
    /// Declined, retries exhausted, the result did not verify, or the platform's verification is not available or not
    /// set up.
    NotVerified,
    /// The person or the OS cancelled the prompt.
    Cancelled,
}

/// What the verification prompt tells the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The account, shown as the user name.
    pub username: String,
    /// What is about to happen and for which relying party.
    pub hint: String,
}

/// The person's pick among several passkeys that may answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// The index into the accounts shown.
    Picked(usize),
    Cancelled,
    /// There is no way to ask.
    Unavailable,
}

/// Has the platform verify the person and reports what happened. The verification must be bound to `op` (its
/// transaction and its encoded request): a result that does not verify against this request is [`Verdict::NotVerified`].
pub trait Prompter: Send + Sync {
    fn verify_user(&self, op: &Operation, prompt: &Prompt, cancel: &CancelToken) -> Verdict;
    /// Asks which of `accounts` signs in to `rp_id`. Text is already made safe to show. The pick is not a proof of the
    /// person: verification follows it.
    fn choose(
        &self,
        _op: &Operation,
        _rp_id: &str,
        _accounts: &[String],
        _cancel: &CancelToken,
    ) -> Choice {
        Choice::Unavailable
    }
}

/// Everything a ceremony needs. `methods` and `framing` are the app's choices: the names of its signing service's
/// methods and the response framing the OS expects from it.
pub struct Deps {
    pub engine: Box<dyn Engine>,
    pub verifier: Box<dyn RequestVerifier>,
    pub prompter: Box<dyn Prompter>,
    pub methods: Methods,
    pub framing: ResponseFraming,
}

// --- display text -----------------------------------------------------------------------------------------------

const MAX_SHOWN: usize = 64;

/// Text from a relying party (account names, RP ID) on its way to a security prompt: control characters and the
/// bidirectional override and isolate characters are dropped so a name cannot reorder or hide what the person
/// reads, and it is cut to `MAX_SHOWN` characters.
pub fn for_display(text: &str) -> String {
    let mut out = String::new();
    for (shown, c) in text
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .enumerate()
    {
        if shown >= MAX_SHOWN {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

fn account_label(name: &str, display: &str, rp_id: &str) -> String {
    let shown = if name.is_empty() { display } else { name };
    let label = for_display(shown);
    if label.is_empty() {
        for_display(rp_id)
    } else {
        label
    }
}

// --- ceremonies -------------------------------------------------------------------------------------------------

fn checked(deps: &Deps, op: &Operation, cancel: &CancelToken) -> Result<(), Refusal> {
    if cancel.is_cancelled() {
        return Err(Refusal::Cancelled);
    }
    if op.request_signature.is_empty()
        || op.encoded_request.is_empty()
        || !deps
            .verifier
            .verify(&op.encoded_request, &op.request_signature)
    {
        return Err(Refusal::Unverified);
    }
    Ok(())
}

fn prove_user(
    deps: &Deps,
    op: &Operation,
    cancel: &CancelToken,
    prompt: &Prompt,
) -> Result<(), Refusal> {
    match deps.prompter.verify_user(op, prompt, cancel) {
        Verdict::Verified if !cancel.is_cancelled() => Ok(()),
        Verdict::Cancelled | Verdict::Verified => Err(Refusal::Cancelled),
        Verdict::NotVerified => Err(Refusal::NotVerified),
    }
}

/// The engine answers "unlocked" or this is a refusal, asked before the person is asked for anything: a person who
/// proves themselves to a vault that cannot answer has been prompted for nothing.
fn require_unlocked(deps: &Deps) -> Result<(), Refusal> {
    let answer = deps.engine.call(deps.methods.status, json!({}))?;
    if engine::parse_status(&answer)? {
        return Ok(());
    }
    // Only a creation whose OS signature verified gets here, so nothing else raises the prompt. The status call above
    // is the one Windows polls, and it never unlocks anything.
    let unlocked = deps
        .engine
        .call(engine::UNLOCK_METHOD, json!({}))
        .ok()
        .and_then(|answer| engine::parse_status(&answer).ok());
    if unlocked == Some(true) {
        Ok(())
    } else {
        Err(Refusal::VaultUnavailable)
    }
}

/// `MakeCredential`: the CTAP2 response bytes to hand back to the OS.
pub fn make_credential(
    deps: &Deps,
    op: &Operation,
    cancel: &CancelToken,
) -> Result<Vec<u8>, Refusal> {
    checked(deps, op, cancel)?;
    let req = request::decode_make_credential(&op.encoded_request)?;
    require_unlocked(deps)?;
    let prompt = Prompt {
        username: account_label(&req.user.name, &req.user.display_name, &req.rp_id),
        hint: format!("Create a passkey for {}", for_display(&req.rp_id)),
    };
    prove_user(deps, op, cancel, &prompt)?;
    // The last point where a cancel prevents the credential from existing: once the engine stores it, a cancel
    // arriving afterwards leaves an unused passkey in the vault (REMAINING RISK R1, README).
    if cancel.is_cancelled() {
        return Err(Refusal::Cancelled);
    }
    let params = engine::create_params(
        &req.rp_id,
        &req.client_data_hash,
        &req.user,
        &req.algorithms,
        &req.exclude,
    );
    let answer = deps.engine.call(deps.methods.create, params)?;
    let created = engine::parse_created(&answer, &req.rp_id)?;
    if cancel.is_cancelled() {
        return Err(Refusal::Cancelled);
    }
    Ok(response::make_credential_response(
        &created.authenticator_data,
        deps.framing,
    ))
}

/// `GetAssertion`: the CTAP2 response bytes to hand back to the OS.
pub fn get_assertion(
    deps: &Deps,
    op: &Operation,
    cancel: &CancelToken,
) -> Result<Vec<u8>, Refusal> {
    checked(deps, op, cancel)?;
    let req = request::decode_get_assertion(&op.encoded_request)?;
    // The relying party named credentials and none of them can be ours: that is "no credential", never a fall
    // back to "any discoverable credential of this relying party". Checked before the engine is asked anything.
    if req.allow_requested && req.allow.is_empty() {
        return Err(Refusal::NoCredential);
    }

    let listed = deps.engine.call(
        deps.methods.list,
        engine::list_params(Some(&req.rp_id), &req.allow, Some(32)),
    )?;
    let candidates = engine::parse_candidates(&listed)?;
    // The plugin does not trust the engine's filtering alone: with an allow list, a candidate outside it is dropped.
    let eligible: Vec<_> = candidates
        .into_iter()
        .filter(|c| !req.allow_requested || req.allow.contains(&c.credential_id))
        .collect();
    let chosen = match eligible.as_slice() {
        [] => return Err(Refusal::NoCredential),
        [only] => only,
        several => {
            let accounts: Vec<String> = several
                .iter()
                .map(|c| account_label(&c.user_name, &c.user_display_name, &req.rp_id))
                .collect();
            let choice = deps
                .prompter
                .choose(op, &for_display(&req.rp_id), &accounts, cancel);
            match choice {
                Choice::Picked(index) => several.get(index).ok_or(Refusal::Ambiguous)?,
                Choice::Cancelled => return Err(Refusal::Cancelled),
                Choice::Unavailable => return Err(Refusal::Ambiguous),
            }
        }
    };
    if cancel.is_cancelled() {
        return Err(Refusal::Cancelled);
    }
    let prompt = Prompt {
        username: account_label(&chosen.user_name, &chosen.user_display_name, &req.rp_id),
        hint: format!("Sign in to {}", for_display(&req.rp_id)),
    };
    prove_user(deps, op, cancel, &prompt)?;
    if cancel.is_cancelled() {
        return Err(Refusal::Cancelled);
    }
    let params = engine::get_params(
        &req.rp_id,
        &req.client_data_hash,
        &req.allow,
        &chosen.credential_id,
    );
    let answer = deps.engine.call(deps.methods.get, params)?;
    let assertion = engine::parse_assertion(&answer, &req.rp_id, &chosen.credential_id)?;
    if cancel.is_cancelled() {
        return Err(Refusal::Cancelled);
    }
    Ok(response::get_assertion_response(
        &assertion.credential_id,
        &assertion.authenticator_data,
        &assertion.signature,
        assertion.user_handle.as_deref(),
        deps.framing,
    ))
}

/// Whether the vault can answer right now (the status method): the engine says so in so many words. A locked vault, an
/// engine that is not running and an answer that is not understood are all "locked".
pub fn vault_unlocked(engine: &dyn Engine, methods: &Methods) -> bool {
    engine
        .call(methods.status, json!({}))
        .ok()
        .and_then(|answer| engine::parse_status(&answer).ok())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::cbor::{array_header, bstr, int, map_header, tstr, uint};
    use base64ct::{Base64UrlUnpadded, Encoding};
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::sync::atomic::AtomicUsize;

    const STATUS: &str = "status";
    const LIST: &str = "list";
    const CREATE: &str = "create";
    const GET: &str = "get";
    const METHODS: Methods = Methods {
        status: STATUS,
        list: LIST,
        create: CREATE,
        get: GET,
    };

    struct Verifier(bool);
    impl RequestVerifier for Verifier {
        fn verify(&self, _: &[u8], _: &[u8]) -> bool {
            self.0
        }
    }

    struct Hello(Verdict, Arc<AtomicUsize>);
    impl Prompter for Hello {
        fn verify_user(&self, _: &Operation, _: &Prompt, _: &CancelToken) -> Verdict {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0
        }
    }

    /// An engine that records the methods it was asked and answers a fixed assertion.
    struct ScriptedEngine {
        calls: Arc<Mutex<Vec<String>>>,
        candidates: Vec<Vec<u8>>,
        unlocked: bool,
    }
    impl Engine for ScriptedEngine {
        fn call(&self, method: &str, _params: Value) -> Result<Value, EngineFailure> {
            self.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(method.to_string());
            let b64 = |b: &[u8]| Base64UrlUnpadded::encode_string(b);
            match method {
                STATUS => Ok(json!({ "unlocked": self.unlocked })),
                LIST => Ok(json!({"candidates": self.candidates.iter().map(|id| json!({
                    "credential_id": b64(id), "user_name": "ada", "user_display_name": "Ada"
                })).collect::<Vec<_>>()})),
                GET => {
                    let mut data = Sha256::digest(b"example.com").to_vec();
                    data.extend_from_slice(&[0x05, 0, 0, 0, 0]);
                    let mut sig = vec![0x30, 0x44];
                    sig.extend_from_slice(&[0x02; 68]);
                    Ok(json!({
                        "credential_id": b64(self.candidates.first().map(Vec::as_slice).unwrap_or(&[])),
                        "authenticator_data": b64(&data),
                        "signature": b64(&sig),
                        "user_handle": null,
                    }))
                }
                _ => Err(EngineFailure::Refused),
            }
        }
    }

    fn get_request() -> Vec<u8> {
        let mut out = Vec::new();
        map_header(&mut out, 3);
        uint(&mut out, 1);
        tstr(&mut out, "example.com");
        uint(&mut out, 2);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 3);
        array_header(&mut out, 0);
        out
    }

    fn make_request() -> Vec<u8> {
        let mut out = Vec::new();
        map_header(&mut out, 4);
        uint(&mut out, 1);
        bstr(&mut out, &[9u8; 32]);
        uint(&mut out, 2);
        map_header(&mut out, 1);
        tstr(&mut out, "id");
        tstr(&mut out, "example.com");
        uint(&mut out, 3);
        map_header(&mut out, 2);
        tstr(&mut out, "id");
        bstr(&mut out, &[5u8; 16]);
        tstr(&mut out, "name");
        tstr(&mut out, "ada");
        uint(&mut out, 4);
        array_header(&mut out, 1);
        map_header(&mut out, 2);
        tstr(&mut out, "alg");
        int(&mut out, -7);
        tstr(&mut out, "type");
        tstr(&mut out, "public-key");
        out
    }

    fn op(encoded_request: Vec<u8>) -> Operation {
        Operation {
            window: 0,
            transaction: [1; 16],
            encoded_request,
            request_signature: vec![1, 2, 3],
        }
    }

    fn deps(
        verified: bool,
        verdict: Verdict,
        candidates: Vec<Vec<u8>>,
        unlocked: bool,
    ) -> (Deps, Arc<Mutex<Vec<String>>>, Arc<AtomicUsize>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let prompts = Arc::new(AtomicUsize::new(0));
        (
            Deps {
                engine: Box::new(ScriptedEngine {
                    calls: Arc::clone(&calls),
                    candidates,
                    unlocked,
                }),
                verifier: Box::new(Verifier(verified)),
                prompter: Box::new(Hello(verdict, Arc::clone(&prompts))),
                methods: METHODS,
                framing: ResponseFraming::Bare,
            },
            calls,
            prompts,
        )
    }

    #[test]
    fn an_unverified_request_touches_neither_the_prompt_nor_the_engine() -> Result<(), Refusal> {
        let (d, calls, prompts) = deps(false, Verdict::Verified, vec![vec![7; 32]], true);
        let result = get_assertion(&d, &op(get_request()), &CancelToken::default());
        assert_eq!(result, Err(Refusal::Unverified));
        assert!(calls.lock().map(|c| c.is_empty()).unwrap_or(false));
        assert_eq!(prompts.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn a_missing_signature_is_unverified_even_if_the_verifier_would_pass() -> Result<(), Refusal> {
        let (d, _, _) = deps(true, Verdict::Verified, vec![vec![7; 32]], true);
        let mut o = op(get_request());
        o.request_signature.clear();
        assert_eq!(
            get_assertion(&d, &o, &CancelToken::default()),
            Err(Refusal::Unverified)
        );
        Ok(())
    }

    #[test]
    fn verification_declined_never_reaches_the_signing_call() -> Result<(), Refusal> {
        let (d, calls, prompts) = deps(true, Verdict::NotVerified, vec![vec![7; 32]], true);
        let result = get_assertion(&d, &op(get_request()), &CancelToken::default());
        assert_eq!(result, Err(Refusal::NotVerified));
        assert_eq!(prompts.load(Ordering::SeqCst), 1);
        let seen = calls.lock().map(|c| c.clone()).unwrap_or_default();
        assert_eq!(seen, vec![LIST.to_string()]);
        Ok(())
    }

    #[test]
    fn happy_path_lists_then_prompts_then_signs() -> Result<(), Refusal> {
        let (d, calls, _) = deps(true, Verdict::Verified, vec![vec![7; 32]], true);
        let result = get_assertion(&d, &op(get_request()), &CancelToken::default());
        assert!(result.is_ok());
        let seen = calls.lock().map(|c| c.clone()).unwrap_or_default();
        assert_eq!(seen, vec![LIST.to_string(), GET.to_string()]);
        Ok(())
    }

    #[test]
    fn several_candidates_without_a_chooser_are_refused_before_the_prompt() -> Result<(), Refusal> {
        let (d, _, prompts) = deps(
            true,
            Verdict::Verified,
            vec![vec![7; 32], vec![8; 32]],
            true,
        );
        assert_eq!(
            get_assertion(&d, &op(get_request()), &CancelToken::default()),
            Err(Refusal::Ambiguous)
        );
        assert_eq!(prompts.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn no_candidate_is_a_refusal() -> Result<(), Refusal> {
        let (d, _, _) = deps(true, Verdict::Verified, vec![], true);
        assert_eq!(
            get_assertion(&d, &op(get_request()), &CancelToken::default()),
            Err(Refusal::NoCredential)
        );
        Ok(())
    }

    #[test]
    fn a_cancelled_token_stops_before_verification() -> Result<(), Refusal> {
        let (d, calls, prompts) = deps(true, Verdict::Verified, vec![vec![7; 32]], true);
        let token = CancelToken::default();
        token.cancel();
        assert_eq!(
            get_assertion(&d, &op(get_request()), &token),
            Err(Refusal::Cancelled)
        );
        assert!(calls.lock().map(|c| c.is_empty()).unwrap_or(false));
        assert_eq!(prompts.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn a_locked_vault_stops_a_creation_before_the_person_is_asked() -> Result<(), Refusal> {
        let (d, calls, prompts) = deps(true, Verdict::Verified, vec![], false);
        let result = make_credential(&d, &op(make_request()), &CancelToken::default());
        assert_eq!(result, Err(Refusal::VaultUnavailable));
        assert_eq!(prompts.load(Ordering::SeqCst), 0);
        let seen = calls.lock().map(|c| c.clone()).unwrap_or_default();
        // It asked to unlock, was not unlocked, and created nothing.
        assert_eq!(
            seen,
            vec![STATUS.to_string(), engine::UNLOCK_METHOD.to_string()]
        );
        Ok(())
    }

    #[test]
    fn the_fallbacks_are_not_allowed_errors_to_the_page() -> Result<(), Refusal> {
        // webauthn.h `WebAuthNGetErrorName`: these three are `NotAllowedError`.
        let not_allowed = [NTE_DEVICE_NOT_FOUND, NTE_NOT_FOUND, NTE_USER_CANCELLED];
        for refusal in [
            Refusal::VaultUnavailable,
            Refusal::EngineRefused,
            Refusal::NoCredential,
            Refusal::Ambiguous,
            Refusal::Cancelled,
            Refusal::NotVerified,
        ] {
            assert!(not_allowed.contains(&refusal.hresult()), "{refusal:?}");
        }
        assert_eq!(Refusal::Excluded.hresult(), NTE_EXISTS);
        Ok(())
    }

    #[test]
    fn transaction_ids_cannot_be_replayed_and_cancel_finds_the_live_one() -> Result<(), Refusal> {
        let registry = Arc::new(Registry::default());
        let first = registry.begin([5; 16]);
        assert!(first.is_ok());
        assert!(matches!(registry.begin([5; 16]), Err(Refusal::Replay)));
        assert!(registry.cancel(&[5; 16]));
        assert!(first.map(|f| f.token.is_cancelled()).unwrap_or(false));
        // After the operation ends the id is still burnt, and cancel no longer finds it.
        assert!(!registry.cancel(&[5; 16]));
        assert!(matches!(registry.begin([5; 16]), Err(Refusal::Replay)));
        Ok(())
    }

    #[test]
    fn display_text_loses_bidi_overrides_and_controls() -> Result<(), Refusal> {
        assert_eq!(for_display("a\u{202E}b\u{0007}c"), "abc");
        assert_eq!(for_display(&"x".repeat(200)).chars().count(), MAX_SHOWN + 1);
        Ok(())
    }

    struct Picks(Choice);
    impl Prompter for Picks {
        fn verify_user(&self, _: &Operation, _: &Prompt, _: &CancelToken) -> Verdict {
            Verdict::Verified
        }
        fn choose(&self, _: &Operation, _: &str, accounts: &[String], _: &CancelToken) -> Choice {
            assert_eq!(accounts.len(), 2);
            self.0
        }
    }

    #[test]
    fn several_candidates_sign_with_the_one_picked_and_a_cancel_signs_nothing() {
        let first = vec![1u8; 16];
        let run = |choice| {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let deps = Deps {
                engine: Box::new(ScriptedEngine {
                    calls: Arc::clone(&calls),
                    candidates: vec![first.clone(), vec![2u8; 16]],
                    unlocked: true,
                }),
                verifier: Box::new(Verifier(true)),
                prompter: Box::new(Picks(choice)),
                methods: METHODS,
                framing: ResponseFraming::Bare,
            };
            let op = Operation {
                window: 0,
                transaction: [1; 16],
                encoded_request: get_request(),
                request_signature: vec![1],
            };
            let result = get_assertion(&deps, &op, &CancelToken::default());
            let signed = calls
                .lock()
                .map(|c| c.iter().any(|m| m == GET))
                .unwrap_or(false);
            (result.map(|_| ()), signed)
        };
        assert_eq!(run(Choice::Picked(0)), (Ok(()), true));
        assert_eq!(run(Choice::Cancelled), (Err(Refusal::Cancelled), false));
        assert_eq!(run(Choice::Picked(9)), (Err(Refusal::Ambiguous), false));
    }

    #[test]
    fn a_locked_vault_is_unlocked_for_a_creation_and_never_by_the_status_call() {
        struct Locked(Arc<Mutex<Vec<String>>>, bool);
        impl Engine for Locked {
            fn call(&self, method: &str, _: Value) -> Result<Value, EngineFailure> {
                if let Ok(mut calls) = self.0.lock() {
                    calls.push(method.to_string());
                }
                match method {
                    STATUS => Ok(json!({ "unlocked": false })),
                    engine::UNLOCK_METHOD => Ok(json!({ "unlocked": self.1 })),
                    _ => Err(EngineFailure::Refused),
                }
            }
        }
        for unlocks in [true, false] {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let deps = Deps {
                engine: Box::new(Locked(Arc::clone(&calls), unlocks)),
                verifier: Box::new(Verifier(true)),
                prompter: Box::new(Picks(Choice::Cancelled)),
                methods: METHODS,
                framing: ResponseFraming::Bare,
            };
            let got = require_unlocked(&deps);
            assert_eq!(got.is_ok(), unlocks);
            assert!(!vault_unlocked(deps.engine.as_ref(), &METHODS));
            let asked = calls.lock().map(|c| c.clone()).unwrap_or_default();
            assert_eq!(asked, [STATUS, engine::UNLOCK_METHOD, STATUS]);
        }
    }
}
