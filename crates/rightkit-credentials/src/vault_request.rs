//! Typed vault requests (Prana VLT-1, R4 `05`, R4 `14`): the contract a vault answers, and nothing else.
//!
//! The vault holds credentials, tokens, sessions and cards and answers only typed requests: sign in
//! here, fill this field, fill this card, attach a credential to this one call, open a protected
//! input session, hand the wheel to the person. It returns results, never secrets. The engine and the
//! model run have no read path: **no type in this module has a field that can hold a secret value.**
//! A request names a credential by an opaque, non-authorizing [`VaultHandle`]; a result carries a
//! status, a character count, a receipt id or a masked label, never the value.
//!
//! The first part of this module is shapes and pure rules (validation, the takeover and protected-input
//! state tables, the placement rules). The last part, [`Vault`], is the decision core of the vault
//! process (Prana VLT-2): it authenticates nothing itself, performs no I/O, holds no secret and starts
//! no process. It takes the caller the transport authenticated, decides against the vault's own
//! records, and hands the effect to an [`Actuator`]. The transport, the browser fill and the
//! credential gateway are the host's; every protected kind stays refused until
//! [`VaultConfig::protected_kinds_enabled`] is set.
//!
//! # Rules the types carry
//!
//! * A handle alone confers no authority. A request is bound to the owner, agent, task, attempt and
//!   policy epoch the vault read from its authenticated caller ([`CallerBinding`]); values the model
//!   supplied are compared with it, never trusted in place of it.
//! * A destination ([`Destination`]) is an exact HTTPS origin plus a path prefix. It has no wildcard,
//!   no IP address, no single-label or internal name, no percent-encoding and no dot segment, and it
//!   validates on deserialisation too.
//! * Every protected request kind is refused while the switch is off
//!   ([`VaultRequest::check`] with `protected_kinds_enabled == false`).
//! * A payment-method reference ([`PaymentMethodRef`]) is not an approval to spend: filling a card
//!   needs a separate [`SpendBinding`] to an approval, a currency, a ceiling not above the card's own
//!   and the approved merchant's origin.
//! * An outbound call ([`CallTarget`]) names the destination, operation and digests; it has no header,
//!   no URL query, no redirect switch and no auth-scheme field. The vault chooses the credential
//!   header, injects it on the connection to that fixed destination only and never follows a redirect
//!   with it.
//! * A takeover ([`TakeoverSession`]) has one input controller, the model sees nothing outside
//!   `AgentControl`, only an acknowledged quiesce reaches `HumanControl`, a lost connection stays
//!   paused, and the agent comes back only through a passed return check and a new fence.
//! * Placement ([`PlacementRecord`]) is where a person's own activity runs. It has no field for a
//!   fingerprint, a proxy or a challenge solver, and a refusal is never retried through another
//!   managed route.
//!
//! Errors ([`VaultRequestError`]) never carry a request field value.

use serde::{Deserialize, Serialize};

/// Version of the [`VaultRequest`] and [`VaultResponse`] records.
pub const VAULT_REQUEST_SCHEMA_VERSION: u32 = 1;
/// Largest serialised request [`VaultRequest::from_json`] reads, in bytes.
pub const MAX_VAULT_REQUEST_BYTES: usize = 65_536;
/// Longest id, in bytes.
pub const MAX_ID_BYTES: usize = 128;
/// Longest label, in bytes.
pub const MAX_LABEL_BYTES: usize = 96;
/// Longest path prefix, in bytes.
pub const MAX_PATH_PREFIX_BYTES: usize = 512;
/// Longest life of a credential attached to one call, in seconds.
pub const MAX_CREDENTIAL_TTL_SECS: u32 = 300;
/// Longest life of a request, from issue to expiry, in milliseconds (15 minutes).
pub const MAX_REQUEST_LIFETIME_MS: u64 = 900_000;
/// Longest life of a protected input session, in milliseconds (10 minutes).
pub const MAX_INPUT_SESSION_MS: u64 = 600_000;
/// Most refs one Git call may name.
pub const MAX_GIT_REFS: usize = 16;
/// Largest request or response body one API call may bound itself to, in bytes (8 MiB).
pub const MAX_CALL_BODY_BYTES: u32 = 8 * 1024 * 1024;
/// Most fields one protected input may ask for.
pub const MAX_INPUT_FIELDS: usize = 8;
/// Prefix of a per-agent browser profile name.
pub const AGENT_PROFILE_PREFIX: &str = "agent.";
/// Longest agent id in a profile identity (a profile name is at most 64 bytes).
pub const MAX_AGENT_PROFILE_ID_BYTES: usize = 58;

/// Why a request, record or transition was refused. No variant carries a request field value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VaultRequestError {
    /// The protected request kinds are switched off until the vault passes.
    #[error("protected vault request kinds are switched off")]
    SwitchedOff,
    /// A field is missing, malformed or out of range. Names the field, never its value.
    #[error("invalid {what}: {reason}")]
    Invalid {
        what: &'static str,
        reason: &'static str,
    },
    /// The request's expiry has passed, or it was issued in the future.
    #[error("vault request is expired or not yet valid")]
    Expired,
    /// The request was made under a policy epoch that is no longer current.
    #[error("vault request was made under a stale policy epoch")]
    StalePolicyEpoch,
    /// The serialised request is larger than 65536 bytes.
    #[error("vault request is larger than 65536 bytes")]
    TooLarge,
    /// The serialised request is not JSON of the expected shape (position only, never content).
    #[error("vault request is malformed (line {line}, column {column})")]
    Malformed { line: usize, column: usize },
    /// A takeover state change the table does not allow.
    #[error("takeover cannot move from {from:?} to {to:?}")]
    TakeoverTransition {
        from: TakeoverState,
        to: TakeoverState,
    },
    /// The browser worker has not acknowledged every part of the quiesce.
    #[error("takeover quiesce was not fully acknowledged")]
    QuiesceNotAcknowledged,
    /// The return check did not pass; names the first failing part.
    #[error("takeover return check failed: {0}")]
    ReturnCheck(&'static str),
    /// A protected input session state change the table does not allow.
    #[error("protected input session cannot move from {from:?} to {to:?}")]
    InputTransition {
        from: InputSessionState,
        to: InputSessionState,
    },
    /// A route change was attempted while an effect is pending.
    #[error("route change refused while an effect is pending")]
    EffectPending,
}

fn invalid(what: &'static str, reason: &'static str) -> VaultRequestError {
    VaultRequestError::Invalid { what, reason }
}

type VResult<T> = std::result::Result<T, VaultRequestError>;

// ---------------------------------------------------------------------------
// Field checks
// ---------------------------------------------------------------------------

/// An id: 1 to 128 bytes of `A-Z a-z 0-9 - _ . :`. Ids are opaque random values, never derived from a
/// secret.
fn check_token(what: &'static str, s: &str) -> VResult<()> {
    if s.is_empty() {
        return Err(invalid(what, "is empty"));
    }
    if s.len() > MAX_ID_BYTES {
        return Err(invalid(what, "is longer than 128 bytes"));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(invalid(what, "has a character outside A-Z a-z 0-9 - _ . :"));
    }
    Ok(())
}

/// True when `s` holds a run of twelve or more digits (spaces and dashes inside the run do not break
/// it): the shape of a card number. A label is shown to people and written to logs, so it is refused.
fn has_card_number_shape(s: &str) -> bool {
    let mut run = 0usize;
    for c in s.chars() {
        if c.is_ascii_digit() {
            run += 1;
            if run >= 12 {
                return true;
            }
        } else if c != ' ' && c != '-' {
            run = 0;
        }
    }
    false
}

/// A label: at most 96 bytes, no control characters, no card-number shape.
fn check_label(what: &'static str, s: &str) -> VResult<()> {
    if s.is_empty() {
        return Err(invalid(what, "is empty"));
    }
    if s.len() > MAX_LABEL_BYTES {
        return Err(invalid(what, "is longer than 96 bytes"));
    }
    if s.chars().any(char::is_control) {
        return Err(invalid(what, "has a control character"));
    }
    if has_card_number_shape(s) {
        return Err(invalid(what, "looks like a card number"));
    }
    Ok(())
}

/// A lowercase hex digest of `len` characters.
fn check_hex(what: &'static str, s: &str, len: usize) -> VResult<()> {
    if s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(invalid(
            what,
            "is not a lowercase hex digest of the expected length",
        ))
    }
}

fn check_currency(s: &str) -> VResult<()> {
    if s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(invalid("currency", "is not three uppercase letters"))
    }
}

// ---------------------------------------------------------------------------
// Destination
// ---------------------------------------------------------------------------

/// The unvalidated wire form of a [`Destination`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDestination {
    host: String,
    port: u16,
    path_prefix: String,
}

/// An exact HTTPS destination: a host, a port and a path prefix.
///
/// The scheme is always `https`; there is no field for another. The host is a lowercase DNS name of
/// at least two labels in ASCII (punycode for international names): no wildcard, no IP address in any
/// form (the last label is never all digits or a `0x` number), no `local`, `localhost`, `internal`
/// style top-level name and no metadata name. The path prefix starts with `/` and has no
/// percent-encoding, query, fragment, backslash, empty segment or dot segment. Checking the address a
/// name resolves to, and rebinding, stay with the browser's network policy; this type refuses the
/// shapes that need no lookup to refuse.
///
/// It validates on deserialisation, so a value read from the wire is always one `new` would accept.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawDestination", into = "RawDestination")]
pub struct Destination {
    host: String,
    port: u16,
    path_prefix: String,
}

impl TryFrom<RawDestination> for Destination {
    type Error = VaultRequestError;

    fn try_from(raw: RawDestination) -> VResult<Self> {
        Destination::new(&raw.host, Some(raw.port), Some(&raw.path_prefix))
    }
}

impl From<Destination> for RawDestination {
    fn from(d: Destination) -> Self {
        RawDestination {
            host: d.host,
            port: d.port,
            path_prefix: d.path_prefix,
        }
    }
}

fn check_host(host: &str) -> VResult<()> {
    const WHAT: &str = "destination host";
    if host.is_empty() || host.len() > 253 {
        return Err(invalid(WHAT, "is empty or longer than 253 bytes"));
    }
    if host.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(invalid(WHAT, "must be lowercase"));
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err(invalid(WHAT, "must have at least two labels"));
    }
    for label in &labels {
        let ok = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err(invalid(WHAT, "has an invalid label"));
        }
    }
    let tld = labels[labels.len() - 1];
    let numeric = tld.bytes().all(|b| b.is_ascii_digit())
        || tld
            .strip_prefix("0x")
            .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    if numeric {
        return Err(invalid(WHAT, "is an IP address form"));
    }
    if matches!(
        tld,
        "local"
            | "localhost"
            | "localdomain"
            | "internal"
            | "intranet"
            | "private"
            | "lan"
            | "home"
            | "corp"
            | "arpa"
    ) {
        return Err(invalid(WHAT, "is a local or internal name"));
    }
    if host == "metadata.goog" {
        return Err(invalid(WHAT, "is a cloud metadata name"));
    }
    Ok(())
}

