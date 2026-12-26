//! Approval of paid drafts and of assets for delivery. The host registers each draft kind it
//! approves with [`register_kind`] (for example recipes, video templates, training plans, or a
//! human-eyes release whose draft id is the hex of the asset's content hash); `blender_finish`
//! (a Blender product spec's finish confirmation) and `eyes` (the human-eyes release of an asset
//! for delivery, [`eyes`]) are built in.
//!
//! Preflight issues a single-use challenge (a random nonce from the operating system's generator,
//! the SHA-256 of the draft's canonical inputs, an expiry). If the OS random source fails, no
//! challenge is issued. `approve` is refused unless it carries a token that only a holder of the
//! launch secret can mint: `HMAC-SHA256(secret, kind | draft id | input hash | nonce)`. The secret
//! is the per-launch value the app shell passes the sidecar it spawned
//! (`InitPayload::approval_secret`) on the FIRST frame after start, once; the engine keeps it in
//! memory. An engine that holds no secret (the plain CLI, another app's engine, an agent's shell)
//! answers `approval_requires_app`; `operator_approved: true` alone is refused everywhere.
//!
//! WHAT THIS GUARANTEES: a caller of the engine's commands that does not hold the launch secret
//! cannot approve; a token is bound to its kind, draft id, input hash and nonce, expires after
//! [`CHALLENGE_TTL_SECS`], and approves once (the `.used` marker is created with `create_new`).
//!
//! PARENT BINDING (release builds): `arm` refuses a secret unless the engine's parent process is an
//! executable in the engine's own folder (the app shell, which ships its sidecar beside itself) and not
//! an engine or interpreter; an unreadable parent is refused (`Arm::ParentRefused`). A shell, script or
//! agent that starts its own engine is therefore refused unless it can place a program in the install
//! folder. OS probes use absolute paths so a PATH override cannot fake the parent.
//!
//! WHAT THIS DOES NOT GUARANTEE: the engine cannot authenticate its parent, and a per-launch
//! in-memory secret cannot be verified after that launch ends. Any process running as the same user
//! with file and shell access can start its own `<engine> --stdio`, send it an Init frame
//! with a secret it chose, request a challenge, mint the token (the HMAC construction is public)
//! and approve against the real data folder, or write the challenge, marker and sidecar files
//! directly. This mechanism is not a boundary against arbitrary local code; it binds approvals made
//! THROUGH THE ENGINE'S COMMANDS, which is how the shipped agent plugin and other apps reach
//! the host app.
//!
//! The record is honest rather than enforcing: every approval stores `channel: "sidecar_secret"`
//! (approved with a secret delivered over stdio; this says nothing about WHO delivered it) plus
//! `parent_pid` and `parent_exe`, the engine's own view of its parent process read from the OS when
//! the secret was accepted (null when unreadable). An approval made under the installed app shows
//! the app's executable; one made through a hand-started sidecar shows a shell or script. Nothing
//! enforces on these fields; they exist so the two can be told apart afterwards.
//!
//! Recipe, template and video-draft approvals are review state. `generate` does not check them, so
//! they do not gate a spend. What bounds a spend is the spend limits, the stored key and, for
//! character training, the token consumed immediately before the paid call.
//!
//! Test minting: a DEBUG build also accepts `RIGHTKIT_APPROVAL_TEST_SECRET`, and only with an
//! explicit data folder that, after canonicalising both paths (symlinks and `..` resolved, compared
//! case-insensitively on macOS and Windows), is not the user's real one; a folder that cannot be
//! canonicalised is refused. No environment marker (`RIGHTKIT_QA`) enables it, and a release build
//! ignores the variable entirely. Approvals made that way record `channel: "test_secret"`.
//!
//! State: a challenge is a request in the `rightkit-approvals` core's [`FileStore`] under
//! `<data>/approvals/<kind>/`, one file per nonce, bound to the draft id and its input hash with
//! the challenge's expiry; it is consumed by the core's single-use rule
//! (`rightkit_approvals::rules::take` with the launch-secret token as its [`Proof`]), which
//! creates a `.used` marker with `create_new` (atomic, so two racing approvals cannot both win).
//! Flat challenges issued before the core migration remain usable until their original expiry.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rightkit_media_gen::host::approval as proto;
use serde_json::{json, Map, Value};

use rightkit_approvals::{
    rules, Binding, Error, FileStore, Proof, Record, Refusal, Request, Store,
};
use rightkit_media_gen::avatars::{price_approval_inputs, PRICE_KINDS};
use rightkit_media_gen::voices;
use rightkit_media_gen::{Context, GenError, GenResult};

/// The token primitives (mint, verify, input hash, challenge and receipt files) shared by the
/// shell that mints and the engine that verifies.
pub use rightkit_media_gen::host::approval as token;

pub mod eyes;
pub mod shell;

pub const COMMANDS: &[&str] = &[
    "studio.approvals.challenge",
    "studio.blender.spec.preflight",
    "studio.blender.spec.approve",
];

/// How long a challenge stays valid.
pub const CHALLENGE_TTL_SECS: u64 = 30 * 60;

/// Channel recorded for an approval made with a secret delivered over the sidecar's stdio.
pub const CHANNEL_SIDECAR: &str = "sidecar_secret";
/// Channel recorded for an approval made with the debug-only test secret.
pub const CHANNEL_TEST: &str = "test_secret";

/// The engine's own view of its parent process: for the record only, never for enforcement.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    pub parent_pid: Option<u32>,
    pub parent_exe: Option<String>,
}

struct Armed {
    secret: String,
    origin: Origin,
}

static ARMED: OnceLock<Armed> = OnceLock::new();

/// Result of offering the engine a secret.
#[derive(Debug, PartialEq, Eq)]
pub enum Arm {
    Armed,
    TooShort,
    AlreadyArmed,
    /// Release builds only: the engine's parent is not the app executable that ships beside it, so
    /// the secret came from a hand-started engine (a shell, script or agent) and is refused.
    ParentRefused,
}

/// "the app", or "the <name> app" when the host named itself (`MediaHostConfig::app_name`).
pub(crate) fn in_the_app() -> String {
    match rightkit_media_gen::host::media_config().app_name.as_deref() {
        Some(name) => format!("the {name} app"),
        None => "the app".to_string(),
    }
}

static ENGINE_STEM_PREFIX: OnceLock<String> = OnceLock::new();