fn check_path_prefix(p: &str) -> VResult<()> {
    const WHAT: &str = "destination path prefix";
    if !p.starts_with('/') {
        return Err(invalid(WHAT, "must start with '/'"));
    }
    if p.len() > MAX_PATH_PREFIX_BYTES {
        return Err(invalid(WHAT, "is longer than 512 bytes"));
    }
    if !p.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b'@' | b'+')
    }) {
        return Err(invalid(
            WHAT,
            "has a character outside A-Z a-z 0-9 - . _ ~ / @ +",
        ));
    }
    if p == "/" {
        return Ok(());
    }
    let body = p.strip_suffix('/').unwrap_or(p);
    for segment in body[1..].split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(invalid(WHAT, "has an empty or dot segment"));
        }
    }
    Ok(())
}

/// A candidate path is safe to compare only when no encoding or dot segment could hide a different
/// path from the prefix check. An unsafe candidate never matches (fail closed).
fn candidate_path_safe(path: &str) -> bool {
    if !path.starts_with('/') || path.len() > 4 * MAX_PATH_PREFIX_BYTES || path.contains('\\') {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    !path.split('/').any(|s| s == "." || s == "..")
}

impl Destination {
    /// A destination. `port` defaults to 443 and `path_prefix` to `/`.
    pub fn new(host: &str, port: Option<u16>, path_prefix: Option<&str>) -> VResult<Self> {
        check_host(host)?;
        let port = port.unwrap_or(443);
        if port == 0 {
            return Err(invalid("destination port", "is zero"));
        }
        let prefix = path_prefix.unwrap_or("/");
        check_path_prefix(prefix)?;
        let prefix = if prefix.len() > 1 {
            prefix.strip_suffix('/').unwrap_or(prefix)
        } else {
            prefix
        };
        Ok(Self {
            host: host.to_string(),
            port,
            path_prefix: prefix.to_string(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The path prefix without a trailing slash (`/` for the whole origin).
    pub fn path_prefix(&self) -> &str {
        &self.path_prefix
    }

    /// True when `scheme`, `host` and `port` (`None` is the scheme's default) are exactly this origin.
    /// The scheme must be `https`; the host is compared as given, so a trailing dot or another case
    /// does not match.
    pub fn matches_origin(&self, scheme: &str, host: &str, port: Option<u16>) -> bool {
        scheme.eq_ignore_ascii_case("https")
            && host == self.host
            && port.unwrap_or(443) == self.port
    }

    /// [`Self::matches_origin`] and `path` (as the URL parser normalised it) is the prefix or below it
    /// at a segment boundary. A path with percent-encoded dots or separators, a backslash or a dot
    /// segment never matches.
    pub fn matches(&self, scheme: &str, host: &str, port: Option<u16>, path: &str) -> bool {
        self.matches_origin(scheme, host, port)
            && candidate_path_safe(path)
            && (self.path_prefix == "/"
                || path == self.path_prefix
                || path
                    .strip_prefix(self.path_prefix.as_str())
                    .is_some_and(|rest| rest.starts_with('/')))
    }

    /// Same host and port (the path prefix is not compared).
    pub fn same_origin(&self, other: &Destination) -> bool {
        self.host == other.host && self.port == other.port
    }
}

// ---------------------------------------------------------------------------
// Handles, kinds and actions
// ---------------------------------------------------------------------------

/// What kind of thing a vault entry holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialKind {
    Password,
    ApiKey,
    #[serde(rename = "oauth-token")]
    OAuthToken,
    SessionProfile,
    PaymentMethod,
}

/// The one use a handle is issued for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandleAction {
    SignIn,
    FillField,
    FillCard,
    AttachCredential,
}

impl CredentialKind {
    /// The uses a kind of entry can ever serve.
    pub const fn permits(self, action: HandleAction) -> bool {
        matches!(
            (self, action),
            (CredentialKind::Password, HandleAction::SignIn)
                | (CredentialKind::Password, HandleAction::FillField)
                | (CredentialKind::SessionProfile, HandleAction::SignIn)
                | (CredentialKind::ApiKey, HandleAction::AttachCredential)
                | (CredentialKind::OAuthToken, HandleAction::AttachCredential)
                | (CredentialKind::PaymentMethod, HandleAction::FillCard)
        )
    }
}

/// The agent-visible representation of a vault entry: an opaque id, a kind, a label and the one
/// action it is for. It is not a credential and confers no authority; the vault looks the id up in its
/// own record, with its own owner, agent and allowed action, and treats this copy as a claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultHandle {
    pub id: String,
    pub kind: CredentialKind,
    pub label: String,
    pub allowed_action: HandleAction,
}

impl VaultHandle {
    pub fn check(&self, action: HandleAction) -> VResult<()> {
        check_token("handle id", &self.id)?;
        check_label("handle label", &self.label)?;
        if !self.kind.permits(self.allowed_action) {
            return Err(invalid("handle", "its kind cannot serve its action"));
        }
        if self.allowed_action != action {
            return Err(invalid("handle", "is not issued for this action"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Page binding, sign-in and field fill
// ---------------------------------------------------------------------------

/// What a fill is bound to before anything is typed (R4 `05`, constrained browser): the page origin,
/// the approved frame and the form's destination, and the navigation revision the request saw. The
/// browser rechecks all of it against the page it actually holds immediately before use; a redirect,
/// a changed form action, a frame this does not name or a newer revision refuses the fill. TLS
/// validation is not a field because it is never optional.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageBinding {
    /// The document the fields are in.
    pub page: Destination,
    /// The frame the fields are in; `None` means the top-level document only, and a fill inside any
    /// frame is refused.
    pub frame: Option<Destination>,
    /// Where the form submits to.
    pub form_action: Destination,
    /// The page's navigation revision when the request was made.
    pub navigation_revision: u64,
}

/// Sign in to one site with a stored login or session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInRequest {
    pub handle: VaultHandle,
    pub binding: PageBinding,
    /// Which account, when the handle covers several; a label, never a name typed into the page.
    pub account_label: Option<String>,
}

/// The two login fields a fill may target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoginFieldKind {
    Username,
    Password,
}

/// Fill one field of an observed page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillFieldRequest {
    pub handle: VaultHandle,
    pub binding: PageBinding,
    pub field: LoginFieldKind,
    /// The observed node reference the browser checks for staleness; never a selector the agent
    /// invented.
    pub node_ref: String,
}

// ---------------------------------------------------------------------------
// Payment-method reference and card fill
// ---------------------------------------------------------------------------

/// How a card is issued. Your own card number is never stored for this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardKind {
    /// Minted for one purchase, capped at the mandate's limit; cannot be charged again.
    OneTime,
    /// A card issued to this agent alone, with its own ceiling.
    AgentOnly,
}

/// A ceiling in minor units of one currency.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoneyCap {
    /// ISO 4217 code, three uppercase letters.
    pub currency: String,
    /// Greater than zero.
    pub max_minor_units: u64,
}

impl MoneyCap {
    fn check(&self) -> VResult<()> {
        check_currency(&self.currency)?;
        if self.max_minor_units == 0 {
            return Err(invalid("ceiling", "is zero"));
        }
        Ok(())
    }
}

/// A reference to a payment method in the vault. **It is not an approval to spend**: it says a card
/// exists, how it was issued and how much it can ever be charged. It carries a masked label and the
/// last four digits at most, never a number. Spending is approved separately and bound by a
/// [`SpendBinding`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaymentMethodRef {
    pub handle: VaultHandle,
    pub kind: CardKind,
    /// A masked display label such as "Visa ending 4242".
    pub display: String,
    /// The last four digits, when shown.
    pub last4: Option<String>,
    /// The most this card can be charged, ever.
    pub ceiling: MoneyCap,
}

impl PaymentMethodRef {
    fn check(&self) -> VResult<()> {
        self.handle.check(HandleAction::FillCard)?;
        if self.handle.kind != CredentialKind::PaymentMethod {
            return Err(invalid(
                "payment method",
                "its handle is not a payment method",
            ));
        }
        check_label("payment method label", &self.display)?;
        if let Some(last4) = &self.last4 {
            if last4.len() != 4 || !last4.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid("payment method last four", "is not four digits"));
            }
        }
        self.ceiling.check()
    }
}

/// The separate approval a card fill is bound to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpendBinding {
    /// The approval record; the vault verifies it with its own authority, not this copy.
    pub approval_id: String,
    /// Digest of the approved action (merchant, total, currency, cart, deadline), lowercase hex
    /// SHA-256; any change after approval is a different digest.
    pub approval_digest: String,
    /// The merchant the approval names. The page the card is typed into must be this origin.
    pub merchant: Destination,
    /// The most this fill may be charged, in the currency of `ceiling`.
    pub limit: MoneyCap,
}

/// Fill a card into a checkout page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillCardRequest {
    pub card: PaymentMethodRef,
    pub binding: PageBinding,
    pub spend: SpendBinding,
}

impl FillCardRequest {
    fn check(&self) -> VResult<()> {
        self.card.check()?;
        check_token("approval id", &self.spend.approval_id)?;
        check_hex("approval digest", &self.spend.approval_digest, 64)?;
        self.spend.limit.check()?;
        if self.spend.limit.currency != self.card.ceiling.currency {
            return Err(invalid(
                "spend limit",
                "is in another currency than the card",
            ));
        }
        if self.spend.limit.max_minor_units > self.card.ceiling.max_minor_units {
            return Err(invalid("spend limit", "is above the card's own ceiling"));
        }
        if !self.spend.merchant.same_origin(&self.binding.page) {
            return Err(invalid("checkout page", "is not the approved merchant"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// One credentialed call
// ---------------------------------------------------------------------------

/// What a Git call does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitOperation {
    Fetch,
    Push,
}

/// An HTTP method for an API call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HttpMethod {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    /// True for a method that changes the outside service.
    pub const fn mutates(self) -> bool {
        !matches!(self, HttpMethod::Get | HttpMethod::Head)
    }
}

/// The one call a credential is attached to. The vault authenticates it, injects the credential on
/// the connection to this fixed destination and strips any credential from what comes back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CallTarget {
    /// A Git fetch or push to one repository.
    Git {
        /// The repository: the path prefix names it, so a push cannot land on another one.
        remote: Destination,
        operation: GitOperation,
        /// Exact refs (`refs/heads/..` or `refs/tags/..`); required for a push.
        refs: Vec<String>,
        /// The remote ref value the push expects (40 or 64 lowercase hex); required for a push.
        expected_remote_ref: Option<String>,
        /// Digest of the approved diff, lowercase hex SHA-256; required for a push.
        approved_diff_digest: Option<String>,
    },
    /// A typed API call.
    Api {
        destination: Destination,
        method: HttpMethod,
        /// The named operation, such as `issues.create`; the vault's table maps it to the request.
        operation: String,
        /// Digest of the request body, lowercase hex SHA-256; required for a method that mutates.
        request_digest: Option<String>,
        max_request_bytes: u32,
        max_response_bytes: u32,
    },
    /// A private package or registry download, or another CLI call through the vault's helper.
    Cli {
        tool: String,
        destination: Destination,
        /// Digest of the argument list, lowercase hex SHA-256.
        args_digest: String,
    },
}

fn check_git_ref(r: &str) -> VResult<()> {
    const WHAT: &str = "git ref";
    let rest = r
        .strip_prefix("refs/heads/")
        .or_else(|| r.strip_prefix("refs/tags/"));
    let Some(rest) = rest else {
        return Err(invalid(WHAT, "is not under refs/heads/ or refs/tags/"));
    };
    let ok = !rest.is_empty()
        && r.len() <= 255
        && r.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
        && !r.contains("..")
        && !r.contains("//")
        && !r.ends_with('/')
        && !r.ends_with('.')
        && !r.ends_with(".lock")
        && !rest.split('/').any(|s| s.starts_with('.'));
    if ok {
        Ok(())
    } else {
        Err(invalid(WHAT, "is not an exact, well-formed ref name"))
    }
}

impl CallTarget {
    fn check(&self) -> VResult<()> {
        match self {
            CallTarget::Git {
                remote,
                operation,
                refs,
                expected_remote_ref,
                approved_diff_digest,
            } => {
                if remote.path_prefix() == "/" {
                    return Err(invalid("git remote", "does not name a repository path"));
                }
                if refs.len() > MAX_GIT_REFS {
                    return Err(invalid("git refs", "name more than 16 refs"));
                }
                for r in refs {
                    check_git_ref(r)?;
                }
                match operation {
                    GitOperation::Push => {
                        if refs.is_empty() {
                            return Err(invalid("git refs", "a push names no ref"));
                        }
                        let Some(expected) = expected_remote_ref else {
                            return Err(invalid("git expected ref", "a push has none"));
                        };
                        if expected.len() != 40 && expected.len() != 64 {
                            return Err(invalid(
                                "git expected ref",
                                "is not 40 or 64 hex characters",
                            ));
                        }
                        check_hex("git expected ref", expected, expected.len())?;
                        let Some(diff) = approved_diff_digest else {
                            return Err(invalid("git approved diff", "a push has none"));
                        };
                        check_hex("git approved diff", diff, 64)
                    }
                    GitOperation::Fetch => {
                        if expected_remote_ref.is_some() || approved_diff_digest.is_some() {
                            return Err(invalid("git fetch", "carries push preconditions"));
                        }
                        Ok(())
                    }
                }
            }
            CallTarget::Api {
                method,
                operation,
                request_digest,
                max_request_bytes,
                max_response_bytes,
                ..
            } => {
                check_token("api operation", operation)?;
                match request_digest {
                    Some(d) => check_hex("api request digest", d, 64)?,
                    None if method.mutates() => {
                        return Err(invalid("api request digest", "a mutating call has none"));
                    }
                    None => {}
                }
                if *max_request_bytes > MAX_CALL_BODY_BYTES {
                    return Err(invalid("api request bound", "is above 8 MiB"));
                }
                if *max_response_bytes == 0 || *max_response_bytes > MAX_CALL_BODY_BYTES {
                    return Err(invalid("api response bound", "is zero or above 8 MiB"));
                }
                Ok(())
            }
            CallTarget::Cli {
                tool, args_digest, ..
            } => {
                check_token("cli tool", tool)?;
                check_hex("cli args digest", args_digest, 64)
            }
        }
    }
}

/// How the credential reaches the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Delivery {
    /// The vault injects the credential on its own outbound connection; nothing leaves it. The
    /// default and the preferred way.
    Injected,
    /// An ephemeral token the provider itself scoped, handed to an isolated task, only where a policy
    /// explicitly permits it. A token that is broad and reusable is never delivered this way.
    EphemeralScoped {
        /// The policy record that permits it.
        permitted_by: String,
    },
}

/// Attach a credential to one call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachCredentialRequest {
    pub handle: VaultHandle,
    pub call: CallTarget,
    /// Life of the attachment, 1 to 300 seconds.
    pub ttl_secs: u32,
    pub delivery: Delivery,
}

// ---------------------------------------------------------------------------
// Protected input and takeover requests
// ---------------------------------------------------------------------------

/// Why a protected input session is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtectedPurpose {
    PrivateInput,
    CredentialSetup,
    /// The card is collected by the provider's hosted form; no card field is ever asked here.
    PaymentMethodSetup,
}

/// A field a protected input may ask for. There is no field for a one-time code, a recovery code, a
/// private key or a card number: those never go through a form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretFieldKind {
    Username,
    Password,
    ApiKey,
    PrivateValue,
}

/// Open a protected input session: the person types a secret straight to the vault, outside the
/// model's reach.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectedInputRequest {
    pub purpose: ProtectedPurpose,
    /// The verified destination the secret is for (the site, the provider, the hosted collection).
    pub destination: Destination,
    pub fields: Vec<SecretFieldKind>,
    pub account_label: Option<String>,
}

impl ProtectedInputRequest {
    fn check(&self) -> VResult<()> {
        if self.fields.len() > MAX_INPUT_FIELDS {
            return Err(invalid("protected input fields", "are more than 8"));
        }
        match self.purpose {
            ProtectedPurpose::PaymentMethodSetup => {
                if !self.fields.is_empty() {
                    return Err(invalid(
                        "protected input fields",
                        "a payment method is collected by the provider's form, not here",
                    ));
                }
            }
            ProtectedPurpose::CredentialSetup => {
                if self.fields.is_empty() {
                    return Err(invalid("protected input fields", "are empty"));
                }
                for (i, f) in self.fields.iter().enumerate() {
                    if *f == SecretFieldKind::PrivateValue {
                        return Err(invalid("protected input fields", "do not fit a credential"));
                    }
                    if self.fields[..i].contains(f) {
                        return Err(invalid("protected input fields", "repeat a field"));
                    }
                }
            }
            ProtectedPurpose::PrivateInput => {
                if self.fields.is_empty()
                    || self
                        .fields
                        .iter()
                        .any(|f| *f != SecretFieldKind::PrivateValue)
                {
                    return Err(invalid(
                        "protected input fields",
                        "a private input asks only for private values",
                    ));
                }
            }
        }
        if let Some(label) = &self.account_label {
            check_label("account label", label)?;
        }
        Ok(())
    }
}

/// Why the person is asked to take the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TakeoverReason {
    Login,
    Mfa,
    Captcha,
    Passkey,
    HumanOnlyStep,
}

/// Ask the person to take over the browser. A challenge is solved by the person through a supported
/// path, never bypassed; completing one is not an approval to buy or send.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeoverRequest {
    pub site: Destination,
    pub reason: TakeoverReason,
    /// Where the browser is: a managed browser or an enrolled desktop (an official interface has no
    /// browser to take over).
    pub placement: PlacementRoute,
}

// ---------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------

/// The typed operations a vault answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum VaultOperation {
    SignIn(SignInRequest),
    FillField(FillFieldRequest),
    FillCard(FillCardRequest),
    AttachCredential(AttachCredentialRequest),
    ProtectedInput(ProtectedInputRequest),
    Takeover(TakeoverRequest),
}

impl VaultOperation {
    fn check(&self) -> VResult<()> {
        match self {
            VaultOperation::SignIn(r) => {
                r.handle.check(HandleAction::SignIn)?;
                if let Some(label) = &r.account_label {
                    check_label("account label", label)?;
                }
                Ok(())
            }
            VaultOperation::FillField(r) => {
                r.handle.check(HandleAction::FillField)?;
                check_token("node ref", &r.node_ref)
            }
            VaultOperation::FillCard(r) => r.check(),
            VaultOperation::AttachCredential(r) => {
                r.handle.check(HandleAction::AttachCredential)?;
                if r.ttl_secs == 0 || r.ttl_secs > MAX_CREDENTIAL_TTL_SECS {
                    return Err(invalid("credential life", "is not 1 to 300 seconds"));
                }
                if let Delivery::EphemeralScoped { permitted_by } = &r.delivery {
                    check_token("delivery policy", permitted_by)?;
                }
                r.call.check()
            }
            VaultOperation::ProtectedInput(r) => r.check(),
            VaultOperation::Takeover(r) => {
                if r.placement == PlacementRoute::OfficialInterface {
                    return Err(invalid(
                        "takeover placement",
                        "an official interface has no browser",
                    ));
                }
                Ok(())
            }
        }
    }
}

/// What the vault read from the authenticated caller. The request's own copies are compared with
/// this; they are never the authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallerBinding {
    pub owner: String,
    pub agent_id: String,
    pub task_id: String,
    pub attempt: u32,
    pub policy_epoch: u64,
}

/// One typed request to the vault. It has no field for a secret value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultRequest {
    pub schema_version: u32,
    pub request_id: String,
    pub owner: String,
    pub agent_id: String,
    pub task_id: String,
    pub attempt: u32,
    pub policy_epoch: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub operation: VaultOperation,
}

impl VaultRequest {
    /// Validate the record. `protected_kinds_enabled` is the switch that stays off until the vault
    /// passes; while it is off every request is refused, before any other check.
    pub fn check(&self, now_ms: u64, protected_kinds_enabled: bool) -> VResult<()> {
        if !protected_kinds_enabled {
            return Err(VaultRequestError::SwitchedOff);
        }
        if self.schema_version != VAULT_REQUEST_SCHEMA_VERSION {
            return Err(invalid("schema version", "is not supported"));
        }
        check_token("request id", &self.request_id)?;
        check_token("owner", &self.owner)?;
        check_token("agent id", &self.agent_id)?;
        check_token("task id", &self.task_id)?;
        if self.issued_at_ms >= self.expires_at_ms
            || self.expires_at_ms - self.issued_at_ms > MAX_REQUEST_LIFETIME_MS
        {
            return Err(invalid(
                "request lifetime",
                "is empty or longer than 15 minutes",
            ));
        }
        if now_ms >= self.expires_at_ms || self.issued_at_ms > now_ms.saturating_add(30_000) {
            return Err(VaultRequestError::Expired);
        }
        self.operation.check()
    }