/// Name the host's engine executables once at startup: with a prefix set (lower case, such as
/// `genright-engine`), a parent whose file stem starts with it is refused as an engine, and the
/// default rule's extra refusal of every stem ending in `-engine` no longer applies (an app shell
/// or another product's engine that is not named like this host's is accepted, as long as it sits
/// beside the engine binary). Default: unset, so the rule refuses stems that start with this
/// engine's own stem and stems that end in `-engine`. Returns the rejected prefix when one is
/// already set, or when `prefix` is empty.
pub fn set_engine_stem_prefix(prefix: &str) -> Result<(), String> {
    let prefix = prefix.trim().to_lowercase();
    if prefix.is_empty() {
        return Err(prefix);
    }
    ENGINE_STEM_PREFIX.set(prefix)
}

static APP_PROGRAM: OnceLock<String> = OnceLock::new();

/// Name the app's own program once at startup, without folder or `.exe` (such as `GenRight`). From
/// then on only a parent with exactly that file stem, beside the engine, is the app; case is
/// ignored. Default: unset, so every program beside the engine is accepted that is not an engine or
/// a known command interpreter; a host should set this. Returns the rejected name when one is
/// already set, or when `name` is empty.
pub fn set_app_program(name: &str) -> Result<(), String> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return Err(name);
    }
    APP_PROGRAM.set(name)
}

/// True when `parent_exe` is the app shell: an executable in the same folder as this engine binary
/// (the app bundles its sidecar next to its own executable) that is not itself an engine or a
/// command interpreter. An unreadable parent is not the app. Pure, so it is tested without a
/// process tree. The engine-name refusal follows [`set_engine_stem_prefix`]; with
/// [`set_app_program`] only that program is accepted.
pub fn parent_is_app(parent_exe: Option<&str>, engine_exe: &Path) -> bool {
    let Some(parent) = parent_exe
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
    else {
        return false;
    };
    let (Some(parent_dir), Some(engine_dir)) = (parent.parent(), engine_exe.parent()) else {
        return false;
    };
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if !same_path(&resolve(parent_dir), &resolve(engine_dir)) {
        return false;
    }
    let stem = parent
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let engine_stem = engine_exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    stem_is_app(
        &stem,
        &engine_stem,
        ENGINE_STEM_PREFIX.get().map(String::as_str),
        APP_PROGRAM.get().map(String::as_str),
    )
}

/// The name half of [`parent_is_app`]; every argument is lower case.
fn stem_is_app(
    stem: &str,
    engine_stem: &str,
    engine_prefix: Option<&str>,
    app_program: Option<&str>,
) -> bool {
    if app_program.is_some_and(|app| app != stem) {
        return false;
    }
    let denied = [
        "sh",
        "bash",
        "zsh",
        "fish",
        "dash",
        "ash",
        "ksh",
        "csh",
        "tcsh",
        "busybox",
        "env",
        "osascript",
        "python",
        "python2",
        "python3",
        "node",
        "powershell",
        "pwsh",
        "cmd",
        "perl",
        "ruby",
    ];
    let engine_named = match engine_prefix {
        Some(prefix) => stem.starts_with(prefix),
        None => stem.ends_with("-engine"),
    };
    !(stem.is_empty()
        || (!engine_stem.is_empty() && stem.starts_with(engine_stem))
        || engine_named
        || denied.contains(&stem))
}

/// Arm this engine process with the secret delivered over stdio. The caller (the stdio loop) offers
/// it only from the first frame after start; first call wins, a later one is `AlreadyArmed` and
/// changes nothing; a secret shorter than [`proto::MIN_SECRET_LEN`] is `TooShort`. The parent
/// process is read from the OS now and stored with the secret for the approval record.
pub fn arm(secret: &str) -> Arm {
    if secret.len() < proto::MIN_SECRET_LEN {
        return Arm::TooShort;
    }
    if ARMED.get().is_some() {
        return Arm::AlreadyArmed;
    }
    let origin = parent_origin();
    // Enforced in every build: only the app shell that spawned this engine may arm it.
    let engine = std::env::current_exe().unwrap_or_default();
    if !parent_is_app(origin.parent_exe.as_deref(), &engine) {
        return Arm::ParentRefused;
    }
    let armed = Armed {
        secret: secret.to_string(),
        origin,
    };
    if ARMED.set(armed).is_ok() {
        Arm::Armed
    } else {
        Arm::AlreadyArmed
    }
}

/// Best-effort read of the parent process id and executable path from the OS. Any failure is null.
pub fn parent_origin() -> Origin {
    let me = std::process::id();
    let parent_pid = rightkit_child_process::process_table()
        .ok()
        .and_then(|table| {
            table
                .into_iter()
                .find(|e| e.pid == me)
                .map(|e| e.parent_pid)
        })
        .filter(|p| *p != 0);
    let parent_exe = parent_pid
        .and_then(std::num::NonZeroU32::new)
        .and_then(|pid| {
            rightkit_child_process::AdoptedIdentity::capture(pid)
                .ok()
                .flatten()
        })
        .and_then(|identity| identity.exe().map(|p| p.to_string_lossy().into_owned()));
    Origin {
        parent_pid,
        parent_exe,
    }
}

/// The secret this process may verify against, the channel it records and the parent it saw.
fn active_secret() -> Option<(String, &'static str, Origin)> {
    if let Some(armed) = ARMED.get() {
        return Some((armed.secret.clone(), CHANNEL_SIDECAR, armed.origin.clone()));
    }
    test_secret().map(|secret| (secret, CHANNEL_TEST, parent_origin()))
}