    /// Compare the request's binding with the caller the vault authenticated.
    pub fn check_binding(&self, caller: &CallerBinding) -> VResult<()> {
        if self.owner != caller.owner
            || self.agent_id != caller.agent_id
            || self.task_id != caller.task_id
            || self.attempt != caller.attempt
        {
            return Err(invalid(
                "request binding",
                "does not match the authenticated caller",
            ));
        }
        if self.policy_epoch != caller.policy_epoch {
            return Err(VaultRequestError::StalePolicyEpoch);
        }
        Ok(())
    }

    /// Read and validate a request from JSON bytes: bounded, shape-checked, and checked by
    /// [`Self::check`]. An error names a position at most, never a value.
    pub fn from_json(bytes: &[u8], now_ms: u64, protected_kinds_enabled: bool) -> VResult<Self> {
        if bytes.len() > MAX_VAULT_REQUEST_BYTES {
            return Err(VaultRequestError::TooLarge);
        }
        let request: VaultRequest =
            serde_json::from_slice(bytes).map_err(|e| VaultRequestError::Malformed {
                line: e.line(),
                column: e.column(),
            })?;
        request.check(now_ms, protected_kinds_enabled)?;
        Ok(request)
    }
}

// ---------------------------------------------------------------------------
// The response
// ---------------------------------------------------------------------------

/// How a credential reached a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryUsed {
    Injected,
    EphemeralScoped,
}

/// How tightly the credential was scoped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScopeApplied {
    /// The provider scoped the token to this operation and audience.
    ProviderScoped,
    /// The provider cannot scope it; the vault bound it to the one call instead and delivered
    /// nothing.
    VaultBound,
}

/// Why the vault refused. Handles that do not exist, belong to another owner or agent, or are issued
/// for another action all answer `NotPermitted`, so a guessed handle learns nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RefusalReason {
    SwitchedOff,
    Expired,
    StalePolicyEpoch,
    NotPermitted,
    OriginMismatch,
    DestinationNotPermitted,
    StalePage,
    ApprovalMissing,
    ApprovalMismatch,
    TakeoverActive,
    KeyUnavailable,
    Unsupported,
}

/// The model-visible state of a takeover: a label, never what the person did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TakeoverModelView {
    Pending,
    AgentControl,
    Cancelled,
    Expired,
    Revoked,
}

/// What a request produced. No variant holds a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum VaultOutcome {
    SignedIn {
        site: Destination,
    },
    /// The number of characters typed, as the browser's own audit holds it.
    FieldFilled {
        chars: u32,
    },
    CardFilled {
        last4: Option<String>,
        approval_id: String,
    },
    CredentialAttached {
        receipt_id: String,
        expires_at_ms: u64,
        delivery: DeliveryUsed,
        scope: ScopeApplied,
    },
    ProtectedInputOpened {
        session_id: String,
    },
    /// The secret went straight into the vault; this is the handle that now names it.
    ProtectedInputStored {
        handle: VaultHandle,
    },
    Takeover {
        view: TakeoverModelView,
    },
    Refused {
        reason: RefusalReason,
    },
}

/// The vault's answer to one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultResponse {
    pub schema_version: u32,
    pub request_id: String,
    pub outcome: VaultOutcome,
}

// ---------------------------------------------------------------------------
// Protected input session
// ---------------------------------------------------------------------------

/// A channel a protected input must be excluded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureChannel {
    Screen,
    Audio,
    Keystrokes,
    Clipboard,
    Dom,
    Accessibility,
    Tracing,
    ModelTranscript,
}

/// Every channel a session must have excluded before it opens (R4 `05`).
pub const REQUIRED_EXCLUSIONS: [CaptureChannel; 8] = [
    CaptureChannel::Screen,
    CaptureChannel::Audio,
    CaptureChannel::Keystrokes,
    CaptureChannel::Clipboard,
    CaptureChannel::Dom,
    CaptureChannel::Accessibility,
    CaptureChannel::Tracing,
    CaptureChannel::ModelTranscript,
];

/// State of a protected input session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputSessionState {
    Open,
    Submitted,
    /// The person left halfway.
    Abandoned,
    Expired,
    Cancelled,
}

/// A protected input session: where a person types a secret. The record holds no value; whoever holds
/// the input buffers must discard them when [`Self::must_discard_input`] is true, so an abandoned
/// setup leaves no secret in any store, log or context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProtectedInputSession {
    id: String,
    request_id: String,
    purpose: ProtectedPurpose,
    destination: Destination,
    state: InputSessionState,
    expires_at_ms: u64,
}

impl ProtectedInputSession {
    /// Open a session for a request. Refused unless every channel in [`REQUIRED_EXCLUSIONS`] is in
    /// `excluded`, the request is valid and `ttl_ms` is 1 to 600000.
    pub fn open(
        id: &str,
        request_id: &str,
        request: &ProtectedInputRequest,
        now_ms: u64,
        ttl_ms: u64,
        excluded: &[CaptureChannel],
    ) -> VResult<Self> {
        check_token("session id", id)?;
        check_token("request id", request_id)?;
        request.check()?;
        if ttl_ms == 0 || ttl_ms > MAX_INPUT_SESSION_MS {
            return Err(invalid("session life", "is not 1 to 600000 milliseconds"));
        }
        if !REQUIRED_EXCLUSIONS.iter().all(|c| excluded.contains(c)) {
            return Err(invalid(
                "protected input session",
                "every capture channel must be excluded first",
            ));
        }
        Ok(Self {
            id: id.to_string(),
            request_id: request_id.to_string(),
            purpose: request.purpose,
            destination: request.destination.clone(),
            state: InputSessionState::Open,
            expires_at_ms: now_ms.saturating_add(ttl_ms),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn purpose(&self) -> ProtectedPurpose {
        self.purpose
    }

    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    pub fn state(&self) -> InputSessionState {
        self.state
    }

    fn leave_open(&mut self, to: InputSessionState) -> VResult<()> {
        if self.state != InputSessionState::Open {
            return Err(VaultRequestError::InputTransition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        Ok(())
    }

    /// The person submitted. After expiry this becomes `Expired` and fails.
    pub fn submit(&mut self, now_ms: u64) -> VResult<()> {
        if self.state == InputSessionState::Open && now_ms >= self.expires_at_ms {
            self.state = InputSessionState::Expired;
            return Err(VaultRequestError::Expired);
        }
        self.leave_open(InputSessionState::Submitted)
    }

    /// The person left halfway.
    pub fn abandon(&mut self) -> VResult<()> {
        self.leave_open(InputSessionState::Abandoned)
    }

    /// The task or the request was cancelled.
    pub fn cancel(&mut self) -> VResult<()> {
        self.leave_open(InputSessionState::Cancelled)
    }

    /// Mark an open session whose time has passed as expired. True when it changed.
    pub fn expire_if_due(&mut self, now_ms: u64) -> bool {
        if self.state == InputSessionState::Open && now_ms >= self.expires_at_ms {
            self.state = InputSessionState::Expired;
            true
        } else {
            false
        }
    }

    /// True when the session ended without a submission: any input buffer must be wiped.
    pub fn must_discard_input(&self) -> bool {
        matches!(
            self.state,
            InputSessionState::Abandoned
                | InputSessionState::Expired
                | InputSessionState::Cancelled
        )
    }
}

// ---------------------------------------------------------------------------
// Takeover
// ---------------------------------------------------------------------------

/// The takeover states of R4 `05`:
/// `AGENT_CONTROL -> REQUESTED -> QUIESCING -> HUMAN_CONTROL -> RETURN_REQUESTED -> RECONCILE ->
/// AGENT_CONTROL`, or `CANCELLED`, `EXPIRED`, `REVOKED` from any state in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TakeoverState {
    AgentControl,
    Requested,
    Quiescing,
    HumanControl,
    ReturnRequested,
    Reconcile,
    Cancelled,
    Expired,
    Revoked,
}

impl TakeoverState {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            TakeoverState::Cancelled | TakeoverState::Expired | TakeoverState::Revoked
        )
    }

    /// The transition table.
    pub const fn can_move_to(self, to: TakeoverState) -> bool {
        matches!(
            (self, to),
            (TakeoverState::AgentControl, TakeoverState::Requested)
                | (TakeoverState::Requested, TakeoverState::Quiescing)
                | (TakeoverState::Quiescing, TakeoverState::HumanControl)
                | (TakeoverState::HumanControl, TakeoverState::ReturnRequested)
                | (TakeoverState::ReturnRequested, TakeoverState::Reconcile)
                | (TakeoverState::Reconcile, TakeoverState::AgentControl)
                | (
                    TakeoverState::Requested
                        | TakeoverState::Quiescing
                        | TakeoverState::HumanControl
                        | TakeoverState::ReturnRequested
                        | TakeoverState::Reconcile,
                    TakeoverState::Cancelled | TakeoverState::Expired | TakeoverState::Revoked,
                )
        )
    }
}

/// Who holds the one input controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controller {
    Agent,
    Human,
    /// Neither: a hand-over is in progress, or the takeover ended.
    None,
}

/// The browser worker's acknowledgement that the agent is out. Every part must be true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuiesceAck {
    /// The coordinator fenced the prior agent's input and the worker has stopped taking it.
    pub agent_input_fenced: bool,
    /// Observation, screenshots and page text to any model are stopped.
    pub model_observation_stopped: bool,
    /// Recording, clipboard and agent streams are excluded from the human view.
    pub capture_excluded: bool,
}

/// The check on return, before a fresh agent lease. Every part must be true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReturnCheck {
    /// The remote-control token is revoked.
    pub token_revoked: bool,
    /// Protected buffers are cleared.
    pub protected_buffers_cleared: bool,
    /// The session's origin was verified by safe observation.
    pub origin_verified: bool,
    /// The signed-in account was verified by safe observation.
    pub account_verified: bool,
    /// Any effect committed during the takeover was checked.
    pub effects_checked: bool,
}

/// One takeover. Finishing a challenge is not an approval to purchase or send; this record has no way
/// to say so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TakeoverSession {
    id: String,
    request_id: String,
    task_id: String,
    site: Destination,
    state: TakeoverState,
    fence: u64,
    connection_lost: bool,
}

impl TakeoverSession {
    /// A takeover in `AgentControl` holding the agent's current `fence`.
    pub fn new(
        id: &str,
        request_id: &str,
        task_id: &str,
        site: Destination,
        fence: u64,
    ) -> VResult<Self> {
        check_token("takeover id", id)?;
        check_token("request id", request_id)?;
        check_token("task id", task_id)?;
        Ok(Self {
            id: id.to_string(),
            request_id: request_id.to_string(),
            task_id: task_id.to_string(),
            site,
            state: TakeoverState::AgentControl,
            fence,
            connection_lost: false,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn site(&self) -> &Destination {
        &self.site
    }

    pub fn state(&self) -> TakeoverState {
        self.state
    }

    /// The agent's fence. A new agent lease needs the value [`Self::hand_back`] returns.
    pub fn fence(&self) -> u64 {
        self.fence
    }

    pub fn connection_lost(&self) -> bool {
        self.connection_lost
    }

    /// Exactly one input controller at any time.
    pub fn controller(&self) -> Controller {
        match self.state {
            TakeoverState::AgentControl => Controller::Agent,
            TakeoverState::HumanControl => Controller::Human,
            _ => Controller::None,
        }
    }

    /// The model sees the page only under `AgentControl`: a request already stops it.
    pub fn model_may_observe(&self) -> bool {
        self.state == TakeoverState::AgentControl
    }

    /// The agent may type or click only under `AgentControl`.
    pub fn agent_may_input(&self) -> bool {
        self.state == TakeoverState::AgentControl
    }

    /// What the model is told.
    pub fn model_view(&self) -> TakeoverModelView {
        match self.state {
            TakeoverState::AgentControl => TakeoverModelView::AgentControl,
            TakeoverState::Cancelled => TakeoverModelView::Cancelled,
            TakeoverState::Expired => TakeoverModelView::Expired,
            TakeoverState::Revoked => TakeoverModelView::Revoked,
            _ => TakeoverModelView::Pending,
        }
    }

    fn to(&mut self, to: TakeoverState) -> VResult<()> {
        if !self.state.can_move_to(to) {
            return Err(VaultRequestError::TakeoverTransition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        Ok(())
    }

    /// `AgentControl -> Requested`. The model stops seeing the page from here.
    pub fn request(&mut self) -> VResult<()> {
        self.to(TakeoverState::Requested)
    }

    /// `Requested -> Quiescing`.
    pub fn begin_quiesce(&mut self) -> VResult<()> {
        self.to(TakeoverState::Quiescing)
    }

    /// `Quiescing -> HumanControl`, only on a full acknowledgement from the browser worker.
    pub fn quiesced(&mut self, ack: &QuiesceAck) -> VResult<()> {
        if !(ack.agent_input_fenced && ack.model_observation_stopped && ack.capture_excluded) {
            return Err(VaultRequestError::QuiesceNotAcknowledged);
        }
        self.to(TakeoverState::HumanControl)
    }

    /// The connection to the person's view dropped. The session stays paused: nothing resumes the
    /// agent, during MFA least of all.
    pub fn connection_dropped(&mut self) {
        if !self.state.is_terminal() {
            self.connection_lost = true;
        }
    }

    /// The person reconnected. Only with a fresh authentication.
    pub fn reconnected(&mut self, fresh_authentication: bool) -> VResult<()> {
        if !fresh_authentication {
            return Err(invalid("reconnect", "needs a fresh authentication"));
        }
        self.connection_lost = false;
        Ok(())
    }

    /// `HumanControl -> ReturnRequested`.
    pub fn request_return(&mut self) -> VResult<()> {
        if self.connection_lost {
            return Err(VaultRequestError::ReturnCheck("the connection was lost"));
        }
        self.to(TakeoverState::ReturnRequested)
    }

    /// `ReturnRequested -> Reconcile`.
    pub fn begin_reconcile(&mut self) -> VResult<()> {
        self.to(TakeoverState::Reconcile)
    }

    /// `Reconcile -> AgentControl`, only when every part of the return check passed. Returns the new
    /// fence, which a fresh agent lease must carry; the old agent's fence is dead.
    pub fn hand_back(&mut self, check: &ReturnCheck) -> VResult<u64> {
        if self.state != TakeoverState::Reconcile {
            return Err(VaultRequestError::TakeoverTransition {
                from: self.state,
                to: TakeoverState::AgentControl,
            });
        }
        if self.connection_lost {
            return Err(VaultRequestError::ReturnCheck("the connection was lost"));
        }
        if !check.token_revoked {
            return Err(VaultRequestError::ReturnCheck(
                "the control token is not revoked",
            ));
        }
        if !check.protected_buffers_cleared {
            return Err(VaultRequestError::ReturnCheck(
                "protected buffers are not cleared",
            ));
        }
        if !check.origin_verified {
            return Err(VaultRequestError::ReturnCheck("the origin is not verified"));
        }
        if !check.account_verified {
            return Err(VaultRequestError::ReturnCheck(
                "the account is not verified",
            ));
        }
        if !check.effects_checked {
            return Err(VaultRequestError::ReturnCheck(
                "committed effects are not checked",
            ));
        }
        let fence = self
            .fence
            .checked_add(1)
            .ok_or_else(|| invalid("fence", "cannot advance"))?;
        self.to(TakeoverState::AgentControl)?;
        self.fence = fence;
        Ok(fence)
    }

    /// End the takeover as `Cancelled`, `Expired` or `Revoked`. The browser profile is not touched.
    pub fn terminate(&mut self, to: TakeoverState) -> VResult<()> {
        if !to.is_terminal() {
            return Err(invalid("takeover end", "is not a terminal state"));
        }
        self.to(to)
    }
}

// ---------------------------------------------------------------------------
// Placement
// ---------------------------------------------------------------------------

/// Where a person's own activity runs (R4 `05` section 8): the official interface first, then a
/// managed browser in the agent's own profile, then an enrolled desktop where sign-in or the site's
/// terms need it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlacementRoute {
    OfficialInterface,
    ManagedBrowser,
    EnrolledDesktop,
}

impl PlacementRoute {
    /// Order of preference, lowest first.
    pub const fn rank(self) -> u8 {
        match self {
            PlacementRoute::OfficialInterface => 0,
            PlacementRoute::ManagedBrowser => 1,
            PlacementRoute::EnrolledDesktop => 2,
        }
    }
}

/// Why a route was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlacementReason {
    /// The first route that fits, tried in order.
    Preferred,
    /// There is no official interface for this account.
    NoOfficialInterface,
    /// Sign-in needs the person's own desktop (a local passkey, a local session).
    SignInNeedsDesktop,
    /// The site's terms require the person's own desktop.
    SiteTermsNeedDesktop,
    /// The service refused: `ACCESS_RESTRICTED`. The only next step is the person's own desktop with
    /// consent, or the person.
    AccessRestricted,
}

/// A placement record: where the activity for one account on one site runs, and why. It has no field
/// for a spoofed fingerprint, a proxy or a challenge solver, because placement is not evasion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementRecord {
    pub id: String,
    pub task_id: String,
    pub agent_id: String,
    /// The allowed origin; the account's activity never leaves it.
    pub site: Destination,
    pub account_label: Option<String>,
    pub route: PlacementRoute,
    pub reason: PlacementReason,
    /// The consent record that covers this route.
    pub consent_id: String,
    pub recorded_at_ms: u64,
    /// True while a checkout or a send on this route has not been reconciled.
    pub effect_pending: bool,
}

impl PlacementRecord {
    pub fn check(&self) -> VResult<()> {
        check_token("placement id", &self.id)?;
        check_token("task id", &self.task_id)?;
        check_token("agent id", &self.agent_id)?;
        check_token("consent id", &self.consent_id)?;
        if let Some(label) = &self.account_label {
            check_label("account label", label)?;
        }
        if self.reason == PlacementReason::AccessRestricted
            && self.route != PlacementRoute::EnrolledDesktop
        {
            return Err(invalid(
                "placement",
                "a refusal moves only to the person's own desktop",
            ));
        }
        Ok(())
    }

    /// Record a move to another route. Refused while an effect is pending (reconcile before a route
    /// change, never silently move a checkout or a send), to the same route, and, after a refusal by
    /// the service, to anything but the person's own enrolled desktop.
    pub fn reroute(
        &self,
        id: &str,
        to: PlacementRoute,
        reason: PlacementReason,
        consent_id: &str,
        now_ms: u64,
    ) -> VResult<PlacementRecord> {
        if self.effect_pending {
            return Err(VaultRequestError::EffectPending);
        }
        if to == self.route {
            return Err(invalid("placement", "is already on this route"));
        }
        let next = PlacementRecord {
            id: id.to_string(),
            task_id: self.task_id.clone(),
            agent_id: self.agent_id.clone(),
            site: self.site.clone(),
            account_label: self.account_label.clone(),
            route: to,
            reason,
            consent_id: consent_id.to_string(),
            recorded_at_ms: now_ms,
            effect_pending: false,
        };
        next.check()?;
        Ok(next)
    }
}

// ---------------------------------------------------------------------------
// Browser profile identity per agent
// ---------------------------------------------------------------------------

/// The identity of one agent's browser profile. Each specialist gets its own encrypted profile and,
/// through the profile name, its own vault key; nothing is shared between two agents.
///
/// The agent id is lowercase `a-z 0-9 - _`, so that two ids can never name one directory on a
/// case-insensitive file system, and is at most 58 bytes. The profile name is `agent.<id>`: a dot
/// never occurs in an id, so the mapping is one to one and cannot collide with another agent's name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentProfileId(String);

impl AgentProfileId {
    pub fn new(agent_id: impl Into<String>) -> VResult<Self> {
        let id = agent_id.into();
        if id.is_empty() || id.len() > MAX_AGENT_PROFILE_ID_BYTES {
            return Err(invalid(
                "agent profile id",
                "is empty or longer than 58 bytes",
            ));
        }
        if !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        {
            return Err(invalid(
                "agent profile id",
                "has a character outside a-z 0-9 - _",
            ));
        }
        Ok(Self(id))
    }

    pub fn agent_id(&self) -> &str {
        &self.0
    }

    /// The profile name: `agent.<id>`, valid as a named browser profile.
    pub fn profile_name(&self) -> String {
        format!("{AGENT_PROFILE_PREFIX}{}", self.0)
    }
}

impl TryFrom<String> for AgentProfileId {
    type Error = VaultRequestError;

    fn try_from(value: String) -> VResult<Self> {
        AgentProfileId::new(value)
    }
}

impl From<AgentProfileId> for String {
    fn from(id: AgentProfileId) -> Self {
        id.0
    }
}

// ---------------------------------------------------------------------------
// The vault process core (Prana VLT-2)
// ---------------------------------------------------------------------------
//
// The core decides; it never holds a secret. It reads its own records through `EntryDirectory`,
// verifies spending through `SpendAuthority` and hands the effect to an `Actuator`, which is the
// only part that touches a stored value (the browser worker's typed fill, the outbound gateway).
// Every answer is a `VaultResponse`. A handle that does not exist, belongs to another owner or agent,
// is revoked, expired or issued for another action answers `NotPermitted` and nothing else, so a
// guessed handle learns nothing.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Longest a takeover may last without a return, in milliseconds (30 minutes).
pub const MAX_TAKEOVER_MS: u64 = 1_800_000;
/// Most request ids the replay ledger remembers at once.
const MAX_REPLAY_ENTRIES: usize = 8_192;
/// Most unredeemed credential leases, protected input sessions and takeovers held at once.
const MAX_LIVE_RECORDS: usize = 1_024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn random_id(prefix: &str) -> VResult<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw)
        .map_err(|_| invalid("random id", "the system random source failed"))?;
    let mut out = String::from(prefix);
    for b in raw {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// The switches of the vault. Every protected kind is off by default; the integration owner turns it
/// on only after the VLT-2 journeys pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaultConfig {
    /// Whether the protected request kinds are answered at all.
    pub protected_kinds_enabled: bool,
}

/// What the vault itself records about one entry. It has no field for the value: the value lives only
/// where the [`Actuator`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultEntry {
    pub handle: VaultHandle,
    pub owner: String,
    pub agent_id: String,
    /// Where this entry may be used: login sites, approved payment processors, API or Git
    /// destinations. Empty means nowhere.
    pub sites: Vec<Destination>,
    pub revoked: bool,
    pub expires_at_ms: Option<u64>,
    /// How tightly a credential attached from this entry is scoped.
    pub scope: ScopeApplied,
    /// The policy record that lets this entry be delivered as an ephemeral scoped token.
    pub ephemeral_policy: Option<String>,
    /// For a payment method, the most it can ever be charged.
    pub ceiling: Option<MoneyCap>,
}