/// Resolve a folder for comparison: symlinks and `..` resolved. The real per-user folder may not
/// exist yet; then its nearest existing ancestor is resolved and the remaining names appended, so
/// the comparison still has a definite answer. `None` when nothing can be resolved.
fn resolve_folder(path: &Path, allow_missing_tail: bool) -> Option<PathBuf> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    if !allow_missing_tail {
        return None;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path.to_path_buf();
    loop {
        let name = cursor.file_name()?.to_os_string();
        tail.push(name);
        cursor = cursor.parent()?.to_path_buf();
        if let Ok(mut base) = std::fs::canonicalize(&cursor) {
            for part in tail.iter().rev() {
                base.push(part);
            }
            return Some(base);
        }
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// True when `explicit` is, or cannot be shown not to be, the `real` per-user folder: both are
/// canonicalised (an explicit folder that cannot be is refused; so is a real folder with no
/// resolvable ancestor) and compared case-insensitively on macOS and Windows.
pub fn folder_is_or_may_be_real(explicit: &Path, real: &Path) -> bool {
    match (resolve_folder(explicit, false), resolve_folder(real, true)) {
        (Some(e), Some(r)) => same_path(&e, &r),
        _ => true,
    }
}

/// Release builds have no test secret: this stub is all they contain.
fn test_secret() -> Option<String> {
    None
}

/// What a caller presented with `approve`, already checked to be possible at all.
pub struct Gate {
    secret: String,
    channel: &'static str,
    origin: Origin,
    token: String,
    nonce: String,
}

/// First check of every approve: this engine can verify, and the caller brought a token.
/// Runs before the draft is read, so a caller without the launch secret learns nothing.
pub fn gate(input: &Value) -> GenResult<Gate> {
    let refusal = || {
        GenError::new(
            "approval_requires_app",
            format!(
                "Approval is a user action in {}. Approve this draft in the app; an agent, the plain engine CLI or `operator_approved: true` cannot approve it.",
                in_the_app()
            ),
        )
    };
    let (secret, channel, origin) = active_secret().ok_or_else(refusal)?;
    let text = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let token = text("approval_token").ok_or_else(refusal)?;
    let nonce = text("approval_nonce").ok_or_else(|| {
        GenError::new(
            "approval_nonce_mismatch",
            "approve needs the approval_nonce of the challenge the token was minted for",
        )
    })?;
    Ok(Gate {
        secret,
        channel,
        origin,
        token: token.to_string(),
        nonce: nonce.to_string(),
    })
}

// ---------------------------------------------------------------------------
// Canonical hashing
// ---------------------------------------------------------------------------

/// SHA-256 of the canonical JSON of a draft's approval inputs (shared with providers that verify
/// receipts: see `rightkit_media_gen::host::approval::input_hash`).
pub fn input_hash(inputs: &Value) -> String {
    proto::input_hash(inputs)
}

// ---------------------------------------------------------------------------
// Challenge store: the core's file store and single-use rule
// ---------------------------------------------------------------------------

fn iso_now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn os_user() -> String {
    ["USER", "USERNAME", "LOGNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| "unknown".into())
}

/// The core file store under `<data>/approvals`: one challenge per file at
/// `<kind>/<draft id>.<nonce>.json`, consumed by its `.used` marker (the layout
/// `rightkit_media_gen::host::approval::receipt_valid` reads).
fn store(ctx: &Context) -> FileStore {
    FileStore::new(ctx.data_dir.join("approvals"))
}

fn core_error(e: Refusal) -> GenError {
    GenError::new(e.code, e.message)
}

/// The challenge request: id = nonce, binding = (input hash, draft id), deadline
/// [`CHALLENGE_TTL_SECS`] from now.
fn challenge_request(kind: &str, draft_id: &str, nonce: &str, input_hash: &str) -> Request {
    let created = rightkit_approvals::now_ms();
    let expires = created + CHALLENGE_TTL_SECS * 1000;
    Request {
        id: nonce.to_string(),
        kind: kind.to_string(),
        binding: Binding {
            args: input_hash.to_string(),
            destination: draft_id.to_string(),
            expires_ms: expires,
            revision: 0,
        },
        created_ms: created,
        expires_ms: expires,
        ..Request::default()
    }
}

/// Issue a fresh challenge for a draft. `inputs` is the kind's approval-input view of the draft;
/// `legacy_hash` is the draft's existing audit hash, echoed so the UI can compare what it showed.
pub fn issue(
    ctx: &Context,
    kind: &str,
    draft_id: &str,
    inputs: &Value,
    legacy_hash: &str,
) -> GenResult<Value> {
    let nonce = rightkit_daemon::PrivateSecret::generate()
        .map(|secret| secret.expose().to_string())
        .map_err(|e| {
            GenError::new(
                "approval_entropy",
                format!("{e}; no approval challenge was issued"),
            )
        })?;
    let mut request = challenge_request(kind, draft_id, &nonce, &input_hash(inputs));
    request.detail = json!({"legacy_hash": legacy_hash, "created_at": iso_now()});
    let store = store(ctx);
    store.path_of(kind, draft_id, &nonce).map_err(core_error)?;
    store
        .insert(&Record::pending(request.clone()))
        .map_err(core_error)?;
    Ok(json!({
        "nonce": nonce,
        "input_hash": request.binding.args,
        "legacy_hash": legacy_hash,
        "expires_unix": request.expires_ms / 1000,
        "single_use": true,
    }))
}

/// [`issue`] plus the `kind` and `draft_id` the app needs to mint against.
pub fn issue_labeled(
    ctx: &Context,
    kind: &str,
    draft_id: &str,
    inputs: &Value,
    legacy_hash: &str,
) -> GenResult<Value> {
    let mut challenge = issue(ctx, kind, draft_id, inputs, legacy_hash)?;
    if let Some(map) = challenge.as_object_mut() {
        map.insert("kind".into(), json!(kind));
        map.insert("draft_id".into(), json!(draft_id));
    }
    Ok(challenge)
}

/// The launch-secret proof: the presented token is the HMAC the app shell minted over the
/// challenge's kind, draft id, input hash and nonce.
struct LaunchToken<'a>(&'a Gate);

impl Proof for LaunchToken<'_> {
    fn verify(&self, record: &Record) -> rightkit_approvals::Result<()> {
        let request = &record.request;
        if proto::token_matches(
            &self.0.secret,
            &request.kind,
            &request.binding.destination,
            &request.binding.args,
            &request.id,
            &self.0.token,
        ) {
            Ok(())
        } else {
            Err(Refusal::new(
                "approval_token_invalid",
                "The approval token does not match this draft, its challenge and the app's secret.",
            ))
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyChallenge {
    kind: String,
    draft_id: String,
    nonce: String,
    input_hash: String,
    #[serde(rename = "legacy_hash")]
    _legacy_hash: String,
    created_at: String,
    created_unix: u64,
    expires_unix: u64,
}

// This format belongs to the media host, not the generic approval store. Both old and new
// writers claim the same .used file exclusively, including across a rolling upgrade.
fn consume_legacy(
    path: &Path,
    bytes: &[u8],
    gate: &Gate,
    kind: &str,
    draft_id: &str,
    current: &str,
    now: u64,
) -> GenResult<()> {
    let mismatch = || {
        GenError::new(
            "approval_nonce_mismatch",
            "Approval challenge is malformed or does not match this draft.",
        )
    };
    let old: LegacyChallenge = serde_json::from_slice(bytes).map_err(|_| mismatch())?;
    if old.kind != kind
        || old.draft_id != draft_id
        || old.nonce != gate.nonce
        || old.created_at.is_empty()
        || old.created_unix.checked_add(CHALLENGE_TTL_SECS) != Some(old.expires_unix)
        || old.input_hash.len() != 64
        || !old.input_hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(mismatch());
    }
    if !proto::token_matches(
        &gate.secret,
        kind,
        draft_id,
        &old.input_hash,
        &gate.nonce,
        &gate.token,
    ) {
        return Err(GenError::new(
            "approval_token_invalid",
            "The approval token does not match this draft, its challenge and the app's secret.",
        ));
    }
    if old.input_hash != current {
        return Err(GenError::new(
            "approval_input_changed",
            "The draft's inputs changed after the challenge was issued; preflight again.",
        ));
    }
    if old.expires_unix < now / 1000 {
        return Err(GenError::new(
            "approval_expired",
            "The approval challenge expired; ask the app for a new one.",
        ));
    }
    let mut marker = path.as_os_str().to_os_string();
    marker.push(".used");
    let marker = PathBuf::from(marker);
    match rightkit_fs::create_private_new(&marker) {
        Ok(mut file) => {
            use std::io::Write;
            // The exclusive marker creation consumes the token. Its timestamp is diagnostic.
            let _ = writeln!(file, "{}", iso_now());
            Ok(())
        }
        Err(e) if e.kind() == Some(std::io::ErrorKind::AlreadyExists) => Err(GenError::new(
            "approval_token_used",
            "This approval token was already used; a token approves once.",
        )),
        Err(e) => Err(GenError::new("io", format!("{}: {e}", marker.display()))),
    }
}

/// Verify the presented token against its challenge and the draft as it is now, then consume the
/// challenge (the core's single-use rule, `rightkit_approvals::rules::take`). Call after the
/// draft's own integrity checks. Returns the approval record to store.
pub fn consume(
    ctx: &Context,
    gate: &Gate,
    kind: &str,
    draft_id: &str,
    inputs: &Value,
    legacy_hash: &str,
) -> GenResult<Value> {
    let mismatch = || {
        GenError::new(
            "approval_nonce_mismatch",
            "No approval challenge matches that nonce for this draft; ask the app for a new one.",
        )
    };
    let current = input_hash(inputs);
    let presented = challenge_request(kind, draft_id, &gate.nonce, &current);
    let store = store(ctx);
    let path = store
        .path_of(kind, draft_id, &gate.nonce)
        .map_err(core_error)?;
    // Read the exact path first: a matching nonce in another draft is never a fallback.
    let bytes = std::fs::read(&path).map_err(|_| mismatch())?;
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| mismatch())?;
    let object = body.as_object().ok_or_else(mismatch)?;
    let legacy = !object.contains_key("record");
    if !legacy
        && [
            "kind",
            "draft_id",
            "legacy_hash",
            "created_at",
            "created_unix",
            "expires_unix",
        ]
        .iter()
        .any(|key| object.contains_key(*key))
    {
        return Err(mismatch());
    }
    if !legacy {
        let request = &body["record"]["request"];
        if body["nonce"].as_str() != Some(gate.nonce.as_str())
            || request["id"].as_str() != Some(gate.nonce.as_str())
            || request["kind"].as_str() != Some(kind)
            || request["binding"]["destination"].as_str() != Some(draft_id)
            || body["input_hash"] != request["binding"]["args"]
        {
            return Err(mismatch());
        }
    }
    // Only the challenge's own expiry counts (`Binding::check`); the presented one is ignored.
    let now = rightkit_approvals::now_ms();
    if legacy {
        consume_legacy(&path, &bytes, gate, kind, draft_id, &current, now)?;
    } else {
        rules::take(
            &store,
            &gate.nonce,
            &presented,
            Some(&LaunchToken(gate)),
            false,
            now,
        )
        .map_err(|e| match e {
            Error::Unknown | Error::Different => mismatch(),
            Error::Changed => GenError::new(
                "approval_input_changed",
                "The draft's inputs changed after the challenge was issued; preflight again.",
            ),
            Error::Expired => GenError::new(
                "approval_expired",
                "The approval challenge expired; ask the app for a new one.",
            ),
            Error::Used | Error::Denied => GenError::new(
                "approval_token_used",
                "This approval token was already used; a token approves once.",
            ),
            other => core_error(other.refusal()),
        })?;
    }
    Ok(json!({
        "channel": gate.channel,
        "parent_pid": gate.origin.parent_pid,
        "parent_exe": gate.origin.parent_exe,
        "approved_by": os_user(),
        "approved_at": iso_now(),
        "approved_unix": now / 1000,
        "input_hash": current,
        "legacy_hash": legacy_hash,
        "nonce": gate.nonce,
        "kind": kind,
    }))
}

/// Let `rightkit-media-gen` ask for these approvals before it uploads a local file or starts an
/// unpriced spend. Call it once at startup; without it both are refused. Returns `false` when a
/// check is already installed.
pub fn install_consent_check() -> bool {
    proto::set_consent_check(take_consent).is_ok()
}

fn take_consent(
    ctx: &Context,
    kind: &str,
    id: &str,
    inputs: &Value,
    request: &Value,
) -> GenResult<()> {
    consume(ctx, &gate(request)?, kind, id, inputs, id).map(drop)
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// `studio.approvals.challenge {kind, draft_id, params?}` (`params` for the kinds that need the request itself): a fresh single-use challenge for the draft as it
/// stands. Anyone may ask; the challenge alone approves nothing.
/// Resolves a host draft kind's approval inputs: `(ctx, draft_id, params)` to
/// `(inputs, legacy hash)`, where `inputs` is the kind's approval-input view of the draft as it
/// stands and `legacy hash` its existing audit hash.
pub type InputsResolver = fn(&Context, &str, &Value) -> GenResult<(Value, String)>;

fn resolvers() -> &'static std::sync::Mutex<std::collections::BTreeMap<String, InputsResolver>> {
    static RESOLVERS: OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<String, InputsResolver>>,
    > = OnceLock::new();
    RESOLVERS.get_or_init(Default::default)
}

/// Register the inputs resolver of a host draft kind (`recipes`, `eyes`, ...). A later
/// registration of the same kind replaces the earlier one. `blender_finish`, `eyes`, `fal_upload` and
/// the avatar price and voice clone kinds are built in.
pub fn register_kind(kind: &str, resolver: InputsResolver) {
    resolvers()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(kind.to_string(), resolver);
}

fn handle_challenge(ctx: &Context, input: &Value) -> GenResult<Value> {
    let kind = input
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = input
        .get("draft_id")
        .or_else(|| input.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = input.get("params").unwrap_or(&Value::Null);
    let (inputs, legacy) = if kind == proto::BLENDER_KIND {
        blender_inputs(params, id).map(|(_, inputs, hash)| (inputs, hash))?
    } else if kind == eyes::KIND {
        eyes::approval_inputs(ctx, params, id)?
    } else if kind == rightkit_media_gen::fal_storage::UPLOAD_KIND {
        rightkit_media_gen::api::upload_approval_inputs(ctx, params, id)?
    } else if PRICE_KINDS.contains(&kind) {
        price_approval_inputs(ctx, kind, params, id)?
    } else if kind == voices::CLONE_KIND {
        voices::clone_approval_inputs(ctx, params, id)?
    } else {
        let resolver = resolvers()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(kind)
            .copied();
        match resolver {
            Some(resolve) => resolve(ctx, id, params)?,
            None => {
                let mut known: Vec<String> = resolvers()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .keys()
                    .cloned()
                    .collect();
                known.push(proto::BLENDER_KIND.to_string());
                known.push(eyes::KIND.to_string());
                known.push(rightkit_media_gen::fal_storage::UPLOAD_KIND.to_string());
                known.extend(PRICE_KINDS.map(String::from));
                known.push(voices::CLONE_KIND.to_string());
                return Err(GenError::new(
                    "invalid_input",
                    format!("unknown approval kind \"{kind}\" ({})", known.join(", ")),
                ));
            }
        }
    };
    issue_labeled(ctx, kind, id, &inputs, &legacy)
}

// ---------------------------------------------------------------------------
// Blender product spec: the finish confirmation as an in-app approval
// ---------------------------------------------------------------------------
//
// `local_blender.rs` adopts a render only for a product spec its owner confirmed and whose finishes
// they approved. Those used to be booleans any caller could write into the spec file. Now one
// approval (kind `blender_finish`, draft id = hash of the spec's approval inputs, see
// `proto::blender_spec_view`) releases both: `studio.blender.spec.preflight` issues the challenge
// for the spec as it stands, the app mints the token, and `studio.blender.spec.approve` consumes it
// and WRITES the confirmation (`confirmed`, `confirmed_by`, each finish's `approved`/`approved_by`,
// plus the engine's record in `confirmation` and each finish's `approval`). The provider accepts the
// spec only when those records name a challenge this engine issued and a token consumed for exactly
// these inputs (`proto::receipt_valid`). Editing parts, slots or finish versions changes the draft
// id, so the confirmation must be given again. Limits as above: file-backed, not a boundary against
// local code that can write the data folder.

/// `(spec path, approval inputs, draft id)` for the spec `params.path` names. When `draft_id` is
/// non-empty it must equal the current draft id (`draft_changed` otherwise).
fn blender_inputs(params: &Value, draft_id: &str) -> GenResult<(PathBuf, Value, String)> {
    let raw = params
        .get("path")
        .or_else(|| params.get("product_spec"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            GenError::new(
                "invalid_input",
                "a Blender approval needs params.path, the product spec file",
            )
        })?;
    let named = rightkit_media_gen::caller_path::caller_path(raw)?;
    let real = std::fs::canonicalize(&named)
        .map_err(|e| GenError::new("asset_not_found", format!("{raw}: {e}")))?;
    // A spec on a mapped drive resolves to the share behind it, which the check above would refuse
    // when the caller sends the answer back: it keeps the name the caller gave.
    let path = if rightkit_media_gen::caller_path::is_network_or_device(&real.to_string_lossy()) {
        named
    } else {
        real
    };
    let spec = read_spec(&path)?;
    spec["owner"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| GenError::new("invalid_input", "the product spec has no owner"))?;
    let view = proto::blender_spec_view(&spec);
    let hash = proto::input_hash(&view);
    if !draft_id.is_empty() && draft_id != hash {
        return Err(GenError::new(
            "draft_changed",
            "The product spec is not the one that was shown; review it again.",
        ));
    }
    Ok((path, view, hash))
}

fn read_spec(path: &Path) -> GenResult<Value> {
    let bytes =
        std::fs::read(path).map_err(|e| GenError::new("io", format!("{}: {e}", path.display())))?;
    serde_json::from_slice(&bytes).map_err(|e| {
        GenError::new(
            "invalid_input",
            format!("{}: not valid JSON: {e}", path.display()),
        )
    })
}

/// `studio.blender.spec.preflight {path}`: the spec's draft id and a fresh single-use challenge for
/// the app to mint against. Approves nothing.
fn blender_preflight(ctx: &Context, input: &Value) -> GenResult<Value> {
    let (path, view, hash) = blender_inputs(input, "")?;
    let challenge = issue_labeled(ctx, proto::BLENDER_KIND, &hash, &view, &hash)?;
    Ok(
        json!({"path": path.to_string_lossy(), "draft_id": hash, "spec": view["spec"], "approval_challenge": challenge}),
    )
}

/// Stamp the engine's record onto a spec: the confirmation and every finish's approval.
fn stamp_blender_approval(spec: &mut Value, record: &Value) {
    let mut stamped = Value::Object(approval_fields(record));
    stamped["kind"] = json!(proto::BLENDER_KIND);
    let owner = spec["owner"].clone();
    spec["confirmed"] = json!(true);
    spec["confirmed_by"] = owner.clone();
    spec["confirmation"] = stamped.clone();
    if let Some(finishes) = spec.get_mut("finishes").and_then(Value::as_object_mut) {
        for finish in finishes.values_mut() {
            if let Some(f) = finish.as_object_mut() {
                f.insert("approved".into(), json!(true));
                f.insert("approved_by".into(), owner.clone());
                f.insert("approval".into(), stamped.clone());
            }
        }
    }
}

/// `studio.blender.spec.approve {path, draft_id, approval_token, approval_nonce}`: the WRITER. Needs
/// the app's token (refused with `approval_requires_app` otherwise), consumes it once, then writes
/// the confirmation into the spec atomically, refusing if the file changed since it was hashed.
fn blender_approve(ctx: &Context, input: &Value) -> GenResult<Value> {
    // First, before the spec is read: a caller without the app's token learns nothing.
    let gate = gate(input)?;
    let draft_id = input
        .get("draft_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            GenError::new(
                "invalid_input",
                "approve needs the draft_id the challenge was issued for",
            )
        })?;
    let (path, view, hash) = blender_inputs(input, draft_id)?;
    let before = std::fs::read(&path)
        .map_err(|e| GenError::new("io", format!("{}: {e}", path.display())))?;
    let record = consume(ctx, &gate, proto::BLENDER_KIND, draft_id, &view, &hash)?;
    let current = std::fs::read(&path)
        .map_err(|e| GenError::new("io", format!("{}: {e}", path.display())))?;
    if current != before {
        return Err(GenError::new(
            "approval_input_changed",
            "The product spec changed while it was being approved; review it again.",
        ));
    }
    let mut spec: Value = serde_json::from_slice(&current)
        .map_err(|e| GenError::new("invalid_input", e.to_string()))?;
    stamp_blender_approval(&mut spec, &record);
    let mut out =
        serde_json::to_vec_pretty(&spec).map_err(|e| GenError::new("io", e.to_string()))?;
    out.push(b'\n');
    rightkit_fs::atomic_write(&path, &out).map_err(|e| GenError::new("io", e.to_string()))?;
    Ok(
        json!({"path": path.to_string_lossy(), "draft_id": hash, "confirmed": true, "approval": spec["confirmation"]}),
    )
}

pub fn handle(ctx: &Context, name: &str, input: &Value) -> GenResult<Value> {
    match name {
        "studio.approvals.challenge" => handle_challenge(ctx, input),
        "studio.blender.spec.preflight" => blender_preflight(ctx, input),
        "studio.blender.spec.approve" => blender_approve(ctx, input),
        _ => Err(GenError::new(
            "unknown_command",
            format!("unknown command: {name}"),
        )),
    }
}

/// Build the object stored in a draft's approval record from the verified record.
pub fn approval_fields(record: &Value) -> Map<String, Value> {
    let mut map = Map::new();
    for key in [
        "channel",
        "parent_pid",
        "parent_exe",
        "approved_by",
        "approved_at",
        "input_hash",
        "legacy_hash",
        "nonce",
    ] {
        map.insert(key.into(), record[key].clone());
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const ROLE: &str = "RIGHTKIT_ARM_TEST_ROLE";
    const ENGINE: &str = "RIGHTKIT_ARM_TEST_ENGINE";

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-media-gen-approvals-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn lossy(path: PathBuf) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn only_the_app_beside_the_engine_may_arm_it() {
        let dir = temp_dir("parent");
        let engine = dir.join("demo-engine.exe");
        assert!(
            parent_is_app(Some(&lossy(dir.join("demo.exe"))), &engine),
            "the app next to its sidecar"
        );
        assert!(
            !parent_is_app(None, &engine),
            "an unreadable parent is not the app"
        );
        assert!(!parent_is_app(Some(""), &engine));
        assert!(!parent_is_app(Some("   "), &engine));
        for name in [
            "sh",
            "bash",
            "zsh",
            "fish",
            "dash",
            "python",
            "python3",
            "python3.12",
            "node.exe",
            "powershell.exe",
            "pwsh.exe",
            "cmd.exe",
            "perl",
            "ruby",
            "BASH",
            "Cmd.EXE",
            "demo-engine.exe",
            "demo-engine-helper",
            "Demo-Engine",
            "other-engine",
        ] {
            assert!(
                !parent_is_app(Some(&lossy(dir.join(name))), &engine),
                "{name} beside the engine is still not the app"
            );
        }
        let nested = dir.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        for folder in [nested, dir.join("..")] {
            assert!(
                !parent_is_app(Some(&lossy(folder.join("demo.exe"))), &engine),
                "a same-named program in another folder: {}",
                folder.display()
            );
        }
        // The engine's own path unreadable (`arm` passes an empty path then).
        assert!(!parent_is_app(
            Some(&lossy(dir.join("demo.exe"))),
            Path::new("")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The child processes of the tests below; does nothing in a normal run.
    #[test]
    fn arm_role() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        match role.as_str() {
            "launcher" => {
                let status = Command::new(std::env::var_os(ENGINE).unwrap())
                    .args(["--exact", "tests::arm_role", "--nocapture"])
                    .env(ROLE, "engine")
                    .status()
                    .unwrap();
                assert!(status.success());
            }
            "engine" => {
                let first = "a".repeat(proto::MIN_SECRET_LEN);
                let got = arm(&first);
                println!("arm={got:?}");
                if got == Arm::Armed {
                    let second = "b".repeat(proto::MIN_SECRET_LEN);
                    assert_eq!(arm(&second), Arm::AlreadyArmed);
                    assert_eq!(arm("short"), Arm::TooShort);
                    let (secret, channel, _) = active_secret().unwrap();
                    assert_eq!(secret, first, "a later arm changes nothing");
                    assert_eq!(channel, CHANNEL_SIDECAR);
                } else {
                    assert!(active_secret().is_none(), "a refused secret is not kept");
                    let input = json!({"approval_token": "t", "approval_nonce": "n"});
                    assert!(matches!(gate(&input), Err(e) if e.code == "approval_requires_app"));
                }
            }
            "prefix" => {
                let dir = temp_dir("prefix");
                let engine = dir.join("genright-engine");
                assert!(set_engine_stem_prefix("  ").is_err());
                set_engine_stem_prefix("GenRight-Engine").unwrap();
                assert!(set_engine_stem_prefix("x").is_err(), "set once only");
                let is_app = |name: &str| parent_is_app(Some(&lossy(dir.join(name))), &engine);
                assert!(!is_app("genright-engine"));
                assert!(!is_app("GenRight-Engine-beta"));
                assert!(!is_app("bash"), "interpreters stay refused");
                assert!(is_app("genright"));
                assert!(is_app("other-engine"), "not this host's engine name");
                println!("prefix=checked");
                let _ = std::fs::remove_dir_all(&dir);
            }
            other => panic!("unknown role {other}"),
        }
    }

    /// Real processes: a copy of this test binary as the engine, started by copies under other
    /// names, so `arm` reads a real parent from the OS.
    #[test]
    fn a_running_engine_is_armed_only_by_the_app_beside_it() {
        let root = temp_dir("arm");
        let install = root.join("install");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let me = std::env::current_exe().unwrap();
        let copy = |dir: &Path, name: &str| {
            let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            std::fs::copy(&me, &path).unwrap();
            path
        };
        let engine = copy(&install, "demo-engine");
        for (launcher, expected) in [
            (copy(&install, "demo"), "arm=Armed"),
            (copy(&install, "bash"), "arm=ParentRefused"),
            (copy(&elsewhere, "demo"), "arm=ParentRefused"),
        ] {
            let output = Command::new(&launcher)
                .args(["--exact", "tests::arm_role", "--nocapture"])
                .env(ROLE, "launcher")
                .env(ENGINE, &engine)
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{}: {out}", launcher.display());
            assert!(out.contains(expected), "{}: {out}", launcher.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_host_engine_prefix_still_refuses_engines_and_interpreters() {
        // A separate process: the prefix is set once per process and would change other tests.
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::arm_role", "--nocapture"])
            .env(ROLE, "prefix")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{out}");
        assert!(out.contains("prefix=checked"), "{out}");
    }

    #[test]
    fn a_secret_is_refused_when_short_or_when_the_parent_is_not_the_app() {
        assert_eq!(arm(""), Arm::TooShort);
        assert_eq!(arm(&"s".repeat(proto::MIN_SECRET_LEN - 1)), Arm::TooShort);
        // The test runner is not an executable beside this test binary.
        assert_eq!(arm(&"s".repeat(proto::MIN_SECRET_LEN)), Arm::ParentRefused);
        assert!(active_secret().is_none());
    }

    #[test]
    fn folder_comparison_resolves_dotdot_symlinks_and_refuses_unresolvable() {
        let base = temp_dir("folder");
        let real = base.join("real");
        let other = base.join("other");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        assert!(folder_is_or_may_be_real(&real, &real), "same path");
        assert!(
            folder_is_or_may_be_real(&other.join("..").join("real"), &real),
            "a `..` spelling of the real folder is the real folder"
        );
        assert!(
            !folder_is_or_may_be_real(&other, &real),
            "a different folder is not"
        );
        assert!(
            folder_is_or_may_be_real(&base.join("missing"), &real),
            "an explicit folder that cannot be canonicalised is refused"
        );
        assert!(folder_is_or_may_be_real(Path::new(""), &real));
        // The real folder not existing yet: resolved through its nearest existing ancestor.
        let future = base.join("not-yet").join("DemoApp");
        assert!(!folder_is_or_may_be_real(&other, &future));
        // A real folder that cannot be resolved at all never reads as "different".
        assert!(folder_is_or_may_be_real(
            &other,
            Path::new("rightkit-no-such-folder/DemoApp")
        ));
        // `missing/..` cannot be resolved on Unix. Windows drops it from the path as text, for
        // every file operation too, so there it is the folder that holds `missing`.
        #[cfg(unix)]
        assert!(folder_is_or_may_be_real(
            &other,
            &base.join("missing").join("..")
        ));
        #[cfg(windows)]
        {
            assert!(!folder_is_or_may_be_real(
                &other,
                &base.join("missing").join("..")
            ));
            assert!(folder_is_or_may_be_real(
                &real,
                &real.join("missing").join("..")
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{symlink, PermissionsExt};
            let link = base.join("link");
            symlink(&real, &link).unwrap();
            assert!(
                folder_is_or_may_be_real(&link, &real),
                "a symlink to the real folder is the real folder"
            );
            let dangling = base.join("dangling");
            symlink(base.join("gone"), &dangling).unwrap();
            assert!(folder_is_or_may_be_real(&dangling, &real));

            let locked = base.join("locked");
            let inside = locked.join("inside");
            std::fs::create_dir_all(&inside).unwrap();
            let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
            mode(0o000).unwrap();
            // Root reads it anyway; then there is no unreadable state to check.
            let unreadable = std::fs::canonicalize(&inside).is_err();
            let answer = folder_is_or_may_be_real(&inside, &real);
            mode(0o700).unwrap();
            assert!(!unreadable || answer, "an unreadable folder is refused");
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let upper = PathBuf::from(real.to_string_lossy().to_uppercase());
            // Case-insensitive file systems resolve the upper-cased spelling to the same folder; the
            // comparison itself is case-insensitive either way.
            if std::fs::canonicalize(&upper).is_ok() {
                assert!(
                    folder_is_or_may_be_real(&upper, &real),
                    "case-insensitive on macOS and Windows"
                );
            }
            assert!(same_path(&real, &upper), "comparison ignores case here");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // --- Blender finish approval: issue, consume, replay, tamper ---

    fn blender_ctx(label: &str) -> (Context, PathBuf) {
        let dir = temp_dir(&format!("blender-{label}"));
        (Context::new(dir.clone()), dir)
    }

    fn write_spec(dir: &Path) -> PathBuf {
        let path = dir.join("spec.json");
        let spec = json!({"schema": 1, "owner": "tester", "product_id": "p", "variant": "v",
            "confirmed": true, "confirmed_by": "tester",
            "parts": {"body": {"slots": {"main": "matte"}}},
            "finishes": {"matte": {"version": "1", "approved": true, "approved_by": "tester"}}});
        std::fs::write(&path, spec.to_string()).unwrap();
        path
    }

    fn test_gate(nonce: &str, secret: &str, draft: &str, hash: &str) -> Gate {
        Gate {
            secret: secret.to_string(),
            channel: CHANNEL_SIDECAR,
            origin: Origin::default(),
            token: proto::mint_token(secret, proto::BLENDER_KIND, draft, hash, nonce),
            nonce: nonce.to_string(),
        }
    }

    #[test]
    fn blender_issue_and_consume_write_a_receipt_the_provider_check_accepts() {
        let (ctx, dir) = blender_ctx("ok");
        let path = write_spec(&dir);
        let secret = "s".repeat(proto::MIN_SECRET_LEN);
        let (_, view, hash) = blender_inputs(&json!({"path": path.to_string_lossy()}), "").unwrap();
        let challenge = issue_labeled(&ctx, proto::BLENDER_KIND, &hash, &view, &hash).unwrap();
        let nonce = challenge["nonce"].as_str().unwrap().to_string();
        let ch_hash = challenge["input_hash"].as_str().unwrap().to_string();
        let gate = test_gate(&nonce, &secret, &hash, &ch_hash);
        let record = consume(&ctx, &gate, proto::BLENDER_KIND, &hash, &view, &hash).unwrap();
        let mut spec: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        stamp_blender_approval(&mut spec, &record);
        // The stamped spec keeps the same draft id, and both records validate against it.
        assert_eq!(proto::blender_draft_id(&spec), hash);
        assert!(proto::receipt_valid(
            &ctx.data_dir,
            proto::BLENDER_KIND,
            &hash,
            &ch_hash,
            &spec["confirmation"]
        ));
        assert!(proto::receipt_valid(
            &ctx.data_dir,
            proto::BLENDER_KIND,
            &hash,
            &ch_hash,
            &spec["finishes"]["matte"]["approval"]
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blender_token_replay_and_tampering_are_refused() {
        let (ctx, dir) = blender_ctx("tamper");
        let path = write_spec(&dir);
        let secret = "s".repeat(proto::MIN_SECRET_LEN);
        let (_, view, hash) = blender_inputs(&json!({"path": path.to_string_lossy()}), "").unwrap();
        let challenge = issue_labeled(&ctx, proto::BLENDER_KIND, &hash, &view, &hash).unwrap();
        let nonce = challenge["nonce"].as_str().unwrap().to_string();
        let ch_hash = challenge["input_hash"].as_str().unwrap().to_string();

        // A token minted with another secret does not verify.
        let other_secret = test_gate(&nonce, &"x".repeat(proto::MIN_SECRET_LEN), &hash, &ch_hash);
        let forged = Gate {
            secret: secret.clone(),
            ..other_secret
        };
        assert_eq!(
            consume(&ctx, &forged, proto::BLENDER_KIND, &hash, &view, &hash)
                .unwrap_err()
                .code,
            "approval_token_invalid"
        );

        // The spec edited after the challenge: refused, and the challenge is not spent.
        let mut edited = view.clone();
        edited["spec"]["finishes"]["matte"]["version"] = json!("2");
        let good = test_gate(&nonce, &secret, &hash, &ch_hash);
        assert_eq!(
            consume(&ctx, &good, proto::BLENDER_KIND, &hash, &edited, &hash)
                .unwrap_err()
                .code,
            "approval_input_changed"
        );

        // A token for another draft id does not approve this one.
        let other_draft = test_gate(&nonce, &secret, &"d".repeat(64), &ch_hash);
        assert!(consume(&ctx, &other_draft, proto::BLENDER_KIND, &hash, &view, &hash).is_err());

        // The right inputs consume once; the replay is refused.
        consume(&ctx, &good, proto::BLENDER_KIND, &hash, &view, &hash).unwrap();
        assert_eq!(
            consume(&ctx, &good, proto::BLENDER_KIND, &hash, &view, &hash)
                .unwrap_err()
                .code,
            "approval_token_used"
        );

        // A caller with no token cannot reach the writer: `operator_approved` approves nothing.
        let input =
            json!({"path": path.to_string_lossy(), "draft_id": hash, "operator_approved": true});
        assert!(matches!(gate(&input), Err(e) if e.code == "approval_requires_app"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod app_program_tests {
    use super::stem_is_app;

    #[test]
    fn a_shell_or_interpreter_beside_the_engine_is_not_the_app() {
        for shell in [
            "sh",
            "bash",
            "ash",
            "ksh",
            "csh",
            "tcsh",
            "python2",
            "busybox",
            "env",
            "osascript",
        ] {
            assert!(!stem_is_app(shell, "demo-engine", None, None), "{shell}");
        }
        assert!(stem_is_app("demo", "demo-engine", None, None));
    }

    #[test]
    fn with_the_app_named_only_that_program_is_the_app() {
        let app = Some("demo");
        assert!(stem_is_app("demo", "demo-engine", None, app));
        for other in ["mksh", "demo2", "dem", "demo-helper", "demo-engine", ""] {
            assert!(!stem_is_app(other, "demo-engine", None, app), "{other}");
        }
        // Naming a shell or the engine as the app does not let it in.
        assert!(!stem_is_app("bash", "demo-engine", None, Some("bash")));
        assert!(!stem_is_app(
            "demo-engine",
            "demo-engine",
            None,
            Some("demo-engine")
        ));
    }
}

#[cfg(test)]
mod upload_consent_tests {
    use super::*;
    use rightkit_media_gen::fal_storage::{Upload, UPLOAD_KIND};

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "rightkit-upload-token-{name}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn upload(ctx: &Context, path: &Path) -> Upload {
        Upload::of(ctx, UPLOAD_KIND, &[path.to_path_buf()]).unwrap()
    }

    /// What the app does when the user approves `request`: the engine's challenge and a token for it.
    fn approve(ctx: &Context, request: &Value, id: &str) -> Gate {
        let challenge = handle(
            ctx,
            "studio.approvals.challenge",
            &json!({"kind": UPLOAD_KIND, "draft_id": id, "params": request}),
        )
        .unwrap();
        let text = |key: &str| challenge[key].as_str().unwrap().to_string();
        assert_eq!(text("legacy_hash"), id);
        let nonce = text("nonce");
        Gate {
            secret: SECRET.into(),
            channel: CHANNEL_TEST,
            origin: Origin::default(),
            token: proto::mint_token(SECRET, UPLOAD_KIND, id, &text("input_hash"), &nonce),
            nonce,
        }
    }

    fn request(path: &Path) -> Value {
        json!({
            "kind": "image", "provider": "nanobanana", "model": "nano-banana-2", "prompt": "a cup",
            "params": {"image_urls": [path.to_string_lossy()]},
        })
    }

    fn take(ctx: &Context, gate: &Gate, upload: &Upload) -> GenResult<Value> {
        let asked = &upload.consent;
        consume(ctx, gate, asked.kind, &asked.id, &asked.inputs, &asked.id)
    }

    #[test]
    fn a_token_serves_its_own_file_once() {
        let temp = Temp::new("once");
        let ctx = Context::new(temp.0.join("data"));
        let (a, b) = (temp.file("a.png", b"one"), temp.file("b.png", b"one"));
        let approved = upload(&ctx, &a);
        let gate = approve(&ctx, &request(&a), &approved.consent.id);

        assert!(take(&ctx, &gate, &upload(&ctx, &b)).is_err());
        take(&ctx, &gate, &approved).unwrap();
        let again = take(&ctx, &gate, &approved).unwrap_err();
        assert_eq!(again.code, "approval_token_used");
    }

    #[test]
    fn a_token_does_not_serve_a_file_changed_since() {
        let temp = Temp::new("changed");
        let ctx = Context::new(temp.0.join("data"));
        let a = temp.file("a.png", b"one");
        let shown = upload(&ctx, &a).consent.id;
        let gate = approve(&ctx, &request(&a), &shown);

        temp.file("a.png", b"two");
        assert!(take(&ctx, &gate, &upload(&ctx, &a)).is_err());
        let stale = handle(
            &ctx,
            "studio.approvals.challenge",
            &json!({"kind": UPLOAD_KIND, "draft_id": shown, "params": request(&a)}),
        );
        assert_eq!(stale.unwrap_err().code, "draft_changed");
    }
}