/// The vault's own records. A miss, a foreign owner and a foreign agent are all `None`.
pub trait EntryDirectory: Send + Sync {
    fn entry(&self, owner: &str, agent_id: &str, handle_id: &str) -> Option<VaultEntry>;
}

/// How a spend approval checked out against the vault's own approval records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpendVerdict {
    Valid,
    Missing,
    Mismatch,
}

/// Verifies an approval with the approver's own authority, never from the copy in the request.
pub trait SpendAuthority: Send + Sync {
    fn verify(&self, caller: &CallerBinding, spend: &SpendBinding, now_ms: u64) -> SpendVerdict;
}

/// Why the effect side refused. Carries no text, so no page content or value can ride in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActuationFailure {
    OriginMismatch,
    StalePage,
    KeyUnavailable,
    Unsupported,
}

impl ActuationFailure {
    const fn reason(self) -> RefusalReason {
        match self {
            ActuationFailure::OriginMismatch => RefusalReason::OriginMismatch,
            ActuationFailure::StalePage => RefusalReason::StalePage,
            ActuationFailure::KeyUnavailable => RefusalReason::KeyUnavailable,
            ActuationFailure::Unsupported => RefusalReason::Unsupported,
        }
    }
}

/// One credential promised to one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachLease {
    pub receipt_id: String,
    pub owner: String,
    pub agent_id: String,
    pub task_id: String,
    pub handle_id: String,
    pub call: CallTarget,
    pub expires_at_ms: u64,
    pub delivery: DeliveryUsed,
}

/// The effect side of the vault: the only code that reads a stored value. Each method is told what
/// the core already verified and answers a count, a unit or a refusal, never a value.
pub trait Actuator: Send + Sync {
    /// The capture channels this host really excludes while a person types a secret.
    fn excluded_channels(&self) -> Vec<CaptureChannel>;
    fn sign_in(&self, entry: &VaultEntry, request: &SignInRequest) -> Result<(), ActuationFailure>;
    /// Types one login field; the number of characters typed.
    fn fill_field(
        &self,
        entry: &VaultEntry,
        request: &FillFieldRequest,
    ) -> Result<u32, ActuationFailure>;
    fn fill_card(
        &self,
        entry: &VaultEntry,
        request: &FillCardRequest,
    ) -> Result<(), ActuationFailure>;
    /// Prepare the credential for the one call the lease names; the credential is fetched again at
    /// the moment of the call and is never returned here.
    fn attach(&self, entry: &VaultEntry, lease: &AttachLease) -> Result<(), ActuationFailure>;
    fn open_protected_input(&self, session: &ProtectedInputSession)
        -> Result<(), ActuationFailure>;
    /// Wipe every buffer of an input session that ended without a submission.
    fn discard_protected_input(&self, session_id: &str);
    /// Stop the model's access to the page and hand the wheel to the person.
    fn request_takeover(&self, session: &TakeoverSession) -> Result<(), ActuationFailure>;
}

/// Remembers request ids so a request is answered once. Bounded: when full of live ids it refuses new
/// ones rather than forgetting.
#[derive(Debug, Default)]
pub struct ReplayLedger {
    seen: Mutex<HashMap<String, u64>>,
}

impl ReplayLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// True the first time `(owner, agent, request id)` is presented while it is still valid.
    pub fn first_use(
        &self,
        caller: &CallerBinding,
        request_id: &str,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> bool {
        let key = format!(
            "{}\u{1f}{}\u{1f}{request_id}",
            caller.owner, caller.agent_id
        );
        let mut seen = lock(&self.seen);
        if seen.len() >= MAX_REPLAY_ENTRIES {
            seen.retain(|_, expires| *expires > now_ms);
        }
        if seen.len() >= MAX_REPLAY_ENTRIES {
            return false;
        }
        if seen.get(&key).is_some_and(|expires| *expires > now_ms) {
            return false;
        }
        seen.insert(key, expires_at_ms);
        true
    }
}

struct InputRecord {
    session: ProtectedInputSession,
    owner: String,
    agent_id: String,
}

struct TakeoverRecord {
    session: TakeoverSession,
    expires_at_ms: u64,
}

type AgentKey = (String, String);

fn agent_key(owner: &str, agent_id: &str) -> AgentKey {
    (owner.to_string(), agent_id.to_string())
}

fn refused(reason: RefusalReason) -> VaultOutcome {
    VaultOutcome::Refused { reason }
}

fn refusal_of(error: &VaultRequestError) -> RefusalReason {
    match error {
        VaultRequestError::SwitchedOff => RefusalReason::SwitchedOff,
        VaultRequestError::Expired => RefusalReason::Expired,
        VaultRequestError::StalePolicyEpoch => RefusalReason::StalePolicyEpoch,
        _ => RefusalReason::NotPermitted,
    }
}

fn within_sites(sites: &[Destination], candidate: &Destination) -> bool {
    sites.iter().any(|site| {
        site.matches(
            "https",
            candidate.host(),
            Some(candidate.port()),
            candidate.path_prefix(),
        )
    })
}

fn page_within_sites(sites: &[Destination], binding: &PageBinding) -> bool {
    within_sites(sites, &binding.page)
        && within_sites(sites, &binding.form_action)
        && binding
            .frame
            .as_ref()
            .is_none_or(|f| within_sites(sites, f))
}

fn call_destination(call: &CallTarget) -> &Destination {
    match call {
        CallTarget::Git { remote, .. } => remote,
        CallTarget::Api { destination, .. } | CallTarget::Cli { destination, .. } => destination,
    }
}

/// The vault process core. One per vault process; share it behind an `Arc`.
pub struct Vault {
    config: VaultConfig,
    directory: Box<dyn EntryDirectory>,
    spend: Box<dyn SpendAuthority>,
    actuator: Box<dyn Actuator>,
    ledger: ReplayLedger,
    leases: Mutex<HashMap<String, AttachLease>>,
    inputs: Mutex<HashMap<String, InputRecord>>,
    takeovers: Mutex<HashMap<AgentKey, TakeoverRecord>>,
    fences: Mutex<HashMap<AgentKey, u64>>,
}

impl Vault {
    pub fn new(
        config: VaultConfig,
        directory: Box<dyn EntryDirectory>,
        spend: Box<dyn SpendAuthority>,
        actuator: Box<dyn Actuator>,
    ) -> Self {
        Self {
            config,
            directory,
            spend,
            actuator,
            ledger: ReplayLedger::new(),
            leases: Mutex::new(HashMap::new()),
            inputs: Mutex::new(HashMap::new()),
            takeovers: Mutex::new(HashMap::new()),
            fences: Mutex::new(HashMap::new()),
        }
    }

    /// Answer one request from the wire. `caller` is what the transport authenticated about the
    /// connection (the peer's own identity, never a value from the request); `None` means the
    /// transport could not authenticate a vault client, and nothing is parsed or answered beyond a
    /// uniform refusal. A shell, a tool process or a model run is never given a connection the
    /// transport will authenticate.
    pub fn handle_bytes(
        &self,
        caller: Option<&CallerBinding>,
        bytes: &[u8],
        now_ms: u64,
    ) -> VaultResponse {
        let response = |request_id: &str, reason: RefusalReason| VaultResponse {
            schema_version: VAULT_REQUEST_SCHEMA_VERSION,
            request_id: request_id.to_string(),
            outcome: refused(reason),
        };
        let Some(caller) = caller else {
            return response("unauthenticated", RefusalReason::NotPermitted);
        };
        if bytes.len() > MAX_VAULT_REQUEST_BYTES {
            return response("unreadable", RefusalReason::NotPermitted);
        }
        match serde_json::from_slice::<VaultRequest>(bytes) {
            Ok(request) => self.handle(caller, &request, now_ms),
            Err(_) => response("unreadable", RefusalReason::NotPermitted),
        }
    }

    /// Answer one parsed request from an authenticated caller.
    pub fn handle(
        &self,
        caller: &CallerBinding,
        request: &VaultRequest,
        now_ms: u64,
    ) -> VaultResponse {
        let request_id = if check_token("request id", &request.request_id).is_ok() {
            request.request_id.clone()
        } else {
            "invalid".to_string()
        };
        VaultResponse {
            schema_version: VAULT_REQUEST_SCHEMA_VERSION,
            request_id,
            outcome: self.dispatch(caller, request, now_ms),
        }
    }

    fn dispatch(
        &self,
        caller: &CallerBinding,
        request: &VaultRequest,
        now_ms: u64,
    ) -> VaultOutcome {
        if let Err(e) = request.check(now_ms, self.config.protected_kinds_enabled) {
            return refused(refusal_of(&e));
        }
        if let Err(e) = request.check_binding(caller) {
            return refused(refusal_of(&e));
        }
        if !self
            .ledger
            .first_use(caller, &request.request_id, request.expires_at_ms, now_ms)
        {
            return refused(RefusalReason::NotPermitted);
        }
        if lock(&self.takeovers).contains_key(&agent_key(&caller.owner, &caller.agent_id)) {
            return refused(RefusalReason::TakeoverActive);
        }
        match &request.operation {
            VaultOperation::SignIn(r) => self.sign_in(caller, r, now_ms),
            VaultOperation::FillField(r) => self.fill_field(caller, r, now_ms),
            VaultOperation::FillCard(r) => self.fill_card(caller, r, now_ms),
            VaultOperation::AttachCredential(r) => self.attach(caller, r, now_ms),
            VaultOperation::ProtectedInput(r) => self.protected_input(caller, request, r, now_ms),
            VaultOperation::Takeover(r) => self.takeover(caller, request, r, now_ms),
        }
    }

    /// The entry a handle names, only when the vault's own record agrees on owner, agent, kind and
    /// action and is neither revoked nor expired.
    fn permitted_entry(
        &self,
        caller: &CallerBinding,
        handle: &VaultHandle,
        action: HandleAction,
        now_ms: u64,
    ) -> Option<VaultEntry> {
        let entry = self
            .directory
            .entry(&caller.owner, &caller.agent_id, &handle.id)?;
        let live = entry.owner == caller.owner
            && entry.agent_id == caller.agent_id
            && !entry.revoked
            && entry.expires_at_ms.is_none_or(|t| t > now_ms)
            && entry.handle.id == handle.id
            && entry.handle.kind == handle.kind
            && entry.handle.allowed_action == action
            && entry.handle.kind.permits(action);
        live.then_some(entry)
    }

    fn sign_in(&self, caller: &CallerBinding, r: &SignInRequest, now_ms: u64) -> VaultOutcome {
        let Some(entry) = self.permitted_entry(caller, &r.handle, HandleAction::SignIn, now_ms)
        else {
            return refused(RefusalReason::NotPermitted);
        };
        if !page_within_sites(&entry.sites, &r.binding) {
            return refused(RefusalReason::OriginMismatch);
        }
        match self.actuator.sign_in(&entry, r) {
            Ok(()) => VaultOutcome::SignedIn {
                site: r.binding.page.clone(),
            },
            Err(f) => refused(f.reason()),
        }
    }

    fn fill_field(
        &self,
        caller: &CallerBinding,
        r: &FillFieldRequest,
        now_ms: u64,
    ) -> VaultOutcome {
        let Some(entry) = self.permitted_entry(caller, &r.handle, HandleAction::FillField, now_ms)
        else {
            return refused(RefusalReason::NotPermitted);
        };
        if !page_within_sites(&entry.sites, &r.binding) {
            return refused(RefusalReason::OriginMismatch);
        }
        match self.actuator.fill_field(&entry, r) {
            Ok(chars) => VaultOutcome::FieldFilled { chars },
            Err(f) => refused(f.reason()),
        }
    }

    fn fill_card(&self, caller: &CallerBinding, r: &FillCardRequest, now_ms: u64) -> VaultOutcome {
        let Some(entry) =
            self.permitted_entry(caller, &r.card.handle, HandleAction::FillCard, now_ms)
        else {
            return refused(RefusalReason::NotPermitted);
        };
        let Some(ceiling) = &entry.ceiling else {
            return refused(RefusalReason::NotPermitted);
        };
        if ceiling.currency != r.spend.limit.currency
            || r.spend.limit.max_minor_units > ceiling.max_minor_units
        {
            return refused(RefusalReason::ApprovalMismatch);
        }
        let mut allowed = entry.sites.clone();
        allowed.push(r.spend.merchant.clone());
        if !within_sites(std::slice::from_ref(&r.spend.merchant), &r.binding.page)
            || !within_sites(&allowed, &r.binding.form_action)
            || r.binding
                .frame
                .as_ref()
                .is_some_and(|f| !within_sites(&allowed, f))
        {
            return refused(RefusalReason::OriginMismatch);
        }
        match self.spend.verify(caller, &r.spend, now_ms) {
            SpendVerdict::Valid => {}
            SpendVerdict::Missing => return refused(RefusalReason::ApprovalMissing),
            SpendVerdict::Mismatch => return refused(RefusalReason::ApprovalMismatch),
        }
        match self.actuator.fill_card(&entry, r) {
            Ok(()) => VaultOutcome::CardFilled {
                last4: r.card.last4.clone(),
                approval_id: r.spend.approval_id.clone(),
            },
            Err(f) => refused(f.reason()),
        }
    }

    fn attach(
        &self,
        caller: &CallerBinding,
        r: &AttachCredentialRequest,
        now_ms: u64,
    ) -> VaultOutcome {
        let Some(entry) =
            self.permitted_entry(caller, &r.handle, HandleAction::AttachCredential, now_ms)
        else {
            return refused(RefusalReason::NotPermitted);
        };
        if !within_sites(&entry.sites, call_destination(&r.call)) {
            return refused(RefusalReason::DestinationNotPermitted);
        }
        let delivery = match &r.delivery {
            Delivery::Injected => DeliveryUsed::Injected,
            Delivery::EphemeralScoped { permitted_by } => {
                if entry.ephemeral_policy.as_deref() != Some(permitted_by.as_str())
                    || entry.scope != ScopeApplied::ProviderScoped
                {
                    return refused(RefusalReason::NotPermitted);
                }
                DeliveryUsed::EphemeralScoped
            }
        };
        let Ok(receipt_id) = random_id("rcpt-") else {
            return refused(RefusalReason::KeyUnavailable);
        };
        let expires_at_ms = now_ms.saturating_add(u64::from(r.ttl_secs) * 1_000);
        let lease = AttachLease {
            receipt_id: receipt_id.clone(),
            owner: caller.owner.clone(),
            agent_id: caller.agent_id.clone(),
            task_id: caller.task_id.clone(),
            handle_id: entry.handle.id.clone(),
            call: r.call.clone(),
            expires_at_ms,
            delivery,
        };
        {
            let mut leases = lock(&self.leases);
            leases.retain(|_, l| l.expires_at_ms > now_ms);
            if leases.len() >= MAX_LIVE_RECORDS {
                return refused(RefusalReason::Unsupported);
            }
            leases.insert(receipt_id.clone(), lease.clone());
        }
        if let Err(f) = self.actuator.attach(&entry, &lease) {
            lock(&self.leases).remove(&receipt_id);
            return refused(f.reason());
        }
        VaultOutcome::CredentialAttached {
            receipt_id,
            expires_at_ms,
            delivery,
            scope: entry.scope,
        }
    }

    /// The gateway redeems a lease at the moment of the call. One use: the lease is gone whether or
    /// not the call then succeeds. It answers only the caller it was issued to, only before expiry
    /// and only for a destination inside the one the request named. The credential itself is read by
    /// the gateway from its own store under `handle_id` and goes onto the connection, nowhere else.
    pub fn redeem_lease(
        &self,
        caller: &CallerBinding,
        receipt_id: &str,
        destination: &Destination,
        now_ms: u64,
    ) -> Option<AttachLease> {
        let mut leases = lock(&self.leases);
        let lease = leases.get(receipt_id)?;
        if lease.owner != caller.owner
            || lease.agent_id != caller.agent_id
            || lease.task_id != caller.task_id
        {
            return None;
        }
        let expired = lease.expires_at_ms <= now_ms;
        let fits = within_sites(
            std::slice::from_ref(call_destination(&lease.call)),
            destination,
        );
        let lease = leases.remove(receipt_id)?;
        (!expired && fits).then_some(lease)
    }

    fn protected_input(
        &self,
        caller: &CallerBinding,
        request: &VaultRequest,
        r: &ProtectedInputRequest,
        now_ms: u64,
    ) -> VaultOutcome {
        let Ok(id) = random_id("pis-") else {
            return refused(RefusalReason::KeyUnavailable);
        };
        let excluded = self.actuator.excluded_channels();
        let Ok(session) = ProtectedInputSession::open(
            &id,
            &request.request_id,
            r,
            now_ms,
            MAX_INPUT_SESSION_MS,
            &excluded,
        ) else {
            return refused(RefusalReason::Unsupported);
        };
        {
            let mut inputs = lock(&self.inputs);
            if inputs.len() >= MAX_LIVE_RECORDS {
                return refused(RefusalReason::Unsupported);
            }
            inputs.insert(
                id.clone(),
                InputRecord {
                    session: session.clone(),
                    owner: caller.owner.clone(),
                    agent_id: caller.agent_id.clone(),
                },
            );
        }
        if let Err(f) = self.actuator.open_protected_input(&session) {
            lock(&self.inputs).remove(&id);
            self.actuator.discard_protected_input(&id);
            return refused(f.reason());
        }
        VaultOutcome::ProtectedInputOpened { session_id: id }
    }

    /// The person submitted: the secret already went into the vault's store; `stored` names it. A
    /// session that expired meanwhile discards its buffers and fails.
    pub fn finish_input(
        &self,
        session_id: &str,
        now_ms: u64,
        stored: VaultHandle,
    ) -> VResult<VaultResponse> {
        stored.check(stored.allowed_action)?;
        let mut inputs = lock(&self.inputs);
        let Some(record) = inputs.get_mut(session_id) else {
            return Err(invalid("protected input session", "is not open"));
        };
        if let Err(e) = record.session.submit(now_ms) {
            if record.session.must_discard_input() {
                self.actuator.discard_protected_input(session_id);
            }
            inputs.remove(session_id);
            return Err(e);
        }
        let request_id = record.session.request_id().to_string();
        inputs.remove(session_id);
        Ok(VaultResponse {
            schema_version: VAULT_REQUEST_SCHEMA_VERSION,
            request_id,
            outcome: VaultOutcome::ProtectedInputStored { handle: stored },
        })
    }

    /// The person left halfway or the task was cancelled: every buffer is discarded and the session
    /// is gone. Nothing is stored.
    pub fn abandon_input(&self, session_id: &str) {
        let removed = lock(&self.inputs).remove(session_id);
        if let Some(mut record) = removed {
            let _ = record.session.abandon();
            self.actuator.discard_protected_input(session_id);
        }
    }

    fn takeover(
        &self,
        caller: &CallerBinding,
        request: &VaultRequest,
        r: &TakeoverRequest,
        now_ms: u64,
    ) -> VaultOutcome {
        let key = agent_key(&caller.owner, &caller.agent_id);
        let Ok(id) = random_id("tko-") else {
            return refused(RefusalReason::KeyUnavailable);
        };
        let fence = lock(&self.fences).get(&key).copied().unwrap_or(0);
        let Ok(mut session) = TakeoverSession::new(
            &id,
            &request.request_id,
            &caller.task_id,
            r.site.clone(),
            fence,
        ) else {
            return refused(RefusalReason::NotPermitted);
        };
        if session.request().is_err() || session.begin_quiesce().is_err() {
            return refused(RefusalReason::NotPermitted);
        }
        {
            let mut takeovers = lock(&self.takeovers);
            if takeovers.len() >= MAX_LIVE_RECORDS || takeovers.contains_key(&key) {
                return refused(RefusalReason::TakeoverActive);
            }
            takeovers.insert(
                key.clone(),
                TakeoverRecord {
                    session: session.clone(),
                    expires_at_ms: now_ms.saturating_add(MAX_TAKEOVER_MS),
                },
            );
        }
        if let Err(f) = self.actuator.request_takeover(&session) {
            // Only this takeover: it may have ended meanwhile and a newer one begun.
            let mut takeovers = lock(&self.takeovers);
            if takeovers.get(&key).is_some_and(|r| r.session.id() == id) {
                takeovers.remove(&key);
            }
            return refused(f.reason());
        }
        VaultOutcome::Takeover {
            view: session.model_view(),
        }
    }

    /// What the model may be told about a takeover for this agent; `AgentControl` when none runs.
    pub fn takeover_view(&self, owner: &str, agent_id: &str) -> TakeoverModelView {
        lock(&self.takeovers)
            .get(&agent_key(owner, agent_id))
            .map_or(TakeoverModelView::AgentControl, |r| r.session.model_view())
    }

    fn with_takeover<T>(
        &self,
        owner: &str,
        agent_id: &str,
        f: impl FnOnce(&mut TakeoverSession) -> VResult<T>,
    ) -> VResult<T> {
        let mut takeovers = lock(&self.takeovers);
        let Some(record) = takeovers.get_mut(&agent_key(owner, agent_id)) else {
            return Err(invalid("takeover", "is not running"));
        };
        f(&mut record.session)
    }

    // The control channel below is the browser worker's and the person's view, authenticated by the
    // transport as such. It is never part of the typed request wire an agent reaches.

    /// The browser worker acknowledged the quiesce: the person now holds the wheel.
    pub fn takeover_quiesced(&self, owner: &str, agent_id: &str, ack: &QuiesceAck) -> VResult<()> {
        self.with_takeover(owner, agent_id, |s| s.quiesced(ack))
    }

    /// The person's connection dropped; the session stays paused.
    pub fn takeover_connection_dropped(&self, owner: &str, agent_id: &str) -> VResult<()> {
        self.with_takeover(owner, agent_id, |s| {
            s.connection_dropped();
            Ok(())
        })
    }

    /// The person asked to give the wheel back.
    pub fn takeover_return_requested(&self, owner: &str, agent_id: &str) -> VResult<()> {
        self.with_takeover(owner, agent_id, TakeoverSession::request_return)
    }

    /// Run the return check. Only a full pass ends the takeover and returns the new fence the agent
    /// must carry; a failed check leaves the agent locked out and may be retried.
    pub fn takeover_hand_back(
        &self,
        owner: &str,
        agent_id: &str,
        check: &ReturnCheck,
    ) -> VResult<u64> {
        let key = agent_key(owner, agent_id);
        // One lock from the end of the session to the new fence, so a takeover that starts now is not
        // the one removed.
        let mut takeovers = lock(&self.takeovers);
        let Some(record) = takeovers.get_mut(&key) else {
            return Err(invalid("takeover", "is not running"));
        };
        let session = &mut record.session;
        if session.state() == TakeoverState::ReturnRequested {
            session.begin_reconcile()?;
        }
        let fence = session.hand_back(check)?;
        takeovers.remove(&key);
        lock(&self.fences).insert(key, fence);
        Ok(fence)
    }

    /// End a takeover as cancelled, expired or revoked.
    pub fn takeover_terminate(
        &self,
        owner: &str,
        agent_id: &str,
        to: TakeoverState,
    ) -> VResult<()> {
        let key = agent_key(owner, agent_id);
        // One lock, as in `takeover_hand_back`.
        let mut takeovers = lock(&self.takeovers);
        let Some(record) = takeovers.get_mut(&key) else {
            return Err(invalid("takeover", "is not running"));
        };
        record.session.terminate(to)?;
        self.retire_fence(&key);
        takeovers.remove(&key);
        Ok(())
    }

    /// A takeover ended without a return: the fence the agent held before it is dead.
    fn retire_fence(&self, key: &AgentKey) {
        let mut fences = lock(&self.fences);
        let fence = fences.entry(key.clone()).or_insert(0);
        *fence = fence.saturating_add(1);
    }

    /// Drop everything whose time has passed: leases, input sessions (their buffers are discarded)
    /// and takeovers (ended as expired). Call it on a timer.
    pub fn sweep(&self, now_ms: u64) {
        lock(&self.leases).retain(|_, l| l.expires_at_ms > now_ms);
        let mut dead = Vec::new();
        {
            let mut inputs = lock(&self.inputs);
            for (id, record) in inputs.iter_mut() {
                record.session.expire_if_due(now_ms);
                if record.session.must_discard_input() {
                    dead.push(id.clone());
                }
            }
            inputs.retain(|id, _| !dead.contains(id));
        }
        for id in &dead {
            self.actuator.discard_protected_input(id);
        }
        let mut takeovers = lock(&self.takeovers);
        for record in takeovers.values_mut() {
            if record.expires_at_ms <= now_ms {
                let _ = record.session.terminate(TakeoverState::Expired);
            }
        }
        takeovers.retain(|key, r| {
            let ended = r.session.state().is_terminal();
            if ended {
                self.retire_fence(key);
            }
            !ended
        });
    }

    /// Whether an input session was opened for `owner` and `agent_id` (for the vault's own screen to
    /// confirm a session belongs to the agent it is shown for).
    pub fn input_belongs_to(&self, session_id: &str, owner: &str, agent_id: &str) -> bool {
        lock(&self.inputs)
            .get(session_id)
            .is_some_and(|r| r.owner == owner && r.agent_id == agent_id)
    }
}

#[cfg(test)]
mod fence_tests {
    use super::*;

    struct Host;

    impl EntryDirectory for Host {
        fn entry(&self, _: &str, _: &str, _: &str) -> Option<VaultEntry> {
            None
        }
    }

    impl SpendAuthority for Host {
        fn verify(&self, _: &CallerBinding, _: &SpendBinding, _: u64) -> SpendVerdict {
            SpendVerdict::Missing
        }
    }

    impl Actuator for Host {
        fn excluded_channels(&self) -> Vec<CaptureChannel> {
            Vec::new()
        }
        fn sign_in(&self, _: &VaultEntry, _: &SignInRequest) -> Result<(), ActuationFailure> {
            Err(ActuationFailure::Unsupported)
        }
        fn fill_field(
            &self,
            _: &VaultEntry,
            _: &FillFieldRequest,
        ) -> Result<u32, ActuationFailure> {
            Err(ActuationFailure::Unsupported)
        }
        fn fill_card(&self, _: &VaultEntry, _: &FillCardRequest) -> Result<(), ActuationFailure> {
            Err(ActuationFailure::Unsupported)
        }
        fn attach(&self, _: &VaultEntry, _: &AttachLease) -> Result<(), ActuationFailure> {
            Err(ActuationFailure::Unsupported)
        }
        fn open_protected_input(&self, _: &ProtectedInputSession) -> Result<(), ActuationFailure> {
            Err(ActuationFailure::Unsupported)
        }
        fn discard_protected_input(&self, _: &str) {}
        fn request_takeover(&self, _: &TakeoverSession) -> Result<(), ActuationFailure> {
            Ok(())
        }
    }

    fn vault() -> Vault {
        Vault::new(
            VaultConfig {
                protected_kinds_enabled: true,
            },
            Box::new(Host),
            Box::new(Host),
            Box::new(Host),
        )
    }

    fn take_over(vault: &Vault, request_id: &str) {
        let caller = CallerBinding {
            owner: "o".into(),
            agent_id: "a".into(),
            task_id: "t".into(),
            attempt: 1,
            policy_epoch: 1,
        };
        let request = VaultRequest {
            schema_version: VAULT_REQUEST_SCHEMA_VERSION,
            request_id: request_id.into(),
            owner: "o".into(),
            agent_id: "a".into(),
            task_id: "t".into(),
            attempt: 1,
            policy_epoch: 1,
            issued_at_ms: 1,
            expires_at_ms: 1_000,
            operation: VaultOperation::Takeover(TakeoverRequest {
                site: Destination::new("shop.example.com", None, None).unwrap(),
                reason: TakeoverReason::Login,
                placement: PlacementRoute::ManagedBrowser,
            }),
        };
        let outcome = vault.handle(&caller, &request, 2).outcome;
        assert!(
            matches!(outcome, VaultOutcome::Takeover { .. }),
            "{outcome:?}"
        );
    }

    fn hand_back(vault: &Vault) -> u64 {
        let ack = QuiesceAck {
            agent_input_fenced: true,
            model_observation_stopped: true,
            capture_excluded: true,
        };
        vault.takeover_quiesced("o", "a", &ack).unwrap();
        vault.takeover_return_requested("o", "a").unwrap();
        let check = ReturnCheck {
            token_revoked: true,
            protected_buffers_cleared: true,
            origin_verified: true,
            account_verified: true,
            effects_checked: true,
        };
        vault.takeover_hand_back("o", "a", &check).unwrap()
    }

    #[test]
    fn a_terminated_takeover_advances_the_fence() {
        let vault = vault();
        take_over(&vault, "r1");
        vault
            .takeover_terminate("o", "a", TakeoverState::Revoked)
            .unwrap();
        take_over(&vault, "r2");
        assert_eq!(hand_back(&vault), 2);
    }

    #[test]
    fn an_expired_takeover_advances_the_fence() {
        let vault = vault();
        take_over(&vault, "r1");
        vault.sweep(u64::MAX);
        take_over(&vault, "r2");
        assert_eq!(hand_back(&vault), 2);
    }
}
